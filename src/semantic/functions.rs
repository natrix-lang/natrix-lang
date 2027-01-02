//! Functions as values.
//!
//! The type of a function value says which functions it can be. A call through
//! it is compiled for each of them, and the value selects one at run time. A
//! function that captures variables is a separate one for every specialization
//! of the function around it, because the types of the variables may differ.
//!
//! Builtins, classes and methods become values with the help of small functions
//! that do nothing but call them, see [`Analyzer::wrapper`].

use super::*;
use ast::ParamKind;
use scopes::{label, Capture};

#[derive(Clone, PartialEq)]
pub(super) enum CallableKey {
    /// A function of the program. If it captures variables, `parent` is the
    /// instance of the function around it.
    Source { key: String, parent: Option<usize> },
    Builtin(String),
    Class(String),
    /// `Class.method`, also of builtin types.
    Method { class: String, name: String },
    /// Reading `Class.name`, as a function without parameters.
    Variable { class: String, name: String },
    /// `object.method`, by where it is in the program.
    Bound { name: String, instance: usize, pos: Pos },
}

/// A function that is used as a value.
pub(super) struct Callable {
    pub key: CallableKey,
    pub info: &'static FunctionInfo,
    ty: Type,
    /// For `object.method`, the type of the object.
    pub object: Type,
}

/// How often specializations of one function are nested through the functions
/// passed to them before they are made to share one.
/// The library has a function `_task_...` for each of them.
const TASK_METHODS: &[&str] = &[
    "add_done_callback", "cancel", "cancelled", "cancelling", "done", "exception", "get_name", "result", "set_exception", "set_name",
    "set_result", "uncancel",
];

const MAX_NESTING: usize = 4;
const MAX_INSTANCES: usize = 20_000;

/// What a call with names calls in a library class, if it has this, in place of `__call__`.
const NAMED_CALL: &str = "_call_named";

/// Builtins that only work when they are called by name.
const NOT_VALUES: &[&str] = &["range", "super"];

pub(super) const BUILTIN_TYPES: &[&str] = &["str", "list", "dict", "set", "frozenset", "tuple", "int", "float", "bool", "bytes", "complex"];

/// Python prints these like types.
const ITERATOR_TYPES: &[&str] = &["enumerate", "zip", "map", "filter", "reversed"];

const LIST_METHODS: &[&str] =
    &["append", "clear", "copy", "count", "extend", "index", "insert", "pop", "remove", "reverse", "sort"];
const DICT_METHODS: &[&str] = &["clear", "copy", "get", "pop", "popitem", "setdefault", "update"];
const SET_METHODS: &[&str] = &[
    "add", "clear", "copy", "difference", "difference_update", "discard", "intersection", "intersection_update",
    "isdisjoint", "issubset", "issuperset", "pop", "remove", "symmetric_difference", "symmetric_difference_update",
    "union", "update",
];
const FROZENSET_METHODS: &[&str] =
    &["copy", "difference", "intersection", "isdisjoint", "issubset", "issuperset", "symmetric_difference", "union"];
const STR_METHODS: &[&str] = &[
    "capitalize", "casefold", "center", "count", "endswith", "expandtabs", "find", "format", "format_map", "index", "isalnum",
    "isalpha", "isascii", "isdecimal", "isdigit", "isidentifier", "islower", "isnumeric", "isprintable", "isspace", "istitle", "isupper", "join", "ljust", "lower", "lstrip",
    "partition", "removeprefix", "removesuffix", "replace", "rfind", "rindex", "rjust", "rpartition", "rsplit",
    "rstrip", "split", "splitlines", "startswith", "strip", "swapcase", "title", "translate", "upper", "zfill",
];

