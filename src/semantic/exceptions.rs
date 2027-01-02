//! Exceptions: the builtin classes, and the statements that raise and handle
//! them.
//!
//! Exceptions are ordinary objects. Their classes are put in front of programs
//! that use them, at line 0, as if they were written there. The runtime finds
//! them by name when an operation fails.

use super::*;

/// The builtin classes with their base classes, which come first.
const CLASSES: &[(&str, Option<&str>)] = &[
    ("BaseException", None),
    ("SystemExit", Some("BaseException")),
    ("KeyboardInterrupt", Some("BaseException")),
    ("GeneratorExit", Some("BaseException")),
    ("Exception", Some("BaseException")),
    ("ArithmeticError", Some("Exception")),
    ("FloatingPointError", Some("ArithmeticError")),
    ("OverflowError", Some("ArithmeticError")),
    ("ZeroDivisionError", Some("ArithmeticError")),
    ("AssertionError", Some("Exception")),
    ("AttributeError", Some("Exception")),
    ("EOFError", Some("Exception")),
    ("ImportError", Some("Exception")),
    ("ModuleNotFoundError", Some("ImportError")),
    ("LookupError", Some("Exception")),
    ("IndexError", Some("LookupError")),
    ("KeyError", Some("LookupError")),
    ("MemoryError", Some("Exception")),
    ("NameError", Some("Exception")),
    ("UnboundLocalError", Some("NameError")),
    ("OSError", Some("Exception")),
    ("BlockingIOError", Some("OSError")),
    ("ChildProcessError", Some("OSError")),
    ("ConnectionError", Some("OSError")),
    ("BrokenPipeError", Some("ConnectionError")),
    ("ConnectionAbortedError", Some("ConnectionError")),
    ("ConnectionRefusedError", Some("ConnectionError")),
    ("ConnectionResetError", Some("ConnectionError")),
    ("FileExistsError", Some("OSError")),
    ("FileNotFoundError", Some("OSError")),
    ("InterruptedError", Some("OSError")),
    ("IsADirectoryError", Some("OSError")),
    ("NotADirectoryError", Some("OSError")),
    ("PermissionError", Some("OSError")),
    ("ProcessLookupError", Some("OSError")),
    ("TimeoutError", Some("OSError")),
    ("RuntimeError", Some("Exception")),
    ("NotImplementedError", Some("RuntimeError")),
    ("RecursionError", Some("RuntimeError")),
    ("StopIteration", Some("Exception")),
    ("TypeError", Some("Exception")),
    ("ValueError", Some("Exception")),
    ("UnicodeError", Some("ValueError")),
    ("UnicodeDecodeError", Some("UnicodeError")),
    ("UnicodeEncodeError", Some("UnicodeError")),
    ("UnicodeTranslateError", Some("UnicodeError")),
    ("BufferError", Some("Exception")),
    ("ReferenceError", Some("Exception")),
    ("StopAsyncIteration", Some("Exception")),
    ("SyntaxError", Some("Exception")),
    ("IndentationError", Some("SyntaxError")),
    ("TabError", Some("IndentationError")),
    ("SystemError", Some("Exception")),
    ("Warning", Some("Exception")),
    ("BytesWarning", Some("Warning")),
    ("DeprecationWarning", Some("Warning")),
    ("EncodingWarning", Some("Warning")),
    ("FutureWarning", Some("Warning")),
    ("ImportWarning", Some("Warning")),
    ("PendingDeprecationWarning", Some("Warning")),
    ("ResourceWarning", Some("Warning")),
    ("RuntimeWarning", Some("Warning")),
    ("SyntaxWarning", Some("Warning")),
    ("UnicodeWarning", Some("Warning")),
    ("UserWarning", Some("Warning")),
    // `return NotImplemented` raises this. No program can contain the name.
    ("@NotImplemented", Some("BaseException")),
];

/// What `__exit__` gets as its first argument. No program can contain the name.
const TYPE_CLASS: &str = "@type";

/// The attributes that every object of a builtin class has, in the order that
/// the runtime expects.
pub(super) fn hidden_fields(name: &str) -> &'static [(&'static str, Type)] {
    match name.trim_start_matches('@') {
        // The arguments, the line where the exception was raised, or 0, what
        // `__cause__` and `__context__` give, which are exceptions, where the exception
        // came through, what `add_note` added, whether the context is hidden, and the
        // exceptions in a group. The items of the first one have a type if the program
        // reads them.
        "BaseException" => &[
            ("@args", Type::Row(&Type::Unknown)),
            ("@line", Type::Int),
            ("@cause", Type::Unknown),
            ("@context", Type::Unknown),
            ("@trace", Type::Optional(&Type::Bytes)),
            ("@notes", Type::Optional(&Type::List(&Type::Str))),
            ("@suppress", Type::Bool),
            ("@group", Type::Unknown),
        ],
        "OSError" => &[
            ("@errno", Type::Optional(&Type::Int)),
            ("@strerror", Type::Optional(&Type::Str)),
            ("@filename", Type::Optional(&Type::Str)),
            ("@filename2", Type::Optional(&Type::Str)),
            ("@winerror", Type::Optional(&Type::Int)),
        ],
        "type" => &[("__name__", Type::Str), ("@text", Type::Str)],
        _ => &[],
    }
}