/// What a call through a function value is for.
#[derive(Clone, Copy)]
enum Member<'m> {
    /// Calls the method of a class, or reads its variable.
    Of(&'m str, bool),
    /// Reads an attribute of the function itself.
    Get(&'m str),
    Set(&'m str),
    Del(&'m str),
}

/// The variable for an attribute of a function. `parent` is the function around
/// it, whose calls each have their own; empty for the module.
pub(super) fn attribute_variable(key: &str, name: &str, parent: &str) -> String {
    let place = if parent.is_empty() { "" } else { "@" };
    format!("attribute {name} of {}{place}", key.replace('@', " "))
}

/// The text that `__doc__` gives, without the indentation.
pub(super) fn doc(body: &[ast::Stmt]) -> Option<String> {
    let ast::StmtKind::Expr(ast::Expr { kind: ast::ExprKind::Str(text), .. }) = &body.first()?.kind else { return None };
    let (first, rest) = text.split_once('\n').map_or((&text[..], None), |(first, rest)| (first, Some(rest)));
    let mut out = first.trim_start_matches([' ', '\t']).to_string();
    let Some(rest) = rest else { return Some(out) };
    let indent = |line: &str| line.len() - line.trim_start_matches(' ').len();
    let margin = rest.split('\n').filter(|line| !line.trim_start_matches(' ').is_empty()).map(indent).min().unwrap_or(0);
    for line in rest.split('\n') {
        out.push('\n');
        out.push_str(&line[margin.min(indent(line))..]);
    }
    Some(out)
}

/// What `__module__` gives for something that is defined at `pos`.
pub(super) fn module_of(name: &str, pos: Pos) -> String {
    let full = with_module(name);
    match full.split_once(MODULE_MARK) {
        Some((module, _)) => module.to_string(),
        None if pos.line == 0 => "builtins".into(),
        None => "__main__".into(),
    }
}

fn unknown(pos: Pos) -> Expr {
    Expr { kind: ExprKind::None, ty: Type::Unknown, pos }
}

/// Whether a function passes its `**kwargs` on to others.
fn forwards_keywords(def: &ast::FunctionDef) -> bool {
    fn expr(e: &ast::Expr) -> bool {
        let own = match &e.kind {
            ast::ExprKind::Call { keywords, .. }
            | ast::ExprKind::MethodCall { keywords, .. }
            | ast::ExprKind::CallValue { keywords, .. } if keywords.iter().any(|(name, _)| name == "**") => true,
            // It can need the names.
            ast::ExprKind::Call { function, .. } => function.starts_with(ATTRIBUTES),
            _ => false,
        };
        own || e.children().into_iter().any(expr)
    }
    fn block(body: &[ast::Stmt]) -> bool {
        body.iter().any(|stmt| {
            let (exprs, blocks) = stmt.parts();
            let nested = matches!(&stmt.kind, ast::StmtKind::FunctionDef(def) if block(&def.body));
            nested || exprs.into_iter().any(expr) || blocks.into_iter().any(block)
        })
    }
    def.params.iter().any(|param| param.kind == ParamKind::KeywordRest) && block(&def.body)
}

/// Whether statements do nothing with the dict in a variable that could change
/// it: they read items, or pass it on as `**name`.
fn only_reads_dict(body: &[ast::Stmt], name: &str) -> bool {
    const READING: &[&str] = &["get", "items", "keys", "values", "copy"];
    const BUILTINS: &[&str] = &["print", "len", "str", "repr", "sorted", "list"];
    fn expr(e: &ast::Expr, name: &str) -> bool {
        use ast::ExprKind::*;
        let is = |e: &ast::Expr| matches!(&e.kind, Name(n) if n == name);
        let unpacked = |keywords: &[(String, ast::Expr)]| keywords.iter().filter(|(n, v)| n == "**" && is(v)).count();
        // How many of the direct children may be the variable.
        let allowed = match &e.kind {
            Name(n) => return n != name,
            Index { base, .. } => is(base) as usize,
            Contains { container, .. } => is(container) as usize,
            Unary { op: ast::UnaryOp::Not, operand } => is(operand) as usize,
            MethodCall { object, method, keywords, .. } => {
                (is(object) && READING.contains(&method.as_str())) as usize + unpacked(keywords)
            }
            Call { function, args, keywords } => {
                let reads = BUILTINS.contains(&function.as_str());
                unpacked(keywords) + if reads { args.iter().filter(|arg| is(arg)).count() } else { 0 }
            }
            CallValue { keywords, .. } => unpacked(keywords),
            Comprehension { clauses, .. } => clauses.iter().filter(|clause| is(&clause.iterable)).count(),
            _ => 0,
        };
        let children = e.children();
        let found = children.iter().filter(|child| is(child)).count();
        found <= allowed && children.into_iter().filter(|child| !is(child)).all(|child| expr(child, name))
    }
    fn mentions(e: &ast::Expr, name: &str) -> bool {
        matches!(&e.kind, ast::ExprKind::Name(n) if n == name) || e.children().into_iter().any(|e| mentions(e, name))
    }
    let mut names = HashSet::new();
    assigned_names(body, &mut names);
    !names.contains(name)
        && body.iter().all(|stmt| {
            let is = |e: &ast::Expr| matches!(&e.kind, ast::ExprKind::Name(n) if n == name);
            let own = match &stmt.kind {
                ast::StmtKind::AssignIndex { base, .. }
                | ast::StmtKind::AugAssignIndex { base, .. } => !is(base),
                ast::StmtKind::Delete(targets) => !targets.iter().any(|target| mentions(target, name)),
                ast::StmtKind::Unpack { target, .. } | ast::StmtKind::For { target, .. } => !mentions(target, name),
                ast::StmtKind::With { target: Some(target), .. } => !mentions(target, name),
                ast::StmtKind::FunctionDef(def) => only_reads_dict(&def.body, name),
                _ => true,
            };
            let loops_over = |e: &ast::Expr| matches!(stmt.kind, ast::StmtKind::For { .. }) && is(e);
            let (exprs, blocks) = stmt.parts();
            own && exprs.into_iter().all(|e| loops_over(e) || expr(e, name))
                && blocks.into_iter().all(|block| only_reads_dict(block, name))
        })
}

/// The name of a method without its class.
fn last_name(name: &str) -> &str {
    if name.starts_with('<') { name } else { name.rsplit('.').next().unwrap_or(name) }
}

impl<'a> Analyzer<'a> {
    // ---- Captured variables ----

    /// What identifies the function of an instance; empty for the module.
    pub(super) fn owner_key(&self, instance: usize) -> &str {
        if instance == 0 { "" } else { &self.instances[instance].name }
    }

    /// Finds the instance of a function among one and those around it.
    fn enclosing(&self, mut instance: usize, key: &str) -> usize {
        while self.owner_key(instance) != key {
            instance = self.instances[instance].parent.expect("captures lead to the function that has the variable");
        }
        instance
    }

    /// Whether a variable of an instance is kept in a cell.
    pub(super) fn is_cell(&self, instance: usize, name: &str) -> bool {
        let name = name.strip_suffix("@value").unwrap_or(name);
        let cells = if instance == 0 { &self.module_cells } else { &self.functions[&self.instances[instance].name].cells };
        cells.contains(name)
    }

    /// The local variable of an instance that a capture stands for.
    pub(super) fn captured_variable(&mut self, instance: usize, capture: &Capture) -> usize {
        let mut name = capture.name_in(self.owner_key(instance));
        if self.instances[instance].renamed.contains(&name) {
            name.push_str("@value");
        }
        if let Some(index) = self.instances[instance].locals.iter().position(|v| v.name == name) {
            return index;
        }
        let cell = self.is_cell(instance, &name);
        let locals = &mut self.instances[instance].locals;
        locals.push(Variable { name, ty: Type::Unknown, needs_flag: false, cell });
        locals.len() - 1
    }

    /// Gives captured variables the same types as in the function around.
    pub(super) fn share_types(&mut self, instance: usize) -> Result<()> {
        let Some(parent) = self.instances[instance].parent else { return Ok(()) };
        let source = &self.functions[&self.instances[instance].name];
        let (captures, pos) = (source.captures.clone(), source.pos);
        let first = self.instances[instance].args.len();
        for (i, capture) in captures.iter().enumerate() {
            let outer = self.captured_variable(parent, capture);
            let (a, b) = (self.instances[parent].locals[outer].ty, self.instances[instance].locals[first + i].ty);
            let Some(ty) = a.mix(b) else {
                return err(pos, format!("the variable '{}' is {a} outside this function, but {b} in it", label(&capture.name)));
            };
            self.changed |= ty != a || ty != b;
            self.instances[parent].locals[outer].ty = ty;
            self.instances[instance].locals[first + i].ty = ty;
        }
        Ok(())
    }

    /// The variables that a new instance gets for its captures.
    pub(super) fn capture_variables(&self, key: &str) -> Vec<Variable> {
        let variable = |c: &Capture| Variable { name: c.hidden(), ty: Type::Unknown, needs_flag: false, cell: c.cell };
        self.functions[key].captures.iter().map(variable).collect()
    }

    /// The names in `**kwargs`, if `value` is that of a function around here and
    /// they are known. Otherwise, the program looks at the dict when it runs.
    pub(super) fn keyword_names(&self, cx: &Context, value: &ast::Expr) -> Option<Vec<String>> {
        let ast::ExprKind::Name(name) = &value.kind else { return None };
        if cx.scoped(name) != name && !cx.scoped(name).contains('@') {
            return None;
        }
        let mut instance = cx.instance;
        while instance != 0 {
            let source = &self.functions[&self.instances[instance].name];
            if source.locals.contains(name) {
                let is_rest = source.def.params.iter().any(|p| p.name == *name && p.kind == ParamKind::KeywordRest);
                let known = is_rest && only_reads_dict(&source.def.body, name);
                return if known { self.instances[instance].keywords.clone() } else { None };
            }
            instance = self.instances[instance].parent?;
        }
        None
    }

    // ---- Creating values ----

    pub(super) fn callable(&mut self, key: CallableKey, name: &str, description: String) -> usize {
        if let Some(id) = self.callables.iter().position(|c| c.key == key) {
            return id;
        }
        let id = self.callables.len();
        let info: &'static FunctionInfo = Box::leak(Box::new(FunctionInfo { id, name: name.to_string(), description }));
        let ty = Type::Function(Functions(vec![info].leak()));
        self.callables.push(Callable { key, info, ty, object: Type::Unknown });
        id
    }

    pub(super) fn value(&self, function: usize, captures: Vec<Expr>, pos: Pos) -> Expr {
        Expr { kind: ExprKind::Function { function, captures }, ty: self.callables[function].ty, pos }
    }

    /// The name with those of the functions around it, as Python prints it.
    pub(super) fn qualified(&self, key: &str) -> String {
        match self.functions.get(key).map(|source| source.parent.as_str()) {
            None | Some("") => label(key).to_string(),
            Some(parent) => format!("{}.<locals>.{}", self.qualified(parent), label(key)),
        }
    }

    /// A function of the program as a value.
    pub(super) fn function_value(&mut self, cx: &mut Context, key: &str, pos: Pos) -> Result<Expr> {
        let source = &self.functions[key];
        let (def, captures) = (source.def, source.captures.clone());
        let parent = (!captures.is_empty()).then(|| self.enclosing(cx.instance, &source.parent));
        let mut values = Vec::new();
        for capture in &captures {
            if capture.default {
                let is_param = |param: &&ast::Param| scopes::default_capture(key, &param.name) == capture.name;
                let param = def.params.iter().find(is_param).expect("the capture belongs to a parameter");
                let default = param.default.as_ref().unwrap();
                let mut value = self.expr(cx, default)?;
                self.declare(cx, param.annotation.as_ref(), &mut value);
                self.assign_value(cx, &capture.name, &mut value, default.pos)?;
                values.push(value);
                continue;
            }
            if capture.owner == self.owner_key(cx.instance) {
                cx.captured.insert(capture.name.clone());
            }
            let index = self.captured_variable(cx.instance, capture);
            let (var, ty) = (VarRef::Local(index), self.instances[cx.instance].locals[index].ty);
            values.push(if capture.cell {
                Expr { kind: ExprKind::Cell(var), ty: Type::Unknown, pos }
            } else {
                Expr { kind: ExprKind::Load { var, name: capture.visible.clone(), checked: false }, ty, pos }
            });
        }
        let description = format!("function {} at", self.qualified(key));
        let id = self.callable(CallableKey::Source { key: key.to_string(), parent }, label(key), description);
        let mut value = self.value(id, values, pos);
        if label(key) == "<lambda>" {
            // Others get these where they are defined.
            let mut initial = Vec::new();
            self.initial_attributes(cx, key, pos, &mut initial)?;
            for (i, stmt) in initial.into_iter().enumerate().rev() {
                let store = match stmt {
                    Stmt::Assign { var, value } => Expr { kind: ExprKind::Store { var, value: Box::new(value) }, ty: Type::None, pos },
                    Stmt::Expr(renew) => renew,
                    _ => unreachable!("not made there"),
                };
                let done = self.hidden(cx.instance, format!("attribute{i}@{}:{}", pos.line, pos.col), Type::None);
                let ty = value.ty;
                value = Expr { kind: ExprKind::Let { var: done, value: Box::new(store), body: Box::new(value) }, ty, pos };
            }
        }
        Ok(value)
    }

    /// What decorators return for a function.
    pub(super) fn decorated(&mut self, cx: &mut Context, all: &[ast::Expr], key: &str, pos: Pos) -> Result<Expr> {
        let mut decorators = Vec::new();
        for decorator in all {
            decorators.push(self.expr(cx, decorator)?);
        }
        let mut value = self.function_value(cx, key, pos)?;
        for decorator in decorators.into_iter().rev() {
            let at = decorator.pos;
            value = self.call_value(cx, decorator, Given::plain(vec![value]), at)?;
        }
        Ok(value)
    }

    /// Types a nested or decorated `def`, or one whose name is a variable.
    pub(super) fn definition(&mut self, cx: &mut Context, def: &ast::FunctionDef, pos: Pos) -> Result<Stmt> {
        let mut value = self.decorated(cx, &def.decorators, &scopes::nested_key(&def.name, pos), pos)?;
        Ok(Stmt::Assign { var: self.assign_value(cx, &def.name, &mut value, pos)?, value })
    }

    /// The function that a name refers to where it is not a variable.
    pub(super) fn named_function(&mut self, cx: &mut Context, name: &str, pos: Pos) -> Result<Option<Expr>> {
        if cx.instance != 0 {
            let source = &self.functions[&self.instances[cx.instance].name];
            if let Some(key) = source.outer.get(name).cloned() {
                return self.function_value(cx, &key, pos).map(Some);
            }
        }
        let early = |defined: bool| match defined || cx.instance != 0 {
            true => Ok(()),
            false => err(pos, format!("'{name}' is used before it is defined")),
        };
        if let Some(class) = self.class_named(cx, name) {
            early(cx.defined.contains(&class.0.name) || self.classes[class.0.id].pos.line == 0)?;
            return self.class_value(cx, class, pos).map(Some);
        }
        // In the body of a class, a method can have another name.
        let name = &cx.scoped(name).to_string();
        if self.functions.contains_key(name) {
            early(cx.defined.contains(name))?;
            return self.function_value(cx, name, pos).map(Some);
        }
        if (BUILTINS.contains(&name.as_str()) || SEQUENCE_BUILTINS.contains(&name.as_str())) && !NOT_VALUES.contains(&name.as_str()) {
            let kind = if name == "type" || BUILTIN_TYPES.contains(&name.as_str()) || ITERATOR_TYPES.contains(&name.as_str()) { format!("class '{name}'") } else { format!("built-in function {name}") };
            let id = self.callable(CallableKey::Builtin(name.into()), name, kind);
            return Ok(Some(self.value(id, Vec::new(), pos)));
        }
        Ok(None)
    }

    /// A class as a function that creates objects.
    pub(super) fn class_value(&mut self, cx: &Context, class: Class, pos: Pos) -> Result<Expr> {
        let captures = self.captured_attributes(cx, class, pos)?.into_iter().map(|(_, value)| value).collect();
        let data = &self.classes[class.0.id];
        let (name, lookup) = (&class.0.name, data.lookup.clone());
        let imported = with_module(name).contains(MODULE_MARK);
        let module = if data.pos.line == 0 || imported || [RANGE, SLICE, BYTEARRAY, MEMORYVIEW].contains(&&name[..]) { "" } else { "__main__." };
        let description = match self.is_enum(class) {
            true => format!("enum '{}'", classes::last_part(name)),
            false if name == builtins::OBJECT => format!("class '{}'", label(name)),
            false => format!("class '{module}{}'", qualified(name)),
        };
        let id = self.callable(CallableKey::Class(lookup), classes::last_part(name), description);
        Ok(self.value(id, captures, pos))
    }

    /// The types of what the methods of a class use of functions around it.
    fn captured_types(&self, class: &str) -> Vec<Type> {
        let Some(local) = self.local_classes.get(class) else { return Vec::new() };
        let info = self.classes.iter().find(|c| c.lookup == *class).expect("the class exists").info;
        let ty = |capture: &Capture| info.field(&capture.hidden()).map_or(Type::Unknown, |field| self.fields[field.id].ty);
        local.captures.iter().map(ty).collect()
    }

    /// A method of a class as a function whose first argument is the object.
    pub(super) fn method_value(&mut self, class: Class, owner: Class, name: &str, pos: Pos) -> Expr {
        let description = format!("function {}.{name} at", owner.0.name);
        let class = self.classes[class.0.id].lookup.clone();
        let id = self.callable(CallableKey::Method { class, name: name.into() }, name, description);
        self.value(id, Vec::new(), pos)
    }

    /// Whether an expression names a builtin type such as `str`.
    pub(super) fn builtin_type<'n>(&self, cx: &Context, object: &'n ast::Expr) -> Option<&'n str> {
        let ast::ExprKind::Name(name) = &object.kind else { return None };
        let hidden = cx.scoped(name) != name || self.is_local(cx, name) || self.module_names.contains(name);
        (!hidden && !self.functions.contains_key(name) && BUILTIN_TYPES.contains(&name.as_str())).then_some(name)
    }

    /// Types a method of a builtin type, such as `str.upper`, as a value.
    pub(super) fn builtin_method(&mut self, cx: &Context, object: &ast::Expr, name: &str, pos: Pos) -> Option<Expr> {
        let class = self.builtin_type(cx, object)?.to_string();
        if matches!(name, "__name__" | "__qualname__" | "__module__") {
            let text = if name == "__module__" { "builtins".into() } else { class };
            return Some(Expr { kind: ExprKind::Str(text), ty: Type::Str, pos });
        }
        let description = format!("method '{name}' of '{class}' objects");
        let id = self.callable(CallableKey::Method { class, name: name.into() }, name, description);
        Some(self.value(id, Vec::new(), pos))
    }

    /// Types `object.name` for a method.
    pub(super) fn bound_method(&mut self, cx: &Context, mut object: Expr, name: &str, pos: Pos) -> Result<Expr> {
        let methods = match object.ty {
            Type::Class(_) => &[],
            Type::List(_) => LIST_METHODS,
            Type::Dict(..) => DICT_METHODS,
            Type::Set(_) => SET_METHODS,
            Type::Frozen(_) => FROZENSET_METHODS,
            Type::Str => STR_METHODS,
            Type::Task(_) => TASK_METHODS,
            _ => return err(pos, format!("{} has no attribute '{name}'", object.ty)),
        };
        let description = match object.ty {
            Type::Class(class) => format!("bound method {}.{name} of", class.0.name),
            // Indexing, see `key_function`.
            _ if name == "__getitem__" => String::new(),
            _ if !methods.contains(&name) => return err(pos, format!("{} has no attribute '{name}'", object.ty)),
            Type::List(_) => format!("built-in method {name} of list object at"),
            Type::Dict(..) => format!("built-in method {name} of dict object at"),
            Type::Set(_) => format!("built-in method {name} of set object at"),
            Type::Frozen(_) => format!("built-in method {name} of frozenset object at"),
            Type::Task(_) => format!("built-in method {name} of _asyncio.Task object at"),
            _ => format!("built-in method {name} of str object at"),
        };
        let key = CallableKey::Bound { name: name.into(), instance: cx.instance, pos };
        let id = self.callable(key, name, description);
        let known = self.callables[id].object;
        let Some(ty) = known.merge(object.ty) else {
            return err(pos, format!("the object of this method is both {known} and {}", object.ty));
        };
        self.changed |= ty != known;
        self.callables[id].object = ty;
        self.refine(cx, &mut object, ty);
        Ok(self.value(id, vec![object], pos))
    }

    // ---- Calls ----

    /// Finds or makes a function that calls something with the arguments given,
    /// and returns its key. The parameters are the arguments without a name,
    /// those with one, and for a method, the object.
    fn wrapper(&mut self, key: &CallableKey, given: &Given, pos: Pos) -> String {
        let count = given.positional.len();
        let named: Vec<&str> = given.named.iter().map(|(name, _)| name.as_str()).collect();
        let (name, kind) = match key {
            CallableKey::Source { .. } => unreachable!("functions of the program are called directly"),
            CallableKey::Builtin(name) => (name, "builtin"),
            CallableKey::Class(name) => (name, "class"),
            CallableKey::Method { class, name } => (name, class.as_str()),
            CallableKey::Variable { name, .. } => (name, "variable"),
            CallableKey::Bound { name, .. } => (name, "bound"),
        };
        let kind = if let CallableKey::Variable { class, .. } = key { format!("{kind} of {class}") } else { kind.into() };
        let unpacks = given.unpacked.is_some();
        let wrapper = format!("{name}@{kind}@{}:{}/{count}{}/{}", pos.line, pos.col, if unpacks { "*" } else { "" }, named.join(","));
        if self.functions.contains_key(&wrapper) {
            return wrapper;
        }
        let new = |kind| ast::Expr { kind, pos };
        let variable = |name: &str| new(ast::ExprKind::Name(name.into()));
        // No name in a program contains a space.
        let mut params: Vec<String> = (0..count).map(|i| format!("argument {i}")).collect();
        let mut args: Vec<ast::Expr> = params.iter().map(|name| variable(name)).collect();
        params.extend(named.iter().map(|name| format!("argument {name}")));
        let keywords = named.iter().map(|name| (name.to_string(), variable(&format!("argument {name}")))).collect();
        if unpacks {
            params.push("argument *".into());
            args.push(new(ast::ExprKind::Starred(Box::new(variable("argument *")))));
        }
        let mut holder = None;
        if let CallableKey::Class(name) | CallableKey::Method { class: name, .. } | CallableKey::Variable { class: name, .. } = key {
            // The function value has what the class captures.
            let captures = self.local_classes.get(name).map_or(&[][..], |class| &class.captures);
            params.extend(captures.iter().map(Capture::hidden));
            holder = captures.iter().find(|capture| class_variables::is_holder(&capture.name)).map(Capture::hidden);
        }
        let call = match key {
            CallableKey::Bound { .. } => {
                params.push("the object".into());
                let object = Box::new(variable("the object"));
                if name == "__getitem__" && args.len() == 1 {
                    ast::ExprKind::Index { base: object, index: Box::new(args.remove(0)) }
                } else {
                    // `__getattribute__` was asked when the value was made.
                    let reads = self.classes.iter().any(|data| self.asks_reading(data.info, name));
                    let method = if reads { format!("{}{name}", super::special::RAW_GET) } else { name.clone() };
                    ast::ExprKind::MethodCall { object, method, args, keywords }
                }
            }
            CallableKey::Method { class, .. } => {
                ast::ExprKind::MethodCall { object: Box::new(variable(class)), method: name.clone(), args, keywords }
            }
            CallableKey::Variable { class, .. } => {
                let is_moved = self.classes.iter().find(|data| data.lookup == *class).is_some_and(|data| self.is_property(data.info, name));
                let object = holder.filter(|_| is_moved).unwrap_or_else(|| class.clone());
                ast::ExprKind::Attribute { object: Box::new(variable(&object)), name: name.clone() }
            }
            _ => ast::ExprKind::Call { function: name.clone(), args, keywords },
        };
        let param = |name| ast::Param { name, kind: ParamKind::Plain, annotation: None, default: None };
        let def = ast::FunctionDef {
            name: name.clone(),
            params: params.into_iter().map(param).collect(),
            body: vec![ast::Stmt { kind: ast::StmtKind::Return(Some(new(call))), pos }],
            is_async: false,
            decorators: Vec::new(),
        };
        let source = Source::new(Box::leak(Box::new(def)), pos).expect("there is nothing wrong with it");
        self.functions.insert(wrapper.clone(), source);
        wrapper
    }

    /// Whether a value of a function can exist when the program runs. In early
    /// rounds, types may have led to specializations that nothing needs.
    fn is_live(&self, function: usize) -> bool {
        match self.callables[function].key {
            CallableKey::Source { parent: Some(instance), .. } | CallableKey::Bound { instance, .. } => self.live[instance],
            _ => true,
        }
    }

    pub(super) fn find_live(&mut self) {
        self.live.clear();
        for instance in &self.instances {
            let live = instance.visited && instance.parent.map_or(true, |parent| self.live[parent]);
            self.live.push(live);
        }
    }

    /// Types a call of the value of an expression.
    pub(super) fn call_value(&mut self, cx: &Context, mut callee: Expr, given: Given, pos: Pos) -> Result<Expr> {
        self.soften(&mut callee);
        let can_call = |ty| match ty {
            Type::Class(class) => self.has_method(class, "__call__"),
            ty => matches!(ty, Type::Function(_)),
        };
        self.only(&mut callee, can_call, "TypeError: '{}' object is not callable");
        if let Type::Class(class) = callee.ty {
            let is_named = !given.named.is_empty() && self.has_method(class, NAMED_CALL);
            return self.invoke(cx, callee, if is_named { NAMED_CALL } else { "__call__" }, given, 0, pos);
        }
        self.call_functions(cx, callee, None, given, pos)
    }

    /// Types `class.name(...)`, or without arguments `class.name`, for a value
    /// that is one of several classes.
    pub(super) fn call_member(&mut self, cx: &Context, class: Expr, name: &str, given: Option<Given>, pos: Pos) -> Result<Expr> {
        let is_call = given.is_some();
        self.call_functions(cx, class, Some(Member::Of(name, is_call)), given.unwrap_or(Given::plain(Vec::new())), pos)
    }

    // ---- Attributes of functions ----

    /// Whether the program assigns this attribute of one of the functions.
    pub(super) fn has_own_attribute(&self, ty: Type, name: &str) -> bool {
        let Type::Function(functions) = ty else { return false };
        functions.0.iter().any(|info| match &self.callables[info.id].key {
            CallableKey::Source { key, .. } => self.extra.contains(&(key.clone(), name.to_string())),
            _ => false,
        })
    }

    /// Types `function.name`, or an assignment of `value` to it.
    pub(super) fn function_attribute(&mut self, cx: &Context, function: Expr, name: &str, value: Option<Expr>, pos: Pos) -> Result<Expr> {
        const KNOWN: &[&str] = &["__name__", "__qualname__", "__doc__", "__module__", "__defaults__", "__kwdefaults__", "__self__", "__func__"];
        let Type::Function(functions) = function.ty else { return Ok(unknown(pos)) };
        let is_known = KNOWN.contains(&name);
        if value.is_none() && !is_known && !self.has_own_attribute(function.ty, name) {
            if !self.strict && self.assigned_attributes.contains(name) {
                return Ok(unknown(pos));
            }
            // A program can still ask, if it handles the answer.
            let handles = |classes: &Option<Vec<ast::Expr>>| classes.as_ref().map_or(true, |classes| classes.iter().any(|class| {
                let is_it = |class: &ast::Expr| matches!(&class.kind, ast::ExprKind::Name(name) if name == "AttributeError" || name == "Exception");
                is_it(class) || class.children().into_iter().any(is_it)
            }));
            if exceptions::any_statement(&self.module.body, &|stmt| matches!(&stmt.kind, ast::StmtKind::Try { handlers, .. } if handlers.iter().any(|handler| handles(&handler.classes)))) {
                let message = format!("AttributeError: 'function' object has no attribute '{name}'");
                return Ok(Expr { kind: ExprKind::Fail(message), ty: Type::Unknown, pos });
            }
            return err(pos, format!("function has no attribute '{name}', and nothing assigns it"));
        }
        if value.is_some() && matches!(name, "__defaults__" | "__kwdefaults__") {
            return err(pos, format!("'{name}' of a function cannot be assigned yet"));
        }
        if value.is_some() || self.has_own_attribute(function.ty, name) {
            let mut is_new = false;
            for info in functions.0 {
                let CallableKey::Source { key, .. } = &self.callables[info.id].key else {
                    if value.is_some() || !is_known {
                        return err(pos, format!("'{}' cannot have the attribute '{name}', because it is not a function written in Python", info.name));
                    }
                    continue;
                };
                if self.functions[key].class.is_some() && self.functions[key].pos.in_library() {
                    return err(pos, format!("'{}' cannot have the attribute '{name}'", info.name));
                }
                is_new |= self.extra.insert((key.clone(), name.to_string()));
            }
            if is_new || functions.0.iter().any(|info| !self.has_place(info.id, name)) {
                // The analysis starts again.
                return Ok(unknown(pos));
            }
        }
        match value {
            Some(value) => {
                if let Type::Function(functions) = function.ty {
                    for info in functions.0 {
                        if let CallableKey::Source { key, .. } = &self.callables[info.id].key {
                            self.function_stores.insert((key.clone(), name.to_string(), pos));
                        }
                    }
                }
                self.call_functions(cx, function, Some(Member::Set(name)), Given::plain(vec![value]), pos)
            }
            None => self.call_functions(cx, function, Some(Member::Get(name)), Given::plain(Vec::new()), pos),
        }
    }

    /// Types `del function.name`.
    pub(super) fn delete_attribute(&mut self, cx: &Context, function: Expr, name: &str, pos: Pos) -> Result<Expr> {
        if !self.has_own_attribute(function.ty, name) || name.starts_with("__") {
            if !self.strict {
                return Ok(unknown(pos));
            }
            return err(pos, format!("cannot delete the attribute '{name}' of a function"));
        }
        self.call_functions(cx, function, Some(Member::Del(name)), Given::plain(Vec::new()), pos)
    }

    /// The attributes that the program assigns to functions of a type.
    pub(super) fn function_names(&self, ty: Type) -> Vec<String> {
        let Type::Function(functions) = ty else { return Vec::new() };
        let mut names: Vec<String> = Vec::new();
        for info in functions.0 {
            let CallableKey::Source { key, .. } = &self.callables[info.id].key else { continue };
            for (_, name) in self.extra.iter().filter(|(function, name)| function == key && !name.starts_with("__")) {
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
        }
        names
    }

    /// Notes that an attribute gets a value of a type that is not fully known.
    /// Returns what is known by now.
    fn learn_attribute(&mut self, function: usize, name: &str, ty: Type) -> Type {
        let CallableKey::Source { key, parent } = self.callables[function].key.clone() else { return ty };
        let source = &self.functions[&key];
        let variable = attribute_variable(&key, name, &source.parent);
        let known = match (source.captures.iter().find(|c| c.name == variable).cloned(), parent) {
            (Some(capture), Some(parent)) => {
                let index = self.captured_variable(parent, &capture);
                &mut self.instances[parent].locals[index].ty
            }
            _ => match self.globals.iter().position(|global| global.name == variable) {
                Some(index) => &mut self.globals[index].ty,
                None => return ty,
            },
        };
        let merged = known.merge(ty).unwrap_or(ty);
        self.changed |= merged != *known;
        *known = merged;
        merged
    }

    /// Whether the attribute was known when the analysis started.
    fn has_place(&self, function: usize, name: &str) -> bool {
        let CallableKey::Source { key, .. } = &self.callables[function].key else { return true };
        let source = &self.functions[key];
        let variable = attribute_variable(key, name, &source.parent);
        if source.parent.is_empty() { self.module_names.contains(&variable) } else { source.captures.iter().any(|c| c.name == variable) }
    }

    /// Assigns the attributes that the program changes but Python sets, such as
    /// `__name__`, where the function is defined.
    pub(super) fn initial_attributes(&mut self, cx: &mut Context, key: &str, pos: Pos, out: &mut Vec<Stmt>) -> Result<()> {
        let names: Vec<String> = self.extra.iter().filter(|(function, _)| function == key).map(|(_, name)| name.clone()).collect();
        for name in names {
            let source = &self.functions[key];
            let variable = attribute_variable(key, &name, &source.parent);
            if let (false, Some(var)) = (source.parent.is_empty(), self.resolve(cx, &variable)) {
                // Each time, this is a new function.
                out.push(Stmt::Expr(Expr { kind: ExprKind::Renew(var), ty: Type::None, pos }));
            } else if label(key) == "<lambda>" && (!cx.breaks.is_empty() || !cx.scopes.is_empty()) {
                return err(pos, "a lambda in a loop outside of functions cannot have attributes");
            }
            let Some(value) = self.constant_attribute(key, &name, pos)? else { continue };
            if self.resolve(cx, &variable).is_none() {
                continue;
            }
            let mut value = self.expr(cx, &value)?;
            let var = self.assign_value(cx, &variable, &mut value, pos)?;
            out.push(Stmt::Assign { var, value });
        }
        Ok(())
    }

    /// The value that an attribute of a function has at first. `None` if there is
    /// no such attribute.
    fn constant_attribute(&self, key: &str, name: &str, pos: Pos) -> Result<Option<ast::Expr>> {
        let new = |kind| ast::Expr { kind, pos };
        let text = |text: String| Some(new(ast::ExprKind::Str(text)));
        let source = &self.functions[key];
        let constants = |keyword: bool| -> Result<Vec<(String, ast::Expr)>> {
            let mut found = Vec::new();
            for param in source.def.params.iter().filter(|param| (param.kind == ParamKind::KeywordOnly) == keyword) {
                let Some(default) = &param.default else { continue };
                let value = if calls::is_constant(default) {
                    default.clone()
                } else if key.contains('@') {
                    return err(pos, format!("'{name}' of a nested or decorated function only works if the defaults are constants"));
                } else {
                    new(ast::ExprKind::Name(calls::default_name(key, param)))
                };
                found.push((param.name.clone(), value));
            }
            Ok(found)
        };
        Ok(match name {
            "__name__" => text(plain(last_name(label(key))).to_string()),
            "__qualname__" => text(plain(&self.qualified(key))),
            "__module__" => text(module_of(key.split('@').next().unwrap_or(key), source.pos)),
            "__doc__" => Some(new(doc(&source.def.body).map_or(ast::ExprKind::None, ast::ExprKind::Str))),
            "__defaults__" => {
                let values: Vec<_> = constants(false)?.into_iter().map(|(_, value)| value).collect();
                Some(new(if values.is_empty() { ast::ExprKind::None } else { ast::ExprKind::Tuple(values) }))
            }
            "__kwdefaults__" => {
                let items: Vec<_> = constants(true)?.into_iter().map(|(name, value)| (new(ast::ExprKind::Str(name)), value)).collect();
                Some(new(if items.is_empty() { ast::ExprKind::None } else { ast::ExprKind::Dict(items) }))
            }
            _ => None,
        })
    }

    /// The function that reads or assigns an attribute of a function, with the
    /// function around it and the types of what the value carries along.
    fn attribute_function(&mut self, id: usize, name: &str, change: Member, pos: Pos) -> Result<(String, Option<usize>, Vec<Type>)> {
        let new = |kind| ast::Expr { kind, pos };
        let (what, set) = match change {
            Member::Set(_) => ("set", true),
            Member::Del(_) => ("del", false),
            _ => ("get", false),
        };
        let callable = self.callables[id].key.clone();
        let (mut key, mut parent, mut params, mut types) = (None, None, Vec::new(), Vec::new());
        match &callable {
            CallableKey::Source { key: function, parent: around } => (key, parent) = (Some(function.clone()), *around),
            CallableKey::Bound { .. } => {
                let object = self.callables[id].object;
                (params, types) = (vec!["the object".to_string()], vec![object]);
                if let Type::Class(class) = object {
                    key = self.find_member(class, &self.callables[id].info.name).map(|(_, member)| member.key);
                }
            }
            CallableKey::Method { class, name: method } => {
                let class = self.classes.iter().find(|c| c.lookup == *class).map(|c| c.info);
                key = class.and_then(|class| self.find_member(class, method)).map(|(_, member)| member.key);
            }
            CallableKey::Class(class) => {
                params = self.local_classes.get(class).into_iter().flat_map(|class| &class.captures).map(Capture::hidden).collect();
                types = self.captured_types(class);
            }
            _ => {}
        }
        let wrapper = format!("{}@{what} {name} of {id}@{}:{}", self.callables[id].info.name, pos.line, pos.col);
        if self.functions.contains_key(&wrapper) {
            return Ok((wrapper, parent, types));
        }
        let own = key.as_ref().filter(|key| matches!(callable, CallableKey::Source { .. }) && self.extra.contains(&((*key).clone(), name.to_string())));
        let (mut captures, mut around) = (Vec::new(), String::new());
        let body = if let CallableKey::Source { key, .. } = &callable {
            captures = self.functions[key].captures.clone();
            around = self.functions[key].parent.clone();
            match own {
                Some(key) => {
                    let variable = attribute_variable(key, name, &around);
                    if let Member::Del(_) = change {
                        ast::StmtKind::Delete(vec![new(ast::ExprKind::Name(variable))])
                    } else if set {
                        params.push("value".into());
                        ast::StmtKind::Assign { name: variable, annotation: None, value: new(ast::ExprKind::Name("value".into())) }
                    } else {
                        ast::StmtKind::Return(Some(new(ast::ExprKind::Name(variable))))
                    }
                }
                None => ast::StmtKind::Return(self.constant_attribute(key, name, pos)?),
            }
        } else {
            let value = match (&key, &callable, name) {
                (_, CallableKey::Bound { .. }, "__self__") => Some(new(ast::ExprKind::Name(params[0].clone()))),
                (Some(_), CallableKey::Bound { .. }, "__func__") => {
                    let Type::Class(class) = self.callables[id].object else { return err(pos, "only methods of objects have '__func__'") };
                    let lookup = self.classes[class.0.id].lookup.clone();
                    Some(new(ast::ExprKind::Attribute { object: Box::new(new(ast::ExprKind::Name(lookup))), name: self.callables[id].info.name.clone() }))
                }
                (Some(key), ..) => self.constant_attribute(key, name, pos)?,
                (None, CallableKey::Class(class), _) => {
                    Some(new(ast::ExprKind::Attribute { object: Box::new(new(ast::ExprKind::Name(class.clone()))), name: name.into() }))
                }
                (None, _, "__name__") => Some(new(ast::ExprKind::Str(self.callables[id].info.name.clone()))),
                (None, CallableKey::Method { class, name: method }, "__qualname__") => Some(new(ast::ExprKind::Str(format!("{class}.{method}")))),
                (None, CallableKey::Builtin(function), "__qualname__") => Some(new(ast::ExprKind::Str(function.clone()))),
                (None, CallableKey::Builtin(_), "__module__") => Some(new(ast::ExprKind::Str("builtins".into()))),
                _ => return err(pos, format!("'{name}' of '{}' is not supported yet", self.callables[id].info.name)),
            };
            ast::StmtKind::Return(value)
        };
        let param = |name| ast::Param { name, kind: ParamKind::Plain, annotation: None, default: None };
        let def = ast::FunctionDef {
            name: name.into(),
            params: params.into_iter().map(param).collect(),
            body: vec![ast::Stmt { kind: body, pos }],
            is_async: false,
            decorators: Vec::new(),
        };
        let mut source = Source::new(Box::leak(Box::new(def)), pos)?;
        source.locals.retain(|name| !name.starts_with("attribute "));
        (source.captures, source.parent) = (captures, around);
        self.functions.insert(wrapper.clone(), source);
        Ok((wrapper, parent, types))
    }

    /// The name of a type, and its value, for a function value that is one.
    pub(super) fn class_by_id(&mut self, cx: &Context, id: usize, pos: Pos) -> Result<Option<(String, Expr)>> {
        match self.callables[id].key.clone() {
            CallableKey::Class(name) => {
                let class = self.classes.iter().find(|class| class.lookup == name).expect("the class exists").info;
                Ok(Some((name, self.class_value(cx, class, pos)?)))
            }
            CallableKey::Builtin(name) if BUILTIN_TYPES.contains(&name.as_str()) => Ok(Some((name, self.value(id, Vec::new(), pos)))),
            _ => Ok(None),
        }
    }

    /// Calls each function that `callee` can be. With `member`, these are
    /// classes, of which something is called or read.
    fn call_functions(
        &mut self,
        cx: &Context,
        callee: Expr,
        member: Option<Member>,
        mut given: Given,
        pos: Pos,
    ) -> Result<Expr> {
        let functions = match callee.ty {
            Type::Function(functions) => functions.0,
            Type::Unknown => return Ok(unknown(pos)),
            // Fails if it ever runs.
            Type::None => &[],
            ty => return err(pos, format!("this is {ty}, which cannot be called")),
        };
        let (mut ty, mut targets, mut returns) = (Type::Unknown, Vec::new(), false);
        // The list that is unpacked, for functions that get it as a whole.
        let mut whole = None;
        // Calling one of several functions with the wrong arguments is an error when it
        // happens. If none of them fits, the program is rejected.
        let mut wrong: Vec<Option<String>> = Vec::new();
        if member.is_none() && functions.len() > 1 {
            wrong = functions.iter().map(|info| self.misfit(info.id, &given)).collect();
            if wrong.iter().all(Option::is_some) {
                wrong.clear();
            }
        }
        let wrong: HashMap<usize, String> = functions.iter().zip(wrong).filter_map(|(info, text)| Some((info.id, text?))).collect();
        for info in functions {
            if self.strict && !self.is_live(info.id) {
                continue;
            }
            if let Some(text) = wrong.get(&info.id) {
                let text = Expr { kind: ExprKind::Str(text.clone()), ty: Type::Str, pos };
                let Some(function) = self.specialize(&format!("_misfit{MODULE_MARK}_builtins"), vec![Type::Str], pos)? else { continue };
                given.values.push(text);
                targets.push((vec![info.id], Target { function, passed: vec![Passed::Arg(given.values.len() - 1)] }));
                continue;
            }
            if let Some(change @ (Member::Get(name) | Member::Set(name) | Member::Del(name))) = member {
                let (wrapper, parent, carried) = self.attribute_function(info.id, name, change, pos)?;
                let mut types: Vec<Type> = given.values.iter().map(|value| value.ty).collect();
                if let Some(ty) = types.first_mut().filter(|ty| ty.has_unknown()) {
                    // Uses of the attribute show what is in an empty list.
                    *ty = self.learn_attribute(info.id, name, *ty);
                }
                types.extend(carried);
                let Some(function) = self.specialize_in(&wrapper, parent, types, None, pos)? else { continue };
                for (i, value) in given.values.iter_mut().enumerate() {
                    let ty = self.instances[function].args[i];
                    self.refine(cx, value, ty);
                }
                let ret = self.instances[function].ret;
                let Some(merged) = ty.mix(ret) else {
                    return err(pos, format!("the attribute '{name}' of these functions is {ty} and {ret}"));
                };
                (ty, returns) = (merged, true);
                targets.push((vec![info.id], Target { function, passed: (0..given.values.len()).map(Passed::Arg).collect() }));
                continue;
            }
            let key = match (self.callables[info.id].key.clone(), member) {
                (CallableKey::Class(class), Some(Member::Of(name, true))) => CallableKey::Method { class, name: name.into() },
                (CallableKey::Class(class), Some(Member::Of(name, false))) => CallableKey::Variable { class, name: name.into() },
                (key, _) => key,
            };
            let target = match key {
                CallableKey::Source { key, parent } => {
                    let outer = std::mem::replace(&mut self.callee_parent, parent);
                    let passed = self.match_arguments(cx, &key, &mut given, 0, pos);
                    self.callee_parent = outer;
                    let mut passed = passed?;
                    let captures = self.functions[&key].captures.clone();
                    for passed in &mut passed {
                        if let (Passed::Captured(i, ty), Some(parent)) = (passed, parent) {
                            let index = self.captured_variable(parent, &captures[*i]);
                            *ty = self.instances[parent].locals[index].ty;
                        }
                    }
                    let types = self.passed_types(&passed, &given.values)?;
                    let keywords = self.passed_keywords(&key, &passed);
                    let Some(function) = self.specialize_in(&key, parent, types, keywords, pos)? else { continue };
                    self.pass(cx, function, &mut passed, &mut given.values);
                    Target { function, passed }
                }
                key => {
                    if given.options.is_some() {
                        return err(pos, format!("cannot unpack a dict into '{}' when it is used as a value", info.name));
                    }
                    if let CallableKey::Bound { name, .. } = &key {
                        self.learn_items(info.id, name, &given);
                    }
                    let wrapper = self.wrapper(&key, &given, pos);
                    if let (None, Some(list)) = (whole, self.unpacked_list(cx, &given)?) {
                        whole = Some(given.values.len());
                        given.values.push(list);
                    }
                    let order: Vec<usize> =
                        given.positional.iter().copied().chain(given.named.iter().map(|(_, i)| *i)).chain(whole).collect();
                    let mut types: Vec<Type> = order.iter().map(|i| given.values[*i].ty).collect();
                    if let CallableKey::Bound { .. } = key {
                        types.push(self.callables[info.id].object);
                    }
                    if let CallableKey::Class(name) | CallableKey::Method { class: name, .. } | CallableKey::Variable { class: name, .. } = &key {
                        types.extend(self.captured_types(name));
                    }
                    let Some(function) = self.specialize(&wrapper, types, pos)? else { continue };
                    if let CallableKey::Bound { .. } = key {
                        // The method may show what the object contains.
                        let found = self.instances[function].args[order.len()];
                        let known = self.callables[info.id].object;
                        let ty = known.merge(found).unwrap_or(known);
                        self.changed |= ty != known;
                        self.callables[info.id].object = ty;
                    }
                    for (i, arg) in order.iter().enumerate() {
                        let ty = self.instances[function].args[i];
                        self.refine(cx, &mut given.values[*arg], ty);
                    }
                    Target { function, passed: order.into_iter().map(Passed::Arg).collect() }
                }
            };
            if self.instances[target.function].never_returns {
                targets.push((vec![info.id], target));
                continue;
            }
            returns = true;
            let ret = self.instances[target.function].ret;
            let Some(merged) = ty.mix(ret) else {
                return err(pos, format!("the functions that this can call return {ty} and {ret}"));
            };
            ty = merged;
            targets.push((vec![info.id], target));
        }
        if (self.strict && targets.is_empty()) || (!returns && !targets.is_empty()) {
            ty = Type::None;
        }
        if self.strict && ty == Type::Unknown {
            return err(pos, "cannot infer what this call returns; does the function always call itself?");
        }
        if ty.is_heap() && !ty.is_nullable() {
            // All functions must agree on what is in containers.
            for (_, target) in &targets {
                let instance = &mut self.instances[target.function];
                if instance.never_returns {
                    continue;
                }
                let ty = if let Type::Optional(_) = instance.ret { ty } else { ty.some() };
                let ty = instance.ret.shaped(ty);
                if instance.ret != Type::None {
                    self.changed |= instance.ret != ty;
                    instance.ret = ty;
                }
            }
        }
        Ok(Expr { kind: ExprKind::CallValue { callee: Box::new(callee), targets, args: given.values }, ty, pos })
    }

    /// The error that Python raises if a function does not accept the arguments of a call,
    /// as far as that only depends on how many there are and on their names.
    fn misfit(&self, id: usize, given: &Given) -> Option<String> {
        if given.unpacked.is_some() || given.options.is_some() {
            return None;
        }
        let member = |class: Class, name: &str| self.find_member(class, name).map(|(_, member)| member.key);
        let (key, skipped) = match &self.callables[id].key {
            CallableKey::Source { key, .. } => (key.clone(), 0),
            CallableKey::Class(class) => {
                let class = self.classes.iter().find(|data| data.lookup == *class)?.info;
                if self.is_enum(class) || class.0.is_named_tuple || self.find_member(class, super::special::MAKE).is_some() {
                    return None;
                }
                (member(class, "__init__")?, 1)
            }
            CallableKey::Bound { name, .. } => {
                let Type::Class(class) = self.callables[id].object else { return None };
                let found = self.find_member(class, name)?.1;
                (found.key, (found.kind != classes::Kind::Static) as usize)
            }
            _ => return None,
        };
        let source = self.functions.get(&key)?;
        let params = &source.def.params;
        let plain_params: Vec<&ast::Param> = params.iter().filter(|param| matches!(param.kind, ParamKind::Plain | ParamKind::PositionalOnly)).collect();
        let has = |kind: ParamKind| params.iter().any(|param| param.kind == kind);
        let title = format!("{}()", plain(&self.qualified(&key)));
        let s = |count: usize| if count == 1 { "" } else { "s" };
        for (name, _) in &given.named {
            let known = params.iter().any(|param| param.name == *name && matches!(param.kind, ParamKind::Plain | ParamKind::KeywordOnly));
            if !known && !has(ParamKind::KeywordRest) {
                return Some(format!("{title} got an unexpected keyword argument '{name}'"));
            }
        }
        let count = given.positional.len() + skipped;
        if count > plain_params.len() && !has(ParamKind::Rest) {
            let least = plain_params.iter().filter(|param| param.default.is_none()).count();
            let most = plain_params.len();
            let accepted = if least < most { format!("from {least} to {most} positional arguments") } else { format!("{most} positional argument{}", s(most)) };
            return Some(format!("{title} takes {accepted} but {count} {} given", if count == 1 { "was" } else { "were" }));
        }
        let missing: Vec<String> = plain_params.iter().skip(count)
            .filter(|param| param.default.is_none() && !given.named.iter().any(|(name, _)| *name == param.name))
            .map(|param| format!("'{}'", param.name)).collect();
        let list = match &missing[..] {
            [] => return None,
            [one] => one.clone(),
            [a, b] => format!("{a} and {b}"),
            [first @ .., last] => format!("{}, and {last}", first.join(", ")),
        };
        Some(format!("{title} missing {} required positional argument{}: {list}", missing.len(), s(missing.len())))
    }

    /// Learns what is in a list from what a call of its method adds.
    fn learn_items(&mut self, function: usize, method: &str, given: &Given) {
        let object = self.callables[function].object;
        let Type::List(_) = object else { return };
        let added = |i: usize| given.positional.get(i).map(|i| given.values[*i].ty);
        let ty = match method {
            "append" => added(0).map(Type::list),
            "insert" => added(1).map(Type::list),
            "extend" => added(0).filter(|ty| matches!(ty, Type::List(_))),
            _ => None,
        };
        if let Some(ty) = ty.and_then(|ty| object.merge(ty)) {
            self.changed |= ty != object;
            self.callables[function].object = ty;
        }
    }

    /// Types a call with arguments that are not typed yet.
    pub(super) fn call_with(
        &mut self,
        cx: &mut Context,
        callee: Expr,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        match self.given(cx, args, keywords)? {
            Some(given) => self.call_value(cx, callee, given, pos),
            None => Ok(unknown(pos)),
        }
    }

    /// The names in `**kwargs`, if they are known and make a difference.
    pub(super) fn passed_keywords(&self, key: &str, passed: &[Passed]) -> Option<Vec<String>> {
        if !forwards_keywords(self.functions[key].def) {
            return None;
        }
        passed.iter().find_map(|passed| match passed {
            Passed::Dict { items, rest: None, .. } => Some(items.iter().map(|(name, _)| name.clone()).collect()),
            _ => None,
        })
    }

    /// Functions that wrap others can be nested without end, as in
    /// `f = twice(f)` in a loop. This finds an instance to share in that case.
    pub(super) fn shared_instance(&self, key: &str, parent: Option<usize>, types: &[Type], pos: Pos) -> Result<Option<usize>> {
        fn functions(ty: Type, out: &mut Vec<usize>) {
            match ty {
                Type::Function(all) => out.extend(all.0.iter().map(|info| info.id)),
                Type::List(item) | Type::Row(item) => functions(*item, out),
                Type::Dict(key, value) => {
                    functions(*key, out);
                    functions(*value, out);
                }
                Type::Tuple(items) => items.iter().for_each(|item| functions(*item, out)),
                _ => ty.parts().into_iter().flatten().for_each(|(ty, _)| functions(ty, out)),
            }
        }
        if self.instances.len() > MAX_INSTANCES {
            return err(pos, format!("'{}' needs too many specializations", label(key)));
        }
        let mut found: Vec<usize> = Vec::new();
        let mut waiting = Vec::new();
        types.iter().for_each(|ty| functions(*ty, &mut waiting));
        let mut seen = HashSet::new();
        while let Some(id) = waiting.pop() {
            if !seen.insert(id) {
                continue;
            }
            functions(self.callables[id].object, &mut waiting);
            let mut next = match self.callables[id].key {
                CallableKey::Source { parent, .. } => parent,
                CallableKey::Bound { instance, .. } => Some(instance),
                _ => None,
            };
            while let Some(instance) = next {
                if instance == 0 || found.contains(&instance) {
                    break;
                }
                found.push(instance);
                self.instances[instance].args.iter().for_each(|ty| functions(*ty, &mut waiting));
                next = self.instances[instance].parent;
            }
        }
        let same: Vec<usize> = found.into_iter().filter(|i| self.instances[*i].name == key).collect();
        if same.len() < MAX_NESTING {
            return Ok(None);
        }
        let fits = |i: &usize| {
            let instance = &self.instances[*i];
            let mergeable = instance.args.iter().zip(types).all(|(a, b)| {
                let is_function = matches!((a, b), (Type::Function(_), Type::Function(_)));
                is_function || a.is_compatible(*b) || (a.merge(*b).is_some() && a.item() != Type::Unknown)
            });
            instance.parent == parent && mergeable
        };
        Ok(same.into_iter().filter(fits).max())
    }

    // ---- Builtins that take functions ----

    /// Types `map(...)` or `filter(...)` in a loop, and what it yields.
    pub(super) fn mapped(&mut self, cx: &mut Context, args: &[ast::Expr], filter: bool, pos: Pos) -> Result<(Iterable, Type)> {
        let (function, rest) = match args {
            [function, rest @ ..] if rest.len() == 1 || (!filter && !rest.is_empty()) => (function, rest),
            _ if filter => return err(pos, "filter() takes a function and something iterable"),
            _ => return err(pos, "map() takes a function and at least one thing to iterate over"),
        };
        let at = format!("@map{}:{}", pos.line, pos.col);
        let assigned = if filter && matches!(function.kind, ast::ExprKind::None) {
            None
        } else {
            let mut value = self.expr(cx, function)?;
            Some((self.assign_value(cx, &format!("function{at}"), &mut value, pos)?, value))
        };
        let (mut inner, mut types) = (Vec::new(), Vec::new());
        for iterable in rest {
            let (iterable, ty) = self.iterable(cx, iterable)?;
            inner.push(iterable);
            types.push(ty);
        }
        let mut patterns = Vec::new();
        for (i, (iterable, ty)) in inner.iter_mut().zip(types).enumerate() {
            let var = self.assign(cx, &format!("item{i}{at}"), ty, pos)?;
            let ty = self.variable(cx, var).ty;
            self.refine_iterable(cx, iterable, ty)?;
            patterns.push(Pattern::Var(var));
        }
        let (inner, pattern) = match patterns.len() {
            1 => (inner.remove(0), patterns.remove(0)),
            _ => (Iterable::Zip(inner), Pattern::Tuple(patterns, pos)),
        };
        let items = (0..rest.len()).map(|i| self.load(cx, &format!("item{i}{at}"), pos)).collect::<Result<Vec<_>>>()?;
        let item_type = items[0].ty;
        let mut call = match &assigned {
            None => items.into_iter().next().unwrap(),
            Some(_) => {
                let callee = self.load(cx, &format!("function{at}"), pos)?;
                self.call_value(cx, callee, Given::plain(items), pos)?
            }
        };
        let (result, ty) = if filter {
            if call.ty != Type::Bool {
                call = Expr { kind: ExprKind::Truthy(Box::new(call)), ty: Type::Bool, pos };
            }
            let Pattern::Var(item) = pattern else { unreachable!("filter() has one iterable") };
            (item, item_type)
        } else {
            let var = self.assign_value(cx, &format!("result{at}"), &mut call, pos)?;
            (var, self.variable(cx, var).ty)
        };
        Ok((Iterable::Map { function: assigned, inner: Box::new(inner), pattern, call, result, filter }, ty))
    }

    /// Types the function that is given as `key=...`.
    fn key_function(&mut self, cx: &mut Context, key: &ast::Expr) -> Result<Expr> {
        if let ast::ExprKind::Attribute { object, name } = &key.kind {
            if name == "get" && self.builtin_type(cx, object).is_none() {
                // `max(d, key=d.get)` is common, but get() without a default
                // may return None. All keys should be there, so index instead.
                let mut object = self.expr(cx, object)?;
                self.some_object(&mut object, name);
                if let Type::Dict(..) = object.ty {
                    return self.bound_method(cx, object, "__getitem__", key.pos);
                }
            }
        }
        self.expr(cx, key)
    }

    /// Types an operation on a list that orders its items by what a function
    /// returns for them. `option` is its last argument.
    pub(super) fn by_key(
        &mut self,
        cx: &mut Context,
        mut list: Expr,
        key: &ast::Expr,
        option: Expr,
        method: Method,
        pos: Pos,
    ) -> Result<Expr> {
        let at = format!("@key{}:{}", pos.line, pos.col);
        let (list_name, key_name, item_name) = (format!("list{at}"), format!("function{at}"), format!("item{at}"));
        let list_var = self.assign_value(cx, &list_name, &mut list, pos)?;
        let mut function = self.key_function(cx, key)?;
        let key_var = self.assign_value(cx, &key_name, &mut function, pos)?;
        let items = self.load(cx, &list_name, pos)?;
        self.known_items(&items)?;
        let item = self.assign(cx, &item_name, items.ty.item(), pos)?;
        let callee = self.load(cx, &key_name, pos)?;
        let arg = self.load(cx, &item_name, pos)?;
        let element = self.call_value(cx, callee, Given::plain(vec![arg]), pos)?;
        if !element.ty.is_ordered() && (self.strict || element.ty != Type::None) {
            return err(key.pos, format!("the key is {}, which has no order", element.ty));
        }
        let clause = Clause { pattern: Pattern::Var(item), iterable: Iterable::Sequence(items), conditions: Vec::new() };
        let ty = element.ty.list();
        let keys = ExprKind::Comprehension { element: Box::new(element), value: None, clauses: vec![clause] };
        let keys = Expr { kind: keys, ty, pos };
        let object = Box::new(self.load(cx, &list_name, pos)?);
        let ty = match method {
            Method::ListSortBy => Type::None,
            Method::ListExtremeBy => object.ty.item(),
            _ => object.ty,
        };
        let body = Expr { kind: ExprKind::Method { method, object, args: vec![keys, option] }, ty, pos };
        let body = Expr { kind: ExprKind::Let { var: key_var, value: Box::new(function), body: Box::new(body) }, ty, pos };
        Ok(Expr { kind: ExprKind::Let { var: list_var, value: Box::new(list), body: Box::new(body) }, ty, pos })
    }

    // ---- Results ----

    /// What the runtime must know about all functions that are values.
    pub(super) fn function_values(&mut self) -> Vec<FunctionValue> {
        let mut values = Vec::new();
        for id in 0..self.callables.len() {
            let captures = match self.callables[id].key.clone() {
                CallableKey::Source { key, parent: Some(parent) } => {
                    let captures = self.functions[&key].captures.clone();
                    let captured = |c: &Capture| {
                        let index = self.captured_variable(parent, c);
                        Captured { ty: self.instances[parent].locals[index].ty, cell: c.cell }
                    };
                    captures.iter().map(captured).collect()
                }
                CallableKey::Class(name) => {
                    self.captured_types(&name).into_iter().map(|ty| Captured { ty, cell: false }).collect()
                }
                CallableKey::Bound { .. } => vec![Captured { ty: self.callables[id].object, cell: false }],
                _ => Vec::new(),
            };
            values.push(FunctionValue { info: self.callables[id].info, captures });
        }
        values
    }

    /// Reports nested functions that were not checked, because nothing calls
    /// them although the function around them runs.
    pub(super) fn nested_warnings(&self) -> Vec<(Pos, String)> {
        let runs = |key: &str| self.instances.iter().any(|instance| instance.name == key);
        let mut unused: Vec<(&String, &Source)> = self
            .functions
            .iter()
            .filter(|(key, source)| key.contains('@') && source.class.is_none() && (source.parent.is_empty() || runs(&source.parent)) && !runs(key))
            .collect();
        unused.sort_by_key(|(_, source)| (source.pos.line, source.pos.col));
        let describe = |(key, source): (&String, &Source)| {
            let what = if label(key) == "<lambda>" { "this lambda".into() } else { format!("function '{}'", label(key)) };
            (source.pos, format!("{what} is never called, so it was not type-checked or compiled"))
        };
        unused.into_iter().map(describe).collect()
    }
}