/// The class that has a builtin attribute, and the name of the hidden one that
/// holds it. If that is empty, the first argument is the value.
fn builtin_attribute(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name {
        "args" => ("BaseException", "@args"),
        "__cause__" => ("BaseException", "@cause"),
        "__context__" => ("BaseException", "@context"),
        "__suppress_context__" => ("BaseException", "@suppress"),
        // For the library.
        "__note_list__" => ("BaseException", "@notes"),
        "__group_list__" => ("BaseException", "@group"),
        "errno" => ("OSError", "@errno"),
        "strerror" => ("OSError", "@strerror"),
        "filename" => ("OSError", "@filename"),
        "filename2" => ("OSError", "@filename2"),
        "winerror" if cfg!(windows) => ("OSError", "@winerror"),
        "value" => ("StopIteration", ""),
        "code" => ("SystemExit", ""),
        _ => return None,
    })
}

/// Whether assigning the attribute to an object of a class that derives from
/// builtin ones with these names changes a builtin attribute.
pub(super) fn is_builtin_attribute(name: &str, is_a: impl Fn(&str) -> bool) -> bool {
    builtin_attribute(name).is_some_and(|(class, hidden)| !hidden.is_empty() && is_a(class))
}

/// What the program is known to do with exceptions.
#[derive(Default)]
pub(super) struct Known {
    /// Whether it asks for the name of the function that calls the library.
    pub wants_functions: bool,
    /// The classes of all exceptions that it creates, with their arguments.
    pub raised: Vec<(usize, Vec<Type>)>,
    /// If it reads arguments that the runtime makes, their types: keys that are
    /// missing, what generators return, and parts of an OSError.
    pub origins: [Option<Vec<Type>>; 3],
}

const KEY: usize = 0;
const RESULT: usize = 1;
const SYSTEM: usize = 2;

/// The variable for `as name` of an `except` block at `pos`.
pub(super) fn hidden_name(name: &str, pos: Pos) -> String {
    format!("{name}@{}:{}", pos.line, pos.col)
}

/// Whether any of the statements, or those inside them, satisfies `test`.
pub(super) fn any_statement(body: &[ast::Stmt], test: &impl Fn(&ast::Stmt) -> bool) -> bool {
    body.iter().any(|stmt| {
        let inner = match &stmt.kind {
            ast::StmtKind::FunctionDef(def) => any_statement(&def.body, test),
            ast::StmtKind::ClassDef(def) => any_statement(&def.body, test),
            _ => stmt.parts().1.into_iter().any(|block| any_statement(block, test)),
        };
        inner || test(stmt)
    })
}

/// Whether errors can be caught anywhere in the program. If not, a runtime
/// error can end it on the spot, and compiled code need not check for errors.
/// Functions of the library only count if they are `used`.
pub(super) fn catches(module: &ast::Module, used: &HashSet<&str>) -> bool {
    let counts = |stmt: &&ast::Stmt| !stmt.pos.in_library() || !matches!(&stmt.kind, ast::StmtKind::FunctionDef(def) if def.decorators.is_empty() && !used.contains(&def.name[..]));
    module.body.iter().filter(counts).any(|stmt| any_statement(std::slice::from_ref(stmt), &|stmt| match &stmt.kind {
        ast::StmtKind::Try { .. } | ast::StmtKind::With { .. } => true,
        ast::StmtKind::ClassDef(def) => is_iterated(def),
        ast::StmtKind::Return(Some(value)) => gives_not_implemented(value),
        _ => false,
    })) || attributes::is_used(&module.body, &["getattr", "hasattr", "dict_get", "dict_has", "fill"])
}

/// Whether a returned expression can be `NotImplemented`.
pub(super) fn gives_not_implemented(value: &ast::Expr) -> bool {
    match &value.kind {
        ast::ExprKind::Name(name) => name == "NotImplemented",
        ast::ExprKind::Conditional { then_value, else_value, .. } => {
            gives_not_implemented(then_value) || gives_not_implemented(else_value)
        }
        _ => false,
    }
}

fn returns_not_implemented(body: &[ast::Stmt]) -> bool {
    any_statement(body, &|stmt| matches!(&stmt.kind, ast::StmtKind::Return(Some(value)) if gives_not_implemented(value)))
}

/// Whether loops can go through objects of a class until it raises an
/// exception.
fn is_iterated(def: &ast::ClassDef) -> bool {
    let has = |name: &str| def.body.iter().any(|stmt| matches!(&stmt.kind, ast::StmtKind::FunctionDef(def) if def.name == name));
    has("__next__") || (has("__getitem__") && !has("__iter__"))
}

/// Puts the builtin classes in front of a program that needs them.
pub(super) fn with_builtin_classes(module: &ast::Module) -> Option<ast::Module> {
    let is_builtin = |name: &str| name == "NotImplemented" || CLASSES.iter().any(|(known, _)| *known == name);
    fn mentions(expr: &ast::Expr, is_builtin: &impl Fn(&str) -> bool) -> bool {
        let named = match &expr.kind {
            ast::ExprKind::Name(name) | ast::ExprKind::Call { function: name, .. } => is_builtin(name),
            _ => false,
        };
        named || expr.children().into_iter().any(|child| mentions(child, is_builtin))
    }
    let needed = any_statement(&module.body, &|stmt| match &stmt.kind {
        ast::StmtKind::Raise { .. } | ast::StmtKind::Assert { .. } => true,
        ast::StmtKind::Try { .. } | ast::StmtKind::With { .. } => true,
        ast::StmtKind::ClassDef(def) => {
            let mut decorators = def.decorators.iter();
            is_iterated(def)
                || def.bases.iter().any(|(name, _)| is_builtin(name))
                || decorators.any(|expr| mentions(expr, &is_builtin))
        }
        ast::StmtKind::FunctionDef(def) => {
            let defaults = def.params.iter().filter_map(|param| param.default.as_ref());
            defaults.chain(&def.decorators).any(|expr| mentions(expr, &is_builtin))
        }
        _ => stmt.parts().0.into_iter().any(|expr| mentions(expr, &is_builtin)),
    }) || generators::may_suspend(module);
    if !needed {
        return None;
    }

    // A program can use the names for something else. The builtin class then
    // still exists, under a name that cannot be written.
    let mut taken = HashSet::new();
    assigned_names(&module.body, &mut taken);
    for stmt in &module.body {
        match &stmt.kind {
            ast::StmtKind::FunctionDef(def) => {
                taken.insert(def.name.clone());
                global_names(&def.body, &mut taken);
            }
            ast::StmtKind::ClassDef(def) => {
                taken.insert(def.name.clone());
            }
            _ => {}
        }
    }
    let name = |name: &str| if taken.contains(name) { format!("@{name}") } else { name.to_string() };
    let class = |(class, base): &(&str, Option<&str>)| ast::Stmt {
        kind: ast::StmtKind::ClassDef(ast::ClassDef {
            name: name(class),
            bases: base.iter().map(|base| (name(base), Pos::default())).collect(),
            made_base: None,
            options: Vec::new(),
            has_more: false,
            body: Vec::new(),
            decorators: Vec::new(),
        }),
        pos: Pos::default(),
    };
    let mut body: Vec<_> = CLASSES.iter().chain([&(TYPE_CLASS, None)]).map(class).collect();
    body.extend(module.body.iter().cloned());
    Some(ast::Module { body })
}

/// Whether the statements use a variable.
fn uses_name(body: &[ast::Stmt], name: &str) -> bool {
    fn within(e: &ast::Expr, name: &str) -> bool {
        matches!(&e.kind, ast::ExprKind::Name(known) | ast::ExprKind::Call { function: known, .. } if known == name)
            || e.children().into_iter().any(|child| within(child, name))
    }
    any_statement(body, &|stmt| {
        // A function in it can use the name too, and that is not looked at.
        matches!(stmt.kind, ast::StmtKind::FunctionDef(_)) || stmt.parts().0.into_iter().any(|e| within(e, name))
    })
}

/// Whether the statements use a variable for more than comparing it with None.
fn needs_value(body: &[ast::Stmt], name: &str) -> bool {
    fn within(e: &ast::Expr, name: &str) -> bool {
        match &e.kind {
            ast::ExprKind::Is { left, right, .. } if matches!(right.kind, ast::ExprKind::None) && matches!(&left.kind, ast::ExprKind::Name(known) if known == name) => false,
            ast::ExprKind::Name(known) | ast::ExprKind::Call { function: known, .. } if known == name => true,
            _ => e.children().into_iter().any(|child| within(child, name)),
        }
    }
    any_statement(body, &|stmt| matches!(stmt.kind, ast::StmtKind::FunctionDef(_)) || stmt.parts().0.into_iter().any(|e| within(e, name)))
}

/// Whether an `__exit__` method with this body never returns anything true.
fn never_suppresses(body: &[ast::Stmt]) -> bool {
    !any_statement(body, &|stmt| match &stmt.kind {
        ast::StmtKind::Return(Some(value)) => {
            !matches!(value.kind, ast::ExprKind::None | ast::ExprKind::Bool(false))
        }
        _ => false,
    })
}

impl Analyzer<'_> {
    pub(super) fn builtin_class(&self, name: &str) -> Class {
        let same = |known: &str| known.trim_start_matches('@') == name.trim_start_matches('@');
        let class = self.classes.iter().find(|class| class.pos.line == 0 && same(&class.info.0.name));
        class.expect("programs that need exceptions have the builtin classes").info
    }

    /// Checks the arguments that the constructor of a builtin exception gets.
    pub(super) fn exception_arguments(&self, class: Class, given: &Given, pos: Pos) -> Result<()> {
        if !given.named.is_empty() || given.options.is_some() {
            return err(pos, format!("'{}' takes no arguments with names", class.0.name));
        }
        if !class.is_a(self.builtin_class("OSError")) || !(2..=5).contains(&given.values.len()) {
            return Ok(());
        }
        for (i, value) in given.values.iter().enumerate().take(given.positional.len()) {
            let (allowed, wanted) = match i {
                0 | 3 => (Type::Big, "an int"),
                _ => (Type::Str, "a string"),
            };
            let fits = |ty: &Type| ty.is_like(allowed) || (*ty == Type::Bool && allowed == Type::Big);
            if value.ty != Type::Unknown && value.ty != Type::None && !value.ty.members().iter().any(fits) {
                return err(value.pos, format!("argument {} of an OSError must be {wanted} here, not {}", i + 1, value.ty));
            }
        }
        Ok(())
    }

    /// Notes what an exception is created with. Returns the variable with the
    /// list of further arguments, if there is one.
    pub(super) fn note_arguments(&mut self, cx: &Context, class: Class, given: &mut Given, pos: Pos) -> Result<Option<VarRef>> {
        let count = given.positional.len();
        let mut types: Vec<Type> = given.values[..count].iter().map(|value| value.ty).collect();
        let list = given.list_variable();
        types.extend(list.map(|(_, ty)| ty.item()));
        for ty in &types {
            self.learn_argument(*ty, pos)?;
        }
        let known = (class.0.id, types);
        if !self.exceptions.raised.contains(&known) {
            self.exceptions.raised.push(known);
            self.changed = true;
        }
        let whole = self.argument_type();
        if whole != Type::Unknown {
            for value in &mut given.values[..count] {
                self.refine(cx, value, whole);
            }
            if let Some((var, ty)) = list {
                let wanted = ty.item().shaped(whole).list();
                let variable = self.variable(cx, var);
                let merged = variable.ty.merge(wanted).unwrap_or(variable.ty);
                let changed = merged != variable.ty;
                variable.ty = merged;
                self.changed |= changed;
            }
        }
        Ok(list.map(|(var, _)| var))
    }

    fn arguments_field(&self) -> usize {
        self.builtin_class("BaseException").field("@args").expect("all exceptions have it").id
    }

    /// The type of the items of `args`, which is the same for all exceptions.
    /// Unknown if the program does not read them.
    fn argument_type(&self) -> Type {
        self.fields[self.arguments_field()].ty.item()
    }

    fn learn_argument(&mut self, ty: Type, pos: Pos) -> Result<()> {
        let known = self.argument_type();
        if known == Type::Unknown || ty == Type::Unknown {
            return Ok(());
        }
        let Some(merged) = known.mix(ty) else {
            return err(pos, format!("the arguments of exceptions cannot be both {known} and {ty} if the program reads them"));
        };
        self.changed |= merged != known;
        let field = self.arguments_field();
        self.fields[field].ty = merged.row();
        Ok(())
    }

    /// The next round finds the types of missing keys again, as they can have got
    /// wider since the last one.
    pub(super) fn forget_keys(&mut self) {
        if let Some(types) = &mut self.exceptions.origins[KEY] {
            types.clear();
        }
    }

    /// Notes that a KeyError can have a key of this type.
    pub(super) fn can_miss(&mut self, key: Type, pos: Pos) -> Result<()> {
        self.made_by_runtime(KEY, key, pos)
    }

    fn made_by_runtime(&mut self, origin: usize, ty: Type, pos: Pos) -> Result<()> {
        let Some(types) = &mut self.exceptions.origins[origin] else { return Ok(()) };
        if !types.contains(&ty) {
            types.push(ty);
        }
        self.learn_argument(ty, pos)
    }

    /// Notes that the program reads the arguments of exceptions of a class.
    fn read_arguments(&mut self, class: Class, pos: Pos) -> Result<()> {
        if self.argument_type() == Type::Unknown {
            let field = self.arguments_field();
            // Most errors have a text.
            self.fields[field].ty = Type::Str.row();
            self.changed = true;
        }
        for (origin, name) in [(KEY, "KeyError"), (RESULT, "StopIteration"), (SYSTEM, "OSError")] {
            let made = self.builtin_class(name);
            if (made.is_a(class) || class.is_a(made)) && self.exceptions.origins[origin].is_none() {
                self.exceptions.origins[origin] = Some(Vec::new());
                self.changed = true;
            }
        }
        if self.exceptions.origins[SYSTEM].is_some() {
            self.made_by_runtime(SYSTEM, Type::Int, pos)?;
        }
        if self.exceptions.origins[RESULT].is_some() {
            // Results can have got wider types since the last time.
            self.exceptions.origins[RESULT] = Some(Vec::new());
            for instance in 0..self.instances.len() {
                let Type::Iterator(steps) = self.instances[instance].ret else { continue };
                if self.function_kind(instance) != FunctionKind::Generator || steps.result == Type::Unknown {
                    continue;
                }
                self.made_by_runtime(RESULT, steps.result, pos)?;
                let shaped = steps.result.shaped(self.argument_type());
                if let Some(result) = steps.result.merge(shaped) {
                    self.learn_result(instance, Type::iterator(Type::Unknown, Type::Unknown, result));
                }
            }
        }
        Ok(())
    }

    /// Whether exceptions of a class have a builtin attribute.
    pub(super) fn has_exception_attribute(&self, class: Class, name: &str) -> bool {
        builtin_attribute(name).is_some_and(|(owner, _)| class.is_a(self.builtin_class(owner)))
    }

    /// Types `object.name` for the attributes that builtin exceptions have.
    /// `None` if it is something else.
    pub(super) fn exception_attribute(
        &mut self,
        cx: &mut Context,
        object: &mut Option<Expr>,
        class: Class,
        name: &str,
        pos: Pos,
    ) -> Result<Option<Expr>> {
        let made = match name {
            "__traceback__" => "_traceback_of",
            "__notes__" => "_notes_of",
            "name" if class.is_a(self.builtin_class("ImportError")) => "_import_name",
            "msg" if class.is_a(self.builtin_class("ImportError")) => "_import_text",
            "name_from" if class.is_a(self.builtin_class("ImportError")) => "_import_name_from",
            "path" if class.is_a(self.builtin_class("ImportError")) => "_import_path",
            _ => "",
        };
        if class.0.is_exception && !made.is_empty() && class.field(name).is_none() {
            let object = object.take().expect("given");
            let object = self.not_none(cx, object, name);
            return self.call_directly(cx, &format!("{made}{MODULE_MARK}_builtins"), None, Some(Given::plain(vec![object])), pos).map(Some);
        }
        let Some((owner, hidden)) = builtin_attribute(name).filter(|_| class.0.is_exception) else { return Ok(None) };
        let owner = self.builtin_class(owner);
        let own = |s: &Self, class: Class| {
            class.field(name).is_some() || s.find_variable(class, name).is_some() || s.find_method(class, name).is_some()
        };
        if !(class.is_a(owner) || owner.is_a(class)) || self.family(class).into_iter().any(|class| own(self, class)) {
            return Ok(None);
        }
        let mut object = object.take().expect("given");
        if class.is_a(owner) {
            object = self.not_none(cx, object, name);
        } else {
            let classes = Some(self.family(owner).iter().map(|class| class.0.id).collect());
            let kind = ExprKind::Require { object: Box::new(object), name: name.to_string(), classes };
            object = Expr { kind, ty: Type::Class(owner), pos };
        }
        let class = if class.is_a(owner) { class } else { owner };
        match hidden {
            "" | "@args" => self.read_arguments(class, pos)?,
            _ => {}
        }
        let field = class.field(if hidden.is_empty() { "@args" } else { hidden }).expect("the class has it");
        let ty = self.fields[field.id].ty;
        let kind = ExprKind::Attribute { object: Box::new(object), name: name.to_string(), field: Some(field), defaults: Vec::new() };
        let value = Expr { kind, ty, pos };
        if hidden.is_empty() { self.first_argument(cx, value, class, pos).map(Some) } else { Ok(Some(value)) }
    }

    /// The library function for a method that all exceptions have.
    pub(super) fn exception_method(&self, class: Class, name: &str) -> Option<String> {
        let function = match name {
            "add_note" => "_add_note",
            "with_traceback" => "_with_traceback",
            _ => return None,
        };
        (class.0.is_exception && !self.has_method(class, name)).then(|| format!("{function}{MODULE_MARK}_builtins"))
    }

    /// The first argument of an exception, or None if it has none.
    fn first_argument(&mut self, cx: &mut Context, mut args: Expr, class: Class, pos: Pos) -> Result<Expr> {
        // What it can be is known better than for all arguments.
        let mut possible = Type::None;
        let mut types = Vec::new();
        let mut several = false;
        for (id, given) in &self.exceptions.raised {
            if self.classes[*id].info.is_a(class) {
                types.extend(given.first());
                several |= given.len() > 1;
            }
        }
        if class.is_a(self.builtin_class("StopIteration")) {
            // `value` is the first one, however many there are.
            several = false;
            types.extend(self.exceptions.origins[RESULT].iter().flatten());
        }
        if several {
            return err(pos, format!("this is not supported if a {} is created with several arguments; use 'args'", class.0.name));
        }
        for ty in types {
            possible = possible.mix(ty).unwrap_or(possible);
        }
        let name = format!("arguments@{}:{}", pos.line, pos.col);
        let whole = args.ty.item();
        let var = self.assign_value(cx, &name, &mut args, pos)?;
        let load = |s: &mut Self, cx: &mut Context| s.load(cx, &name, pos).map(Box::new);
        let zero = Expr { kind: ExprKind::Int(0), ty: Type::Int, pos };
        let kind = ExprKind::Method { method: Method::TupleIndex, object: load(self, cx)?, args: vec![zero] };
        let mut first = Expr { kind, ty: whole, pos };
        let left: Vec<Type> =
            whole.members().into_iter().filter(|ty| possible.members().iter().any(|other| other.is_like(*ty))).collect();
        let ty = if left.is_empty() { Type::None } else { Type::one_of(left).or_none() };
        if ty == Type::None {
            // Nothing says what else it could be.
            let ty = if self.strict { Type::None } else { Type::Unknown };
            first = Expr { kind: ExprKind::None, ty, pos };
        } else if whole.is_mixed() && ty != whole {
            let to = if whole.can_be_none() { ty } else { Type::one_of(ty.members()) };
            let message = Some("TypeError: this argument of the exception cannot be {} here".to_string());
            first = Expr { kind: ExprKind::Cast { value: Box::new(first), message }, ty: to, pos };
        }
        let ty = if first.ty == Type::Unknown { Type::Unknown } else { ty };
        let condition = Expr { kind: ExprKind::Truthy(load(self, cx)?), ty: Type::Bool, pos };
        let none = Expr { kind: ExprKind::None, ty: Type::None, pos };
        let kind = ExprKind::Conditional { condition: Box::new(condition), then_value: Box::new(first), else_value: Box::new(none) };
        let body = Box::new(Expr { kind, ty, pos });
        Ok(Expr { kind: ExprKind::Let { var, value: Box::new(args), body }, ty, pos })
    }

    /// Finds the attribute for `object.name = value` if it is a builtin one.
    pub(super) fn exception_target(&mut self, class: Class, name: &str, ty: Type, pos: Pos) -> Result<Option<Field>> {
        let is_a = |name: &str| class.is_a(self.builtin_class(name));
        if !class.0.is_exception || !is_builtin_attribute(name, is_a) || class.field(name).is_some() {
            return Ok(None);
        }
        let (_, hidden) = builtin_attribute(name).expect("checked above");
        let field = class.field(hidden).expect("the class has it");
        match hidden {
            "@args" => {
                if !ty.is_tuple() && ty != Type::Unknown {
                    return err(pos, format!("the attribute 'args' must be a tuple here, not {ty}"));
                }
                self.read_arguments(class, pos)?;
                self.assign_field(field.id, name, ty, pos)?;
            }
            "@cause" | "@context" => {
                if !self.is_cause(ty) {
                    return err(pos, format!("the attribute '{name}' must be an exception or None, not {ty}"));
                }
            }
            _ => {
                let known = self.fields[field.id].ty;
                if ty != Type::Unknown && known.mix(ty) != Some(known) {
                    return err(pos, format!("cannot assign {ty} to the attribute '{name}', which is {known}"));
                }
            }
        }
        Ok(Some(field))
    }

    fn is_cause(&self, ty: Type) -> bool {
        match ty {
            Type::Class(class) => class.0.is_exception,
            ty => matches!(ty, Type::None | Type::Unknown),
        }
    }

    /// Types a call of the builtin constructor for an existing object.
    pub(super) fn init_exception(&mut self, cx: &Context, class: Class, object: Expr, given: Option<Given>, pos: Pos) -> Result<Expr> {
        let Some(mut given) = given else {
            return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
        };
        self.exception_arguments(class, &given, pos)?;
        let rest = self.note_arguments(cx, class, &mut given, pos)?;
        let kind = ExprKind::InitException { object: Box::new(object), args: given.values, rest };
        Ok(Expr { kind, ty: Type::None, pos })
    }

    pub(super) fn raise(
        &mut self,
        cx: &mut Context,
        value: Option<&ast::Expr>,
        cause: Option<&ast::Expr>,
        pos: Pos,
    ) -> Result<Stmt> {
        let Some(value) = value else {
            if cx.handlers == 0 && cx.instance == 0 {
                return err(pos, "'raise' without an exception can only be used in an 'except' block");
            }
            cx.flow = None;
            return Ok(Stmt::Raise { value: None, cause: None, pos });
        };
        let value = self.raised_object(cx, value)?;
        match value.ty {
            Type::Class(class) if class.0.is_exception => {}
            Type::Unknown => {}
            ty => return err(value.pos, format!("only exceptions can be raised, not {ty}")),
        }
        let cause = cause.map(|cause| self.raised_object(cx, cause)).transpose()?;
        if let Some(cause) = &cause {
            if !self.is_cause(cause.ty) {
                return err(cause.pos, format!("only an exception or None can follow 'from', not {}", cause.ty));
            }
        }
        cx.flow = None;
        Ok(Stmt::Raise { value: Some(value), cause, pos })
    }

    /// An exception, which can be given as its class.
    fn raised_object(&mut self, cx: &mut Context, value: &ast::Expr) -> Result<Expr> {
        let mut value = match self.class_ref(cx, value) {
            Some(class) => self.construct(cx, class, &[], &[], value.pos)?,
            None => self.expr(cx, value)?,
        };
        self.soften(&mut value);
        Ok(value)
    }

    /// Types `return NotImplemented`. The operator that called the method catches
    /// the exception, see `with_fallback`.
    pub(super) fn decline(&mut self, cx: &mut Context, value: &ast::Expr, pos: Pos) -> Result<Stmt> {
        if let ast::ExprKind::Conditional { condition, then_value, else_value } = &value.kind {
            let give = |value: &ast::Expr| vec![ast::Stmt { kind: ast::StmtKind::Return(Some(value.clone())), pos }];
            let (body, else_body) = (give(then_value), give(else_value));
            let choice = ast::Stmt { kind: ast::StmtKind::If { condition: (**condition).clone(), body, else_body }, pos };
            let body = self.block(cx, &[choice])?;
            let condition = Expr { kind: ExprKind::Bool(true), ty: Type::Bool, pos };
            return Ok(Stmt::If { condition, body, else_body: Vec::new() });
        }
        let key = self.owner_key(cx.instance).to_string();
        let name = key.rsplit('.').next().unwrap_or_default();
        let source = self.functions.get(&key).filter(|source| source.class.is_some());
        let Some(source) = source.filter(|_| classes::can_decline(name)) else {
            return err(value.pos, "NotImplemented can only be returned by the methods for operators and comparisons");
        };
        let guards = |stmt: &ast::Stmt| match &stmt.kind {
            ast::StmtKind::Try { body, else_body, .. } => returns_not_implemented(body) || returns_not_implemented(else_body),
            ast::StmtKind::With { body, .. } => returns_not_implemented(body),
            _ => false,
        };
        if any_statement(&source.def.body, &guards) {
            return err(value.pos, "'return NotImplemented' in a 'try' or 'with' block is not supported yet");
        }
        self.instances[cx.instance].declines = true;
        let class = self.builtin_class("NotImplemented");
        let exception = ExprKind::New { class: class.0.id, init: None, args: Vec::new(), positional: 0, captures: Vec::new(), rest: None };
        cx.flow = None;
        Ok(Stmt::Raise { value: Some(Expr { kind: exception, ty: Type::Class(class), pos }), cause: None, pos })
    }

    /// `assert` is an `if` around a `raise`.
    pub(super) fn assert(
        &mut self,
        cx: &mut Context,
        condition: &ast::Expr,
        message: Option<&ast::Expr>,
        pos: Pos,
    ) -> Result<Stmt> {
        let condition = self.condition(cx, condition)?;
        let class = self.builtin_class("AssertionError");
        let error = self.construct(cx, class, message.map_or(&[], std::slice::from_ref), &[], pos)?;
        let condition = Expr { kind: ExprKind::Not(Box::new(condition)), ty: Type::Bool, pos };
        Ok(Stmt::If { condition, body: vec![Stmt::Raise { value: Some(error), cause: None, pos }], else_body: Vec::new() })
    }

    pub(super) fn try_statement(
        &mut self,
        cx: &mut Context,
        body: &[ast::Stmt],
        handlers: &[ast::Handler],
        else_body: &[ast::Stmt],
        finally_body: &[ast::Stmt],
    ) -> Result<Stmt> {
        // An error can strike before the body has assigned anything.
        let before = cx.flow.clone();
        let (body_source, else_source) = (body, else_body);
        let body = self.nested_block(cx, body)?;
        let else_body = self.nested_block(cx, else_body)?;
        let mut after = cx.flow.take();
        let mut typed = Vec::new();
        // The last statements can also have deleted something.
        let before = without_deleted(before, body_source);
        let mut before_finally = without_deleted(before.clone(), else_source);
        for handler in handlers {
            before_finally = without_deleted(before_finally, &handler.body);
            cx.flow = before.clone();
            typed.push(self.handler(cx, handler)?);
            after = join(after, cx.flow.take());
        }
        cx.flow = before_finally;
        let after = without_deleted(after, finally_body);
        let finally_body = self.nested_block(cx, finally_body)?;
        cx.flow = match (after, cx.flow.take()) {
            (Some(after), Some(finally)) => Some(after.into_iter().chain(finally).collect()),
            _ => None,
        };
        Ok(Stmt::Try { body, handlers: typed, else_body, finally_body })
    }

    fn handler(&mut self, cx: &mut Context, handler: &ast::Handler) -> Result<Handler> {
        let mut ty = Type::Unknown;
        let mut classes = handler.classes.as_ref().map(|_| Vec::new());
        let caught = format!("caught@{}:{}", handler.pos.line, handler.pos.col);
        let mut tests: Option<Expr> = None;
        let (mut known, base) = (true, Type::Class(self.builtin_class("BaseException")));
        for item in handler.classes.iter().flatten() {
            if let Some(class) = self.class_ref(cx, item) {
                if cx.instance == 0 && !cx.defined.contains(&class.0.name) && self.classes[class.0.id].pos.line != 0 {
                    return err(item.pos, format!("'{}' is used before it is defined", class.0.name));
                }
                self.handled_class(class, &mut ty, item.pos)?;
                classes.as_mut().expect("there are some").push(class.0.id);
                continue;
            }
            let value = self.expr(cx, item).map_err(|error| match &item.kind {
                ast::ExprKind::Name(name) if error.message.ends_with("is not defined") => {
                    CompileError { pos: item.pos, message: format!("'{name}' is not an exception class") }
                }
                _ => error,
            })?;
            if value.ty == Type::Unknown {
                known = false;
                continue;
            }
            self.assign(cx, &caught, base, item.pos)?;
            // A tuple cannot contain others.
            let single = handler.classes.as_ref().is_some_and(|all| all.len() == 1);
            let test = self.handles(cx, &caught, value, &mut ty, if single { 0 } else { 1 })?;
            tests = Some(match tests {
                Some(tests) => Expr { kind: ExprKind::Or(Box::new(tests), Box::new(test)), ty: Type::Bool, pos: item.pos },
                None => test,
            });
        }
        if ty == Type::Unknown && known && classes.is_some() {
            // It handles nothing.
            ty = base;
        }
        let test = match tests {
            Some(test) => Some((self.resolve(cx, &caught).expect("assigned above"), test)),
            None => None,
        };
        let scopes = cx.scopes.len();
        let mut var = None;
        if let Some(name) = &handler.name {
            // Every handler has a variable of its own, so that the variables
            // can have different types. In Python it is gone after the handler.
            let hidden = hidden_name(name, handler.pos);
            var = Some(self.assign(cx, &hidden, ty, handler.pos)?);
            cx.scopes.push((name.clone(), hidden));
        }
        cx.handlers += 1;
        let body = self.nested_block(cx, &handler.body)?;
        cx.handlers -= 1;
        cx.scopes.truncate(scopes);
        Ok(Handler { classes, test, var, body })
    }

    fn handled_class(&self, class: Class, ty: &mut Type, pos: Pos) -> Result<()> {
        if !class.0.is_exception {
            return err(pos, format!("'{}' is not an exception class", class.0.name));
        }
        *ty = ty.merge(Type::Class(class)).expect("exceptions have a common base class");
        Ok(())
    }

    /// Whether the exception in the variable `caught` is one of those that
    /// `value` stands for: a class, or a tuple of classes. Adds the classes to
    /// `ty`. Inside a tuple, `at` is the position from 1 on.
    fn handles(&mut self, cx: &mut Context, caught: &str, mut value: Expr, ty: &mut Type, at: usize) -> Result<Expr> {
        let pos = value.pos;
        let bool = |kind| Expr { kind, ty: Type::Bool, pos };
        if let Some(classes) = self.classes_of(value.ty) {
            let single = classes.len() == 1;
            let name = format!("{caught}:{at}");
            let mut result: Option<Expr> = None;
            let var = if single && calls::is_loaded(&value) { None } else { Some(self.assign_value(cx, &name, &mut value, pos)?) };
            for class in classes {
                self.handled_class(class, ty, pos)?;
                let family = self.family(class).into_iter().map(|class| class.0.id).collect();
                let object = Box::new(self.load(cx, caught, pos)?);
                let mut test = bool(ExprKind::IsInstance { object, classes: family, otherwise: false });
                if !single {
                    let (left, right) = (Box::new(self.load(cx, &name, pos)?), Box::new(self.class_value(cx, class, pos)?));
                    let same = bool(ExprKind::Is { left, right, negated: false });
                    test = bool(ExprKind::And(Box::new(same), Box::new(test)));
                }
                result = Some(match result {
                    Some(result) => bool(ExprKind::Or(Box::new(result), Box::new(test))),
                    None => test,
                });
            }
            let result = result.expect("there is a class");
            return Ok(match var {
                Some(var) => bool(ExprKind::Let { var, value: Box::new(value), body: Box::new(result) }),
                None => result,
            });
        }
        let name = format!("{caught}:tuple");
        match value.ty {
            Type::Tuple(types) if at == 0 => {
                let var = self.assign_value(cx, &name, &mut value, pos)?;
                let mut result = bool(ExprKind::Bool(false));
                for (index, item) in types.iter().enumerate() {
                    if *item == Type::Unknown {
                        continue;
                    }
                    let base = Box::new(self.load(cx, &name, pos)?);
                    let item = Expr { kind: ExprKind::TupleItem { base, index }, ty: *item, pos };
                    let test = self.handles(cx, caught, item, ty, index + 1)?;
                    result = if index == 0 { test } else { bool(ExprKind::Or(Box::new(result), Box::new(test))) };
                }
                Ok(bool(ExprKind::Let { var, value: Box::new(value), body: Box::new(result) }))
            }
            Type::Row(item) if *item == Type::Unknown && at == 0 => Ok(bool(ExprKind::Bool(false))),
            Type::Row(item) if at == 0 => {
                let list = self.tuple_to_list(cx, value)?;
                let var = self.assign(cx, &name, *item, pos)?;
                let item = self.load(cx, &name, pos)?;
                let element = Box::new(self.handles(cx, caught, item, ty, 1)?);
                let clause = Clause { pattern: Pattern::Var(var), iterable: Iterable::Sequence(list), conditions: Vec::new() };
                Ok(bool(ExprKind::Fold { fold: Fold::Any, element, clauses: vec![clause] }))
            }
            ty => err(pos, format!("'except' needs an exception class or a tuple of them, not {ty}")),
        }
    }

    pub(super) fn with_statement(
        &mut self,
        cx: &mut Context,
        manager: &ast::Expr,
        target: Option<&ast::Expr>,
        body: &[ast::Stmt],
        pos: Pos,
    ) -> Result<Stmt> {
        let at = manager.pos;
        let (manager, waits) = if let ast::ExprKind::Async(manager) = &manager.kind { (&**manager, true) } else { (manager, false) };
        let (enters, exits) = if waits { ("__aenter__", "__aexit__") } else { ("__enter__", "__exit__") };
        let mut manager = self.expr(cx, manager)?;
        self.soften(&mut manager);
        let class = match manager.ty {
            Type::Class(class) => Some(class),
            Type::Unknown => None,
            ty => return err(at, format!("'with' needs an object with {enters} and {exits}, not {ty}")),
        };
        let hidden = |what: &str| format!("{what}@{}:{}", at.line, at.col);
        let (object, kind, error) = (hidden("with"), hidden("type"), hidden("error"));
        let var = self.assign_value(cx, &object, &mut manager, pos)?;
        let mut enter = vec![Stmt::Assign { var, value: manager }];
        let types = [self.builtin_class(TYPE_CLASS), self.builtin_class("BaseException")];
        let mut clear = |s: &mut Self, name: &str, class| {
            let var = s.assign(cx, name, Type::Class(class), pos)?;
            enter.push(Stmt::Assign { var, value: Expr { kind: ExprKind::None, ty: Type::None, pos } });
            Ok(var)
        };
        let (kind_var, error_var) = (clear(self, &kind, types[0])?, clear(self, &error, types[1])?);
        let nothing = |ty| Expr { kind: ExprKind::None, ty, pos };

        let mut value = nothing(Type::Unknown);
        if class.is_some() {
            let object = self.load(cx, &object, at)?;
            value = self.invoke(cx, object, enters, Given::plain(Vec::new()), 0, at)?;
            if waits {
                value = self.wait_for(cx, value, at)?;
            }
        }
        enter.push(match target {
            Some(target) => {
                let pattern = self.bind(cx, target, value.ty, None)?;
                let ty = self.pattern_type(cx, &pattern, value.ty);
                self.refine(cx, &mut value, ty);
                Stmt::Unpack { pattern, value }
            }
            None => Stmt::Expr(value),
        });

        let before = without_deleted(cx.flow.clone(), body);
        let body = self.nested_block(cx, body)?;
        let after = std::mem::replace(&mut cx.flow, before.clone());
        let mut exit = nothing(Type::Unknown);
        let mut suppresses = false;
        if let Some(class) = class {
            let object = self.load(cx, &object, at)?;
            let mut args = vec![self.load(cx, &kind, at)?, self.load(cx, &error, at)?];
            // The class itself is only needed for some uses, and comes from the error.
            let needs_class = |def: &ast::FunctionDef| def.params.get(1).is_some_and(|param| !matches!(param.kind, ast::ParamKind::Rest) && needs_value(&def.body, &param.name));
            if self.methods_named(class, exits).any(needs_class) {
                let function = format!("_class_or_none{MODULE_MARK}_builtins");
                let error = self.load(cx, &error, at)?;
                args[0] = self.call_directly(cx, &function, None, Some(Given::plain(vec![error])), at)?;
            }
            // Making the traceback takes time, which most methods do not need.
            let uses = |def: &ast::FunctionDef| def.params.last().is_some_and(|param| uses_name(&def.body, &param.name));
            args.push(if self.methods_named(class, exits).any(uses) {
                let function = format!("_traceback_or_none{MODULE_MARK}_builtins");
                let error = self.load(cx, &error, at)?;
                self.call_directly(cx, &function, None, Some(Given::plain(vec![error])), at)?
            } else {
                nothing(Type::None)
            });
            exit = self.invoke(cx, object, exits, Given::plain(args), 0, at)?;
            if waits {
                exit = self.wait_for(cx, exit, at)?;
            }
            suppresses = !self.methods_named(class, exits).all(|def| never_suppresses(&def.body));
        }
        cx.flow = if suppresses { join(after, before) } else { after };
        let exit = Expr { kind: ExprKind::Truthy(Box::new(exit)), ty: Type::Bool, pos: at };
        Ok(Stmt::With { enter, body, exit, kind: kind_var, error: error_var })
    }

    /// Types `type(x).__name__`.
    pub(super) fn type_name(&mut self, cx: &mut Context, object: &ast::Expr, name: &str, pos: Pos) -> Result<Option<Expr>> {
        let ast::ExprKind::Call { function, args, keywords } = &object.kind else { return Ok(None) };
        let ([arg], true, true) = (&args[..], keywords.is_empty(), name == "__name__" && function == "type") else {
            return Ok(None);
        };
        if self.functions.contains_key("type") || self.module_names.contains("type") || self.class_named(cx, "type").is_some() {
            return Ok(None);
        }
        let arg = Box::new(self.expr(cx, arg)?);
        Ok(Some(Expr { kind: ExprKind::Builtin { builtin: Builtin::TypeName, arg }, ty: Type::Str, pos }))
    }
}
