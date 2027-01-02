//! Builtins that ask about a value or a class: `callable`, `id`, `type`, `issubclass`,
//! `hasattr`, `getattr` with a default, `vars` and `dir`.
//!
//! Most answers follow from the types. What only the running program knows, such as
//! whether an object has an attribute yet, is asked by functions that are made here.

use super::classes::Kind;
use super::functions::{CallableKey, BUILTIN_TYPES};
use super::*;
use crate::copies;
use crate::typing::{PROTOCOL, RUNTIME_PROTOCOL};
use crate::error::{LIBRARY_FILES, LINE_BITS};

#[path = "builtin_names.rs"]
mod names;

/// Special methods that an object only has if its class defines them, besides those
/// of builtin types.
const PROTOCOLS: &[&str] = &[
    "__call__", "__enter__", "__exit__", "__aenter__", "__aexit__", "__aiter__", "__anext__", "__await__", "__get__", "__set__",
    "__delete__", "__set_name__", "__fspath__", "__missing__", "__copy__", "__deepcopy__", "__getattr__", "__matmul__",
    "__rmatmul__", "__imatmul__", "__buffer__", "__complex__", "__bytes__", "__post_init__", "__del__", "__length_hint__",
];

/// The class of what `object()` makes.
pub(super) const OBJECT: &str = "object¦_object";

/// A class that a program names.
#[derive(Clone, PartialEq)]
enum Named {
    Builtin(String),
    Class(Class),
    /// Everything belongs to it.
    Object,
}

fn has_word(words: &str, word: &str) -> bool {
    words.split_whitespace().any(|known| known == word)
}

fn is_dunder(name: &str) -> bool {
    name.len() > 4 && name.starts_with("__") && name.ends_with("__")
}

/// The names of what values of a builtin type have.
fn builtin_names(ty: Type) -> Option<&'static str> {
    let name = ty.python_name();
    let name = if name == "bool" { "int" } else { &name };
    names::OF_BUILTINS.iter().find(|(known, _)| *known == name).map(|(_, names)| *names)
}

impl<'a> Analyzer<'a> {
    /// Types a call of one of these builtins.
    pub(super) fn question(
        &mut self,
        cx: &mut Context,
        name: &str,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Option<Expr>> {
        if let ("_attribute", [object, attribute], true) = (name, args, pos.in_library()) {
            let given = vec![self.expr(cx, object)?, self.expr(cx, attribute)?];
            return self.any_attribute(cx, given, pos).map(Some);
        }
        if let ("_row_at", [columns, index], true) = (name, args, pos.in_library()) {
            let typed = self.expr(cx, columns)?;
            let item = match typed.ty {
                Type::List(Type::List(item)) if **item != Type::Unknown => **item,
                _ => return self.call(cx, &format!("_row{MODULE_MARK}_builtins"), args, keywords, pos).map(Some),
            };
            let given = vec![self.index(cx, index)?];
            return Ok(Some(Self::method_call(Method::ListsRow, typed, given, item.row().or_none())));
        }
        if let ("_has_items", [object], true) = (name, args, pos.in_library()) {
            let object = self.expr(cx, object)?;
            let nothing = Expr { kind: ExprKind::Bool(false), ty: Type::Bool, pos };
            // Classes of the library have all that they can do.
            return Ok(Some(self.attribute_exists(cx, object, "__getitem__", pos).unwrap_or(nothing)));
        }
        if self.functions.contains_key(name) || !matches!(name, "callable" | "id" | "ascii" | "hasattr" | "getattr" | "vars" | "vars@now" | "dir") {
            return Ok(None);
        }
        let plain = keywords.is_empty() && !args.iter().any(|arg| matches!(arg.kind, ast::ExprKind::Starred(_)));
        match (name, args) {
            ("callable", [value]) if plain => {
                let value = self.expr(cx, value)?;
                self.is_callable(cx, value, pos)
            }
            ("id", [value]) if plain => {
                let arg = Box::new(self.expr(cx, value)?);
                Ok(Expr { kind: ExprKind::Builtin { builtin: Builtin::Id, arg }, ty: Type::Int, pos })
            }
            ("ascii", [value]) if plain => {
                let arg = Box::new(self.expr(cx, value)?);
                let text = Expr { kind: ExprKind::Builtin { builtin: Builtin::Repr, arg }, ty: Type::Str, pos };
                self.native(cx, "str_ascii", vec![text], pos)
            }
            ("hasattr" | "getattr", [object, ast::Expr { kind: ast::ExprKind::Str(attribute), .. }, default @ ..]) if plain => {
                self.ask_attribute(cx, object, attribute, default.first(), pos)
            }
            ("vars@now", [object]) if plain => self.attributes_of(cx, object, pos),
            ("vars", [_]) if plain => {
                err(pos, "vars() can only be used at once here, as in vars(x).items() or print(vars(x)); write dict(vars(x)) to keep a copy")
            }
            ("vars", []) => err(pos, "vars() without an argument is not possible, because variables have no names in the compiled program"),
            ("dir", []) => err(pos, "dir() without an argument is not possible, because variables have no names in the compiled program"),
            ("dir", [object]) if plain => self.dir_names(cx, object, pos),
            _ => err(pos, format!("{}() takes exactly one argument", name.trim_end_matches("@now"))),
        }
        .map(Some)
    }

    // ---- Functions that are made here ----

    /// Calls a function with the parameters `object` and `default`, which `body` makes
    /// if it does not exist yet.
    fn ask(&mut self, cx: &Context, key: String, given: Vec<Expr>, pos: Pos, body: impl FnOnce(&mut Self, Pos) -> Result<Vec<ast::StmtKind>>) -> Result<Expr> {
        if !self.functions.contains_key(&key) {
            // Errors inside belong to the caller, like those of library modules.
            let at = Pos { line: LIBRARY_FILES << LINE_BITS | pos.line_in_file(), ..pos };
            let body = body(self, at)?;
            let param = |name: &&str| ast::Param { name: name.to_string(), kind: ast::ParamKind::Plain, annotation: None, default: None };
            let def = ast::FunctionDef {
                name: key.clone(),
                params: ["object", "default"].iter().take(given.len()).map(param).collect(),
                body: body.into_iter().map(|kind| ast::Stmt { kind, pos: at }).collect(),
                is_async: false,
                decorators: Vec::new(),
            };
            self.asks |= exceptions::any_statement(&def.body, &|stmt| matches!(stmt.kind, ast::StmtKind::Try { .. }));
            let source = Source::new(Box::leak(Box::new(def)), at)?;
            self.functions.insert(key.clone(), source);
        }
        self.call_directly(cx, &key, None, Some(Given::plain(given)), pos)
    }

    // ---- callable and type ----

    /// The answer to a question about a value, in a form from which `calls::known` can tell
    /// which code never runs.
    fn decided(&mut self, cx: &Context, object: Expr, result: bool, pos: Pos) -> Expr {
        let types = if result { object.ty.members() } else { Vec::new() };
        let kind = match object.ty {
            ty if result && ty.can_be_none() => return self.never(cx.instance, vec![object], ExprKind::Bool(true), Type::Bool, pos),
            ty if ty.is_mixed() => ExprKind::IsType { value: Box::new(object), types },
            _ => ExprKind::IsInstance { object: Box::new(object), classes: Vec::new(), otherwise: result },
        };
        Expr { kind, ty: Type::Bool, pos }
    }

    fn is_callable(&mut self, cx: &Context, value: Expr, pos: Pos) -> Result<Expr> {
        let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
        let is_function = |ty: Type| matches!(ty, Type::Function(_));
        let classes: Vec<usize> = self.classes.iter().map(|class| class.info).filter(|class| self.find_method(*class, "__call__").is_some()).map(|class| class.0.id).collect();
        Ok(match value.ty.some() {
            Type::Unknown => Expr { kind: ExprKind::None, ty: Type::Unknown, pos },
            ty if ty.is_mixed() => return self.mixed_is_instance(cx, value, classes, is_function, pos),
            Type::Function(_) => {
                let right = Box::new(Expr { kind: ExprKind::None, ty: Type::None, pos });
                boolean(ExprKind::Is { left: Box::new(value), right, negated: true })
            }
            Type::Class(class) => {
                let family = self.family(class);
                let classes = classes.into_iter().filter(|id| family.iter().any(|class| class.0.id == *id)).collect();
                boolean(ExprKind::IsInstance { object: Box::new(value), classes, otherwise: false })
            }
            _ => self.decided(cx, value, false, pos),
        })
    }

    /// The type of a value that is no object of a class, as a value.
    pub(super) fn builtin_type_of(&mut self, cx: &mut Context, object: Expr, pos: Pos) -> Result<Expr> {
        if object.ty.is_mixed() {
            let split = self.split(cx.instance, vec![object], pos, &|_, _| None, &mut |s, mut values| {
                let mut inner = values.remove(0);
                inner.pos = pos;
                s.class_of_object(cx, inner, pos)
            })?;
            return self.unsplit(cx, split);
        }
        if let Type::Optional(_) = object.ty {
            let (mut kept, mut parts) = self.keep(cx.instance, vec![object], pos);
            let value = parts.remove(0);
            let none = Box::new(Expr { kind: ExprKind::None, ty: Type::None, pos });
            let left = Box::new(mixed::again(&value).expect("kept in a variable"));
            let condition = Box::new(Expr { kind: ExprKind::Is { left, right: none, negated: false }, ty: Type::Bool, pos });
            let then_value = Box::new(self.type_value("NoneType", pos));
            let else_value = Box::new(self.type_value(&value.ty.python_name(), pos));
            let ty = then_value.ty.merge(else_value.ty).expect("functions can be merged");
            for (var, value) in &mut kept {
                let ty = self.variable(cx, *var).ty;
                self.refine(cx, value, ty);
            }
            return Ok(Self::with_operands(kept, Expr { kind: ExprKind::Conditional { condition, then_value, else_value }, ty, pos }));
        }
        let name = match object.ty {
            Type::Function(functions) => {
                let mut kinds: Vec<&str> = functions.0.iter().map(|info| self.kind_of_function(info.id)).collect();
                kinds.sort();
                kinds.dedup();
                match kinds[..] {
                    [kind] => kind.to_string(),
                    _ => return err(pos, "type() cannot tell here whether this is a function or a class"),
                }
            }
            ty => ty.python_name(),
        };
        if !BUILTIN_TYPES.contains(&name.as_str()) && !["NoneType", "function", "method", "builtin_function_or_method", "type"].contains(&name.as_str()) {
            return err(pos, format!("the type of {} can only be used as in type(x).__name__ or isinstance()", object.ty));
        }
        let value = self.type_value(&name, pos);
        let ty = value.ty;
        Ok(self.never(cx.instance, vec![object], value.kind, ty, pos))
    }

    fn type_value(&mut self, name: &str, pos: Pos) -> Expr {
        let id = self.callable(CallableKey::Builtin(name.into()), name, format!("class '{name}'"));
        self.value(id, Vec::new(), pos)
    }

    fn kind_of_function(&self, id: usize) -> &'static str {
        match &self.callables[id].key {
            CallableKey::Class(_) => "type",
            CallableKey::Builtin(name) if BUILTIN_TYPES.contains(&name.as_str()) => "type",
            CallableKey::Bound { .. } if matches!(self.callables[id].object, Type::Class(_)) => "method",
            CallableKey::Builtin(_) | CallableKey::Bound { .. } => "builtin_function_or_method",
            _ => "function",
        }
    }

    /// Whether `type` and the like still have their original meaning.
    fn is_original(&self, cx: &Context, name: &str) -> bool {
        let hidden = cx.scoped(name) != name || self.is_local(cx, name) || self.module_names.contains(name);
        !hidden && !self.functions.contains_key(name) && self.class_named(cx, name).is_none()
    }

    /// The class that an expression names, if that is certain.
    fn named_class(&self, cx: &Context, expr: &ast::Expr) -> Option<Named> {
        if let Some(class) = self.class_ref(cx, expr) {
            return Some(Named::Class(class));
        }
        match &expr.kind {
            ast::ExprKind::Name(name) if name == "object" && self.is_original(cx, name) => Some(Named::Object),
            _ => self.builtin_type(cx, expr).map(|name| Named::Builtin(name.into())),
        }
    }

    /// Types `type(x) is int`, `type(x) == A` and `type(x) in (int, str)`, which tell like
    /// `isinstance` what `x` is. `None` if this is something else.
    pub(super) fn type_test(&mut self, cx: &mut Context, expr: &ast::Expr) -> Result<Option<Expr>> {
        let (left, right, negated) = match &expr.kind {
            ast::ExprKind::Is { left, right, negated } => (&**left, &**right, *negated),
            ast::ExprKind::Compare { first, rest } => match &rest[..] {
                [(ast::CompareOp::Eq, right)] => (&**first, right, false),
                [(ast::CompareOp::Ne, right)] => (&**first, right, true),
                _ => return Ok(None),
            },
            ast::ExprKind::Contains { item, container, negated } => (&**item, &**container, *negated),
            _ => return Ok(None),
        };
        if let ast::ExprKind::Is { .. } = expr.kind {
            if let Some(test) = self.frame_test(cx, left, right, negated, expr.pos)? {
                return Ok(Some(test));
            }
        }
        let object = |expr: &'_ ast::Expr| match &expr.kind {
            ast::ExprKind::Call { function, args, keywords } if function == "type" && keywords.is_empty() => match &args[..] {
                [arg] if !matches!(arg.kind, ast::ExprKind::Starred(_)) => Some(arg.clone()),
                _ => None,
            },
            _ => None,
        };
        let is_in = matches!(expr.kind, ast::ExprKind::Contains { .. });
        let (object, wanted) = match (object(left), object(right)) {
            (Some(_), Some(_)) | (None, None) => return Ok(None),
            (Some(object), None) => (object, right),
            (None, Some(object)) if !is_in => (object, left),
            _ => return Ok(None),
        };
        if !self.is_original(cx, "type") {
            return Ok(None);
        }
        let wanted = match &wanted.kind {
            ast::ExprKind::Tuple(items) | ast::ExprKind::List(items) | ast::ExprKind::Set(items) if is_in => &items[..],
            _ if is_in => return Ok(None),
            _ => std::slice::from_ref(wanted),
        };
        let Some(wanted) = wanted.iter().map(|class| self.named_class(cx, class)).collect::<Option<Vec<Named>>>() else { return Ok(None) };
        let object = self.expr(cx, &object)?;
        let pos = expr.pos;
        let same = |class: Class| wanted.iter().any(|wanted| match wanted {
            Named::Class(wanted) => *wanted == class || copies::are_copies(&wanted.0.name, &class.0.name),
            Named::Object => class.0.name == OBJECT,
            Named::Builtin(_) => false,
        });
        let mut classes: Vec<usize> = self.classes.iter().map(|class| class.info).filter(|class| same(*class)).map(|class| class.0.id).collect();
        let is = |ty: Type| !matches!(ty, Type::Class(_) | Type::Function(_)) && wanted.contains(&Named::Builtin(ty.python_name()));
        let found = match object.ty.some() {
            Type::Unknown => return Ok(Some(Expr { kind: ExprKind::None, ty: Type::Unknown, pos })),
            Type::Function(_) => return Ok(None),
            ty if ty.is_mixed() => self.mixed_is_instance(cx, object, classes, is, pos)?,
            ty => {
                if let Type::Class(class) = ty {
                    let family = self.family(class);
                    classes.retain(|id| family.iter().any(|class| class.0.id == *id));
                }
                Expr { kind: ExprKind::IsInstance { object: Box::new(object), classes, otherwise: is(ty) }, ty: Type::Bool, pos }
            }
        };
        Ok(Some(if negated { Expr { kind: ExprKind::Not(Box::new(found)), ty: Type::Bool, pos } } else { found }))
    }

    // ---- issubclass ----

    /// Types `issubclass(class, wanted)`.
    pub(super) fn is_subclass(&mut self, cx: &mut Context, args: &[ast::Expr], pos: Pos) -> Result<Expr> {
        let [class, wanted] = args else { return err(pos, format!("TypeError: issubclass expected 2 arguments, got {}", args.len())) };
        fn flat<'e>(expr: &'e ast::Expr, out: &mut Vec<&'e ast::Expr>) {
            match &expr.kind {
                ast::ExprKind::Tuple(items) => items.iter().for_each(|item| flat(item, out)),
                _ => out.push(expr),
            }
        }
        let mut parts = Vec::new();
        flat(wanted, &mut parts);
        let mut all = Vec::new();
        for part in parts {
            match self.named_class(cx, part) {
                Some(Named::Class(class)) if self.is_protocol(class) => return err(part.pos, "issubclass() does not support protocols yet"),
                Some(named) => all.push(named),
                // A class that only the running program knows.
                None => return self.is_subclass_value(cx, class, wanted, pos),
            }
        }
        let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
        if let Some(class) = self.named_class(cx, class) {
            return Ok(boolean(ExprKind::Bool(all.iter().any(|wanted| self.derives_from(&class, wanted)))));
        }
        let mut value = self.expr(cx, class)?;
        self.soften(&mut value);
        let functions = match value.ty {
            Type::Function(functions) => functions.0,
            Type::Unknown => return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos }),
            _ => return err(class.pos, "TypeError: issubclass() arg 1 must be a class"),
        };
        let (mut kept, mut parts) = self.keep(cx.instance, vec![value], pos);
        let value = parts.remove(0);
        let mut result = boolean(ExprKind::Bool(false));
        for info in functions {
            let found = match self.callables[info.id].key.clone() {
                CallableKey::Class(name) => Named::Class(self.classes.iter().find(|class| class.lookup == name).expect("the class exists").info),
                CallableKey::Builtin(name) if BUILTIN_TYPES.contains(&name.as_str()) || name == "NoneType" => Named::Builtin(name),
                _ => return err(class.pos, format!("TypeError: issubclass() arg 1 must be a class, but this can be '{}'", info.name)),
            };
            if !all.iter().any(|wanted| self.derives_from(&found, wanted)) {
                continue;
            }
            let same = mixed::again(&value).expect("kept in a variable");
            let other = match &found {
                Named::Class(class) => self.class_value(cx, *class, pos)?,
                Named::Builtin(name) => self.type_value(&name.clone(), pos),
                Named::Object => unreachable!("not a value"),
            };
            let is_it = boolean(ExprKind::Compare { first: Box::new(same), rest: vec![(ast::CompareOp::Eq, other)] });
            result = boolean(ExprKind::Or(Box::new(result), Box::new(is_it)));
        }
        for (var, value) in &mut kept {
            let ty = self.variable(cx, *var).ty;
            self.refine(cx, value, ty);
        }
        Ok(Self::with_operands(kept, result))
    }

    fn derives_from(&self, class: &Named, wanted: &Named) -> bool {
        match (class, wanted) {
            (_, Named::Object) => true,
            (Named::Builtin(a), Named::Builtin(b)) => a == b || (a == "bool" && b == "int"),
            (Named::Class(a), Named::Class(b)) => a.is_a(*b) || a.ancestors().any(|class| copies::are_copies(&class.0.name, &b.0.name)),
            (Named::Class(class), Named::Builtin(name)) => {
                let is_dict = name == "dict" && Type::Class(*class).is_dict_object();
                is_dict || name == "tuple" && class.0.is_named_tuple || self.is_made(*class, name)
            }
            _ => false,
        }
    }

    fn is_protocol(&self, class: Class) -> bool {
        [PROTOCOL, RUNTIME_PROTOCOL].iter().any(|name| self.classes[class.0.id].methods.contains_key(*name))
    }

    // ---- hasattr and getattr ----

    /// Types `hasattr(object, name)`, or with a default `getattr(object, name, default)`.
    fn ask_attribute(&mut self, cx: &mut Context, object: &ast::Expr, name: &str, default: Option<&ast::Expr>, pos: Pos) -> Result<Expr> {
        let boolean = |value| Expr { kind: ExprKind::Bool(value), ty: Type::Bool, pos };
        if let Some(class) = self.class_ref(cx, object) {
            let has = self.class_itself_has(class, name, pos)?;
            return match default {
                None => Ok(boolean(has)),
                Some(_) if has => self.attribute(cx, object, name, pos),
                Some(default) => self.expr(cx, default),
            };
        }
        let mut given = vec![self.expr(cx, object)?];
        if default.is_none() && !self.attribute_unsure(&given[0], name) {
            return self.attribute_exists(cx, given.remove(0), name, pos);
        }
        if let Some(default) = default {
            given.push(self.expr(cx, default)?);
        }
        let has_default = default.is_some();
        let key = format!("{} {name}@{}:{}", if has_default { "getattr" } else { "hasattr" }, pos.line, pos.col);
        self.ask(cx, key, given, pos, |_, pos| {
            let new = |kind| ast::Expr { kind, pos };
            let variable = |name: &str| new(ast::ExprKind::Name(name.into()));
            let stmt = |kind| ast::Stmt { kind, pos };
            let answer = |has: bool| stmt(ast::StmtKind::Return(Some(match (has_default, has) {
                (false, has) => new(ast::ExprKind::Bool(has)),
                (true, true) => new(ast::ExprKind::Attribute { object: Box::new(variable("object")), name: name.into() }),
                (true, false) => variable("default"),
            })));
            let args = vec![variable("object"), new(ast::ExprKind::Str(name.into()))];
            let condition = new(ast::ExprKind::Call { function: format!("{MATCH}exists"), args, keywords: Vec::new() });
            let look = stmt(ast::StmtKind::Expr(new(ast::ExprKind::Attribute { object: Box::new(variable("object")), name: name.into() })));
            let args = vec![variable("object"), new(ast::ExprKind::Str(name.into()))];
            let unsure = new(ast::ExprKind::Call { function: format!("{MATCH}unsure"), args, keywords: Vec::new() });
            let body = if has_default { vec![answer(true)] } else { vec![look, answer(true)] };
            let handler = ast::Handler { classes: Some(vec![variable("AttributeError")]), name: None, body: vec![answer(false)], pos };
            let asked = ast::StmtKind::Try { body, handlers: vec![handler], else_body: Vec::new(), finally_body: Vec::new() };
            let sure = ast::StmtKind::If { condition: unsure, body: vec![stmt(asked)], else_body: vec![answer(true)] };
            Ok(vec![ast::StmtKind::If { condition, body: vec![stmt(sure)], else_body: vec![answer(false)] }])
        })
    }

    /// Whether a class has an attribute itself.
    fn class_itself_has(&self, class: Class, name: &str, pos: Pos) -> Result<bool> {
        let found = self.member_class(class, name).is_some() || self.find_variable(class, name).is_some() || self.find_member(class, name).is_some();
        if found || has_word(names::COMMON, name) || matches!(name, "__name__" | "__qualname__" | "__module__" | "__dict__" | "__mro__" | "__bases__") {
            return Ok(true);
        }
        if (is_dunder(name) && !PROTOCOLS.contains(&name)) || self.is_enum(class) || class.0.is_exception || self.classes[class.0.id].pos.in_library() {
            return err(pos, format!("whether the class '{}' has '{name}' is not known here", class.0.name));
        }
        Ok(false)
    }

    /// Whether an object of exactly this class can have an attribute.
    fn object_has(&self, class: Class, name: &str, pos: Pos) -> Result<bool> {
        let is_data = self.find_member(class, made_classes::ARGUMENTS).is_some();
        if name == "__dataclass_fields__" {
            return Ok(is_data);
        }
        let of_class = has_word(names::OF_OBJECTS, name) && !class.0.is_named_tuple;
        if self.has_own(class, name) || has_word(names::COMMON, name) || of_class {
            return Ok(true);
        }
        // `UserDict` asks for it.
        if name == "__missing__" && pos.in_library() {
            return Ok(false);
        }
        if class.0.is_named_tuple {
            return Ok(builtin_names(Type::tuple(Vec::new())).is_some_and(|names| has_word(names, name)) || matches!(name, "_fields" | "_asdict" | "_replace" | "_make" | "_field_defaults"));
        }
        let of_exceptions = class.0.is_exception && has_word(names::OF_EXCEPTIONS, name);
        let of_builtins = || names::OF_BUILTINS.iter().any(|(_, names)| has_word(names, name));
        let is_known = !is_dunder(name) || PROTOCOLS.contains(&name) || of_builtins();
        if !of_exceptions && (!is_known || self.is_enum(class) || self.classes[class.0.id].pos.in_library()) {
            return err(pos, format!("whether objects of '{}' have '{name}' is not known here", class.0.name));
        }
        Ok(of_exceptions)
    }

    /// Whether an object that can have an attribute may still not have it when the program
    /// runs, so that only reading it tells.
    pub(super) fn attribute_unsure(&self, object: &Expr, name: &str) -> bool {
        object.ty.members().into_iter().any(|ty| {
            let Type::Class(class) = ty.some() else { return self.has_own_attribute(ty.some(), name) };
            self.family(class).into_iter().any(|class| {
                if self.asks_reading(class, name) {
                    return true;
                }
                let found = self.find_variable(class, name).is_some() || self.member_class(class, name).is_some();
                match self.find_member(class, name) {
                    Some((_, member)) => member.kind == Kind::Property,
                    None if found => false,
                    None => match class.field(name) {
                        Some(field) => self.fields[field.id].checked,
                        None => self.find_method(class, "__getattr__").is_some(),
                    },
                }
            })
        })
    }

    /// Types whether a value has an attribute, as far as that depends on its type.
    pub(super) fn attribute_exists(&mut self, cx: &mut Context, object: Expr, name: &str, pos: Pos) -> Result<Expr> {
        let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
        let (mut classes, mut types) = (Vec::new(), Vec::new());
        let members = if object.ty.is_mixed() { object.ty.members() } else { vec![object.ty.some()] };
        for ty in members {
            match ty {
                Type::Unknown => return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos }),
                Type::Class(class) => {
                    let mut family = self.family(class);
                    if family.iter().any(|class| self.classes[class.0.id].created) {
                        family.retain(|class| self.classes[class.0.id].created);
                    }
                    for class in family {
                        if self.object_has(class, name, pos)? {
                            classes.push(class.0.id);
                        } else if !self.strict && self.assigned_attributes.contains(name) {
                            // Code that follows can show that the objects have it.
                            return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
                        }
                    }
                }
                Type::Function(functions) => {
                    let is_function = functions.0.iter().all(|info| self.kind_of_function(info.id) == "function");
                    let has = self.has_own_attribute(ty, name) || matches!(name, "__name__" | "__qualname__" | "__call__");
                    if !has && !is_function && name != "__getitem__" {
                        return err(pos, format!("whether this function or class has '{name}' is not known here"));
                    }
                    let of_functions = names::OF_BUILTINS.iter().find(|(name, _)| *name == "function").expect("it is there").1;
                    if has || has_word(names::COMMON, name) || has_word(of_functions, name) {
                        types.push(ty);
                    }
                }
                Type::Iterator(_) => {
                    // The type does not say whether it is a generator.
                    let of_some = ["__setstate__", "__length_hint__", "__copy__", "__deepcopy__", "from_iterable"];
                    let of_generators = names::OF_BUILTINS.iter().find(|(name, _)| *name == "generator").expect("it is there").1;
                    if matches!(name, "__iter__" | "__next__") || has_word(names::COMMON, name) {
                        types.push(ty);
                    } else if has_word(of_generators, name) || of_some.contains(&name) {
                        return err(pos, format!("whether {ty} has '{name}' is not known here"));
                    }
                }
                ty => {
                    let Some(names) = builtin_names(ty) else { return err(pos, format!("whether {ty} has '{name}' is not known here")) };
                    if has_word(names::COMMON, name) || has_word(names, name) {
                        types.push(ty);
                    }
                }
            }
        }
        if classes.is_empty() && types.is_empty() && !(object.ty.can_be_none() && has_word(names::COMMON, name)) {
            return Ok(self.decided(cx, object, false, pos));
        }
        if object.ty.is_mixed() {
            if object.ty.can_be_none() && has_word(names::COMMON, name) {
                return Ok(self.decided(cx, object, true, pos));
            }
            return self.mixed_is_instance(cx, object, classes, |ty| types.contains(&ty), pos);
        }
        if let Type::Class(class) = object.ty {
            let all = classes.len() == self.family(class).len();
            if all && !object.ty.can_be_none() {
                return Ok(self.decided(cx, object, true, pos));
            }
            // None has what every value has.
            let otherwise = has_word(names::COMMON, name);
            return Ok(boolean(ExprKind::IsInstance { object: Box::new(object), classes, otherwise }));
        }
        if let Type::Optional(_) = object.ty {
            return Ok(boolean(ExprKind::IsInstance { object: Box::new(object), classes, otherwise: !types.is_empty() }));
        }
        Ok(self.decided(cx, object, !types.is_empty(), pos))
    }

    /// Types the attribute of a value whose name only the running program knows, for
    /// formats.
    fn any_attribute(&mut self, cx: &mut Context, mut given: Vec<Expr>, pos: Pos) -> Result<Expr> {
        let object = &given[0];
        if object.ty == Type::Unknown {
            return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
        }
        if object.ty.is_mixed() {
            let split = self.split(cx.instance, given, pos, &|_, _| None, &mut |s, values| s.any_attribute(cx, values, pos))?;
            return self.unsplit(cx, split);
        }
        let mut cases: Vec<(Option<String>, Vec<String>, Vec<String>)> = Vec::new();
        match object.ty {
            Type::Class(_) => {
                for class in self.by_class(object, "format", pos)? {
                    let (names, others) = self.readable_attributes(class);
                    cases.push((Some(self.classes[class.0.id].lookup.clone()), names, others));
                }
                if given[0].ty.can_be_none() && !self.is_certain(cx, &given[0]) {
                    let nothing = Expr { kind: ExprKind::None, ty: Type::None, pos };
                    let object = std::mem::replace(&mut given[0], nothing);
                    given[0] = self.not_none(cx, object, "__dict__");
                }
            }
            ty => {
                let names = match ty.some() {
                    Type::Int | Type::Big | Type::Bool => "real imag numerator denominator",
                    Type::Float | Type::Complex => "real imag",
                    Type::Function(_) => "__name__",
                    _ => "",
                };
                let others = builtin_names(ty).unwrap_or("").split_whitespace().chain(names::COMMON.split_whitespace());
                let names: Vec<String> = if matches!(ty, Type::None | Type::Optional(_)) { Vec::new() } else { names.split_whitespace().map(String::from).collect() };
                cases.push((None, names.clone(), others.map(String::from).filter(|name| !names.contains(name)).collect()));
            }
        }
        let form: Vec<String> = cases.iter().map(|(class, names, _)| format!("{class:?}:{names:?}")).collect();
        let key = format!("attribute {} {}@{}:{}", given[0].ty, form.join(";"), pos.line, pos.col);
        self.ask(cx, key, given, pos, |_, pos| {
            let new = New { pos };
            let stmt = |kind| ast::Stmt { kind, pos };
            let text = |text: String| new.expr(ast::ExprKind::Str(text));
            let raise = |class: &str, message| {
                let call = ast::ExprKind::Call { function: class.into(), args: vec![message], keywords: Vec::new() };
                ast::StmtKind::Raise { value: Some(new.expr(call)), cause: None }
            };
            let call = |function: &str, arg| new.expr(ast::ExprKind::Call { function: function.into(), args: vec![arg], keywords: Vec::new() });
            let mut body = Vec::new();
            for (class, names, others) in cases {
                let mut steps = Vec::new();
                for name in names {
                    let value = new.expr(ast::ExprKind::Attribute { object: Box::new(new.name("object")), name: name.clone() });
                    let rest = vec![(ast::CompareOp::Eq, text(name))];
                    let condition = new.expr(ast::ExprKind::Compare { first: Box::new(new.name("default")), rest });
                    steps.push(ast::StmtKind::If { condition, body: vec![stmt(ast::StmtKind::Return(Some(value)))], else_body: Vec::new() });
                }
                let others = Box::new(new.expr(ast::ExprKind::List(others.into_iter().map(text).collect())));
                let condition = new.expr(ast::ExprKind::Contains { item: Box::new(new.name("default")), container: others, negated: false });
                let message = text("this attribute in a format needs a format that is a constant".into());
                steps.push(ast::StmtKind::If { condition, body: vec![stmt(raise("NotImplementedError", message))], else_body: Vec::new() });
                let kind = new.expr(ast::ExprKind::Attribute { object: Box::new(call("type", new.name("object"))), name: "__name__".into() });
                let parts = vec![
                    ast::FStringPart::Text("'".into()),
                    ast::FStringPart::Value { value: kind, conversion: None, spec: Vec::new() },
                    ast::FStringPart::Text("' object has no attribute '".into()),
                    ast::FStringPart::Value { value: new.name("default"), conversion: None, spec: Vec::new() },
                    ast::FStringPart::Text("'".into()),
                ];
                steps.push(raise("AttributeError", new.expr(ast::ExprKind::FString(parts))));
                let Some(class) = class else {
                    body.extend(steps);
                    continue;
                };
                let condition = new.expr(ast::ExprKind::Is { left: Box::new(call("type", new.name("object"))), right: Box::new(new.name(&class)), negated: false });
                body.push(ast::StmtKind::If { condition, body: steps.into_iter().map(stmt).collect(), else_body: Vec::new() });
            }
            Ok(body)
        })
    }

    /// The attributes of objects of a class that can be read here, and others that they
    /// have, such as methods.
    fn readable_attributes(&self, class: Class) -> (Vec<String>, Vec<String>) {
        let is_name = |name: &String| !name.is_empty() && name.chars().all(|c| c == '_' || c.is_alphanumeric());
        let mut names = vec!["__class__".to_string()];
        let mut others: Vec<String> = names::COMMON.split_whitespace().chain(names::OF_OBJECTS.split_whitespace()).map(String::from).collect();
        for (name, id) in class.0.fields.iter().filter(|(name, _)| is_name(name)) {
            if self.fields[*id].ty != Type::Unknown {
                names.push(name.clone());
            }
        }
        for class in class.ancestors() {
            let data = &self.classes[class.0.id];
            for (name, member) in &data.methods {
                if member.kind == Kind::Property { names.push(name.clone()) } else { others.push(name.clone()) }
            }
            names.extend(data.variables.iter().filter(|name| !is_dunder(name)).cloned());
        }
        names.retain(is_name);
        names.sort();
        names.dedup();
        others.retain(|name| is_name(name) && !names.contains(name));
        others.sort();
        others.dedup();
        (names, others)
    }

    // ---- Attributes of numbers and generators ----

    pub(super) fn number_attribute(&mut self, cx: &Context, object: Expr, name: &str, pos: Pos) -> Result<Expr> {
        let is_float = object.ty == Type::Float;
        match name {
            "real" | "numerator" if object.ty == Type::Bool => {
                Ok(Expr { kind: ExprKind::Builtin { builtin: Builtin::Int, arg: Box::new(object) }, ty: Type::Int, pos })
            }
            "real" => Ok(object),
            "imag" if is_float => Ok(self.never(cx.instance, vec![object], ExprKind::Float(0.0), Type::Float, pos)),
            _ if is_float => err(pos, format!("float has no attribute '{name}'")),
            "numerator" => Ok(object),
            _ => {
                let value = ExprKind::Int((name == "denominator") as i64);
                Ok(self.never(cx.instance, vec![object], value, Type::Int, pos))
            }
        }
    }

    pub(super) fn generator_attribute(&mut self, object: Expr, name: &str, pos: Pos) -> Result<Expr> {
        let state = |object| Expr { kind: ExprKind::Builtin { builtin: Builtin::GeneratorState, arg: Box::new(object) }, ty: Type::Int, pos };
        let is = |object, wanted| {
            let wanted = Expr { kind: ExprKind::Int(wanted), ty: Type::Int, pos };
            Expr { kind: ExprKind::Compare { first: Box::new(state(object)), rest: vec![(ast::CompareOp::Eq, wanted)] }, ty: Type::Bool, pos }
        };
        match name {
            "gi_running" => Ok(is(object, 1)),
            "gi_suspended" => Ok(is(object, 3)),
            "__name__" | "__qualname__" => {
                let builtin = if name == "__name__" { Builtin::GeneratorName } else { Builtin::GeneratorQualname };
                Ok(Expr { kind: ExprKind::Builtin { builtin, arg: Box::new(object) }, ty: Type::Str, pos })
            }
            "gi_frame" => err(pos, "gi_frame is only supported as in 'generator.gi_frame is None'"),
            _ => err(pos, format!("the attribute '{name}' of generators is not supported")),
        }
    }

    /// Types `generator.gi_frame is None`, which tells whether it has ended. `None` if
    /// this is something else.
    fn frame_test(&mut self, cx: &mut Context, left: &ast::Expr, right: &ast::Expr, negated: bool, pos: Pos) -> Result<Option<Expr>> {
        let (ast::ExprKind::Attribute { object, name }, ast::ExprKind::None) = (&left.kind, &right.kind) else { return Ok(None) };
        if name != "gi_frame" {
            return Ok(None);
        }
        let object = self.expr(cx, object)?;
        if !matches!(object.ty, Type::Iterator(_)) {
            return Ok(None);
        }
        let state = Box::new(Expr { kind: ExprKind::Builtin { builtin: Builtin::GeneratorState, arg: Box::new(object) }, ty: Type::Int, pos });
        let ended = Expr { kind: ExprKind::Int(2), ty: Type::Int, pos };
        let op = if negated { ast::CompareOp::Ne } else { ast::CompareOp::Eq };
        Ok(Some(Expr { kind: ExprKind::Compare { first: state, rest: vec![(op, ended)] }, ty: Type::Bool, pos }))
    }

    // ---- vars and dir ----

    /// The attributes of objects of exactly this class in the order in which they get
    /// them, with whether an object may not have one. Also tells whether that is the order
    /// in every object.
    fn own_attributes(&self, class: Class, what: &str, pos: Pos) -> Result<(Vec<(String, bool)>, bool)> {
        let title = plain(&class.0.name);
        let is_made = class.0.is_named_tuple || self.is_enum(class) || class.0.is_exception || self.classes[class.0.id].pos.in_library();
        let has_slots = class.ancestors().any(|class| {
            let data = &self.classes[class.0.id];
            data.variables.contains("__slots__") || data.pos.in_library() && !data.def.body.is_empty()
        });
        if is_made || has_slots {
            return err(pos, format!("{what}() does not support objects of '{title}'"));
        }
        let fields: Vec<(String, bool)> = class.0.fields.iter()
            .filter(|(name, _)| !name.is_empty() && name.chars().all(|c| c == '_' || c.is_alphanumeric()))
            .map(|(name, id)| (name.clone(), self.fields[*id].checked))
            .collect();
        if what == "dir" || fields.len() < 2 {
            return Ok((fields, true));
        }
        let mut order = Order { analyzer: self, class, names: Vec::new(), certain: true, depth: 0, escapes: false, visited: Vec::new() };
        if let Some((owner, member)) = self.find_member(class, "__init__") {
            order.method(owner, &member.key);
        }
        let Order { names, mut certain, escapes, visited, .. } = order;
        let later: Vec<&(String, bool)> = fields.iter().filter(|(name, _)| !names.contains(name)).collect();
        // Others can add attributes before `__init__` has ended if it passes the object on,
        // and an attribute that was deleted comes last if it is assigned again.
        let others = self.functions.iter().filter(|(_, source)| !source.pos.in_library());
        let (followed, others): (Vec<_>, Vec<_>) = others.partition(|(key, _)| visited.contains(key));
        let assigned = |name: &str| others.iter().any(|(_, source)| assignments(&source.def.body, name) > 0);
        let deleted = |name: &str| others.iter().any(|(_, source)| deletes(&source.def.body, name)) || deletes(&self.module.body, name);
        certain &= !fields.iter().any(|(name, _)| {
            escapes && assigned(name)
                || followed.iter().any(|(_, source)| deletes(&source.def.body, name))
                || deleted(name) && (assigned(name) || assignments(&self.module.body, name) > 0)
        });
        if !certain || later.len() > 1 {
            return Ok((fields, false));
        }
        let mut found: Vec<(String, bool)> = names.iter().filter_map(|name| fields.iter().find(|(field, _)| field == name).cloned()).collect();
        found.extend(later.into_iter().cloned());
        Ok((found, true))
    }

    /// The classes that an object can have, with the value for each of them.
    fn by_class(&self, object: &Expr, what: &str, pos: Pos) -> Result<Vec<Class>> {
        let Type::Class(class) = object.ty.some() else {
            return err(pos, format!("TypeError: {what}() argument must have __dict__ attribute, which {} has not", object.ty));
        };
        let mut family = self.family(class);
        if family.iter().any(|class| self.classes[class.0.id].created) {
            family.retain(|class| self.classes[class.0.id].created);
        }
        Ok(family)
    }

    /// Types `vars(object)` where nothing keeps the dict, which is a new one.
    fn attributes_of(&mut self, cx: &mut Context, object: &ast::Expr, pos: Pos) -> Result<Expr> {
        if self.class_ref(cx, object).is_some() {
            return err(pos, "vars() of a class is not supported");
        }
        let object = self.expr(cx, object)?;
        if object.ty == Type::Unknown {
            return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
        }
        let mut cases = Vec::new();
        let mut marks: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for class in self.by_class(&object, "vars", pos)? {
            let (fields, is_certain) = self.own_attributes(class, "vars", pos)?;
            if !is_certain {
                if class.field(ORDER).is_none() {
                    // Its objects have to remember the order. The analysis starts again.
                    self.remember_order(&[class]);
                }
                let mark = |(name, id): &(String, usize)| fields.iter().any(|(field, _)| field == name).then(|| (order_mark(*id).to_string(), name.clone()));
                marks.insert(self.classes[class.0.id].lookup.clone(), class.0.fields.iter().filter_map(mark).collect());
            }
            if let Some((name, _)) = fields.iter().find(|(name, checked)| *checked && self.find_variable(class, name).is_some()) {
                return err(pos, format!("vars() does not support '{name}', which can be a variable of the class or of the object"));
            }
            cases.push((self.classes[class.0.id].lookup.clone(), fields));
        }
        self.each_class(cx, "vars", object, cases, pos, |new, name, checked| {
            let stmt = |kind| ast::Stmt { kind, pos: new.pos };
            let value = new.expr(ast::ExprKind::Attribute { object: Box::new(new.name("object")), name: name.into() });
            let assign = ast::StmtKind::AssignIndex { base: new.name("found"), index: new.expr(ast::ExprKind::Str(name.into())), value };
            if !checked {
                return assign;
            }
            let handler = ast::Handler { classes: Some(vec![new.name("AttributeError")]), name: None, body: vec![stmt(ast::StmtKind::Pass)], pos: new.pos };
            ast::StmtKind::Try { body: vec![stmt(assign)], handlers: vec![handler], else_body: Vec::new(), finally_body: Vec::new() }
        }, |new, class| {
            let empty = new.expr(ast::ExprKind::Dict(Vec::new()));
            let Some(marks) = marks.get(class) else { return (empty, new.name("found")) };
            let text = |text: &String| new.expr(ast::ExprKind::Str(text.clone()));
            let names = new.expr(ast::ExprKind::Dict(marks.iter().map(|(mark, name)| (text(mark), text(name))).collect()));
            let order = new.expr(ast::ExprKind::Attribute { object: Box::new(new.name("object")), name: ORDER.into() });
            (empty, special::call(&format!("_arranged{MODULE_MARK}_builtins"), vec![new.name("found"), order, names], new.pos))
        })
    }

    /// Types `dir(object)`.
    fn dir_names(&mut self, cx: &mut Context, object: &ast::Expr, pos: Pos) -> Result<Expr> {
        let list = |mut names: Vec<String>| {
            names.sort();
            names.dedup();
            let text = |name| Expr { kind: ExprKind::Str(name), ty: Type::Str, pos };
            ExprKind::List(names.into_iter().map(text).collect())
        };
        if let Some(class) = self.class_ref(cx, object) {
            return Ok(Expr { kind: list(self.names_of_class(class, pos)?), ty: Type::Str.list(), pos });
        }
        let object = self.expr(cx, object)?;
        if object.ty == Type::Unknown {
            return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
        }
        if let (Some(names), false) = (builtin_names(object.ty), matches!(object.ty, Type::Optional(_) | Type::Class(_))) {
            let names = names::COMMON.split_whitespace().chain(names.split_whitespace()).map(String::from).collect();
            return Ok(self.never(cx.instance, vec![object], list(names), Type::Str.list(), pos));
        }
        let mut cases = Vec::new();
        let mut always = HashMap::new();
        for class in self.by_class(&object, "dir", pos)? {
            let (mut names, mut fields) = (self.names_of_class(class, pos)?, self.own_attributes(class, "dir", pos)?.0);
            names.extend(fields.iter().filter(|(_, checked)| !checked).map(|(name, _)| name.clone()));
            fields.retain(|(name, checked)| *checked && !names.contains(name));
            let lookup = self.classes[class.0.id].lookup.clone();
            always.insert(lookup.clone(), names);
            cases.push((lookup, fields));
        }
        self.each_class(cx, "dir", object, cases, pos, |new, name, _| {
            let stmt = |kind| ast::Stmt { kind, pos: new.pos };
            let look = ast::StmtKind::Expr(new.expr(ast::ExprKind::Attribute { object: Box::new(new.name("object")), name: name.into() }));
            let args = vec![new.expr(ast::ExprKind::Str(name.into()))];
            let add = ast::StmtKind::Expr(new.expr(ast::ExprKind::MethodCall { object: Box::new(new.name("found")), method: "append".into(), args, keywords: Vec::new() }));
            let handler = ast::Handler { classes: Some(vec![new.name("AttributeError")]), name: None, body: vec![stmt(ast::StmtKind::Pass)], pos: new.pos };
            ast::StmtKind::Try { body: vec![stmt(look)], handlers: vec![handler], else_body: vec![stmt(add)], finally_body: Vec::new() }
        }, |new, class| {
            let names = always[class].iter().map(|name| new.expr(ast::ExprKind::Str(name.clone()))).collect();
            let sorted = ast::ExprKind::Call { function: "sorted".into(), args: vec![new.name("found")], keywords: Vec::new() };
            (new.expr(ast::ExprKind::List(names)), new.expr(sorted))
        })
    }

    /// Makes a function that finds the class of its object, and then does one step for
    /// each attribute. `ends` gives the first value of `found`, and the result.
    fn each_class(
        &mut self,
        cx: &Context,
        what: &str,
        object: Expr,
        cases: Vec<(String, Vec<(String, bool)>)>,
        pos: Pos,
        step: impl Fn(&New, &str, bool) -> ast::StmtKind,
        ends: impl Fn(&New, &str) -> (ast::Expr, ast::Expr),
    ) -> Result<Expr> {
        // The attributes and classes can still become more.
        let form: Vec<String> = cases.iter().map(|(class, fields)| format!("{class}:{fields:?}")).collect();
        let key = format!("{what} {}@{}:{}", form.join(";"), pos.line, pos.col);
        let object = self.not_none(cx, object, "__dict__");
        self.ask(cx, key, vec![object], pos, |_, pos| {
            let new = New { pos };
            let stmt = |kind| ast::Stmt { kind, pos };
            let mut body = Vec::new();
            let count = cases.len();
            for (i, (class, fields)) in cases.iter().enumerate() {
                let (first, last) = ends(&new, class);
                let mut steps = vec![ast::StmtKind::Assign { name: "found".into(), annotation: None, value: first }];
                steps.extend(fields.iter().map(|(name, checked)| step(&new, name, *checked)));
                steps.push(ast::StmtKind::Return(Some(last)));
                if i + 1 == count {
                    body.extend(steps);
                    break;
                }
                let kind = new.expr(ast::ExprKind::Call { function: "type".into(), args: vec![new.name("object")], keywords: Vec::new() });
                let condition = new.expr(ast::ExprKind::Is { left: Box::new(kind), right: Box::new(new.name(class)), negated: false });
                body.push(ast::StmtKind::If { condition, body: steps.into_iter().map(stmt).collect(), else_body: Vec::new() });
            }
            Ok(body)
        })
    }

    /// What `dir` gives for a class written in Python.
    fn names_of_class(&self, class: Class, pos: Pos) -> Result<Vec<String>> {
        let mut names: Vec<String> = names::COMMON.split_whitespace().chain(names::OF_OBJECTS.split_whitespace()).map(String::from).collect();
        for class in class.ancestors() {
            let data = &self.classes[class.0.id];
            let is_made = class.0.is_named_tuple || self.is_enum(class) || class.0.is_exception || data.pos.in_library()
                || data.methods.contains_key(made_classes::ARGUMENTS) || data.methods.contains_key(made_classes::ABSTRACT) || self.is_protocol(class);
            let is_annotated = data.def.body.iter().any(|stmt| matches!(&stmt.kind, ast::StmtKind::Assign { annotation: Some(_), .. } | ast::StmtKind::Declare { .. }));
            if is_made || is_annotated || data.def.has_more || data.variables.contains("__slots__") {
                return err(pos, format!("dir() does not support '{}'", plain(&class.0.name)));
            }
            let inner = data.def.body.iter().filter_map(|stmt| match &stmt.kind {
                ast::StmtKind::ClassDef(inner) => Some(classes::last_part(&inner.name).to_string()),
                _ => None,
            });
            names.extend(data.variables.iter().cloned().chain(data.methods.keys().cloned()).chain(inner));
        }
        names.retain(|name| name.chars().all(|c| c == '_' || c.is_alphanumeric()));
        names.sort();
        names.dedup();
        Ok(names)
    }
}

/// Makes expressions of a function that is made here.
struct New {
    pos: Pos,
}

impl New {
    fn expr(&self, kind: ast::ExprKind) -> ast::Expr {
        ast::Expr { kind, pos: self.pos }
    }

    fn name(&self, name: &str) -> ast::Expr {
        self.expr(ast::ExprKind::Name(name.into()))
    }
}

/// Finds the order in which `__init__` gives an object its attributes.
struct Order<'s, 'a> {
    analyzer: &'s Analyzer<'a>,
    class: Class,
    names: Vec<String>,
    /// Whether the order is the same whatever happens when the program runs.
    certain: bool,
    depth: usize,
    /// Whether the object is passed to other code.
    escapes: bool,
    /// The methods that were followed.
    visited: Vec<String>,
}

impl Order<'_, '_> {
    fn method(&mut self, owner: Class, key: &str) {
        let def = self.analyzer.functions[key].def;
        let Some(receiver) = def.params.first() else { return };
        self.visited.push(key.into());
        self.depth += 1;
        if self.depth > 20 {
            self.certain = false;
            return;
        }
        self.block(&def.body, &receiver.name, owner);
        self.depth -= 1;
    }

    fn add(&mut self, name: &str) {
        if !self.names.iter().any(|known| known == name) {
            self.names.push(name.into());
        }
    }

    fn target(&mut self, target: &ast::Expr, receiver: &str) {
        match &target.kind {
            ast::ExprKind::Attribute { object, name } if matches!(&object.kind, ast::ExprKind::Name(object) if object == receiver) => self.add(name),
            ast::ExprKind::Tuple(all) | ast::ExprKind::Chain(all) => all.iter().for_each(|target| self.target(target, receiver)),
            ast::ExprKind::Starred(target) => self.target(target, receiver),
            _ => {}
        }
    }

    /// Follows calls of other methods of the object.
    fn calls(&mut self, expr: &ast::Expr, receiver: &str, owner: Class) {
        expr.children().into_iter().for_each(|child| self.calls(child, receiver, owner));
        // Other than in `self.name`, `self.method()` and `Base.method(self)`.
        let is_receiver = |expr: &ast::Expr| matches!(&expr.kind, ast::ExprKind::Name(name) if name == receiver);
        let is_base = matches!(&expr.kind, ast::ExprKind::MethodCall { object, .. }
            if matches!(&object.kind, ast::ExprKind::Name(name) if self.class.ancestors().any(|class| class.0.name == *name)));
        let asks = matches!(&expr.kind, ast::ExprKind::Attribute { .. })
            || matches!(&expr.kind, ast::ExprKind::Call { function, .. } if ["type", "id", "isinstance", "super"].contains(&function.as_str()));
        // Lists and the like do nothing with the object.
        let is_own = |name: &String| self.analyzer.classes.iter().any(|class| !class.pos.in_library() && class.methods.contains_key(name));
        let passed = match &expr.kind {
            ast::ExprKind::MethodCall { method, args, keywords, .. } if !is_base && is_own(method) => args.iter().chain(keywords.iter().map(|(_, value)| value)).any(is_receiver),
            ast::ExprKind::MethodCall { .. } => false,
            _ => !asks && expr.children().into_iter().any(is_receiver),
        };
        self.escapes |= passed;
        let ast::ExprKind::MethodCall { object, method, .. } = &expr.kind else { return };
        let found = match &object.kind {
            ast::ExprKind::Name(name) if name == receiver => self.analyzer.find_member(self.class, method),
            ast::ExprKind::Name(name) => {
                let class = self.class.ancestors().find(|class| class.0.name == *name);
                class.and_then(|class| self.analyzer.find_member(class, method))
            }
            ast::ExprKind::Call { function, .. } if function == "super" => {
                let next = self.class.ancestors().skip_while(|class| *class != owner).nth(1);
                // The next class in the order of the search, which need not be a base.
                next.and_then(|next| {
                    let order: Vec<Class> = self.class.ancestors().skip_while(|class| *class != next).collect();
                    order.into_iter().find_map(|class| self.analyzer.classes[class.0.id].methods.get(method).map(|member| (class, member.clone())))
                })
            }
            _ => None,
        };
        if let Some((owner, member)) = found {
            self.method(owner, &member.key);
        }
    }

    fn block(&mut self, body: &[ast::Stmt], receiver: &str, owner: Class) {
        for stmt in body {
            let (exprs, blocks) = stmt.parts();
            let is_target = matches!(stmt.kind, ast::StmtKind::AssignAttribute { .. } | ast::StmtKind::AugAssignAttribute { .. });
            for (i, expr) in exprs.into_iter().enumerate() {
                // `self.other = self` or `x = self` gives it away as well.
                self.escapes |= !(is_target && i == 0) && matches!(&expr.kind, ast::ExprKind::Name(name) if name == receiver);
                self.calls(expr, receiver, owner);
            }
            match &stmt.kind {
                ast::StmtKind::AssignAttribute { object, name, .. } if matches!(&object.kind, ast::ExprKind::Name(object) if object == receiver) => self.add(name),
                ast::StmtKind::Unpack { target, .. } | ast::StmtKind::For { target, .. } => self.target(target, receiver),
                ast::StmtKind::With { target: Some(target), .. } => self.target(target, receiver),
                ast::StmtKind::FunctionDef(_) | ast::StmtKind::ClassDef(_) => continue,
                _ => {}
            }
            // Any one of the blocks may run. That only matters if one of them adds more
            // than others, and something follows.
            let before = self.names.clone();
            let mut ways = Vec::new();
            for block in blocks {
                self.names.clone_from(&before);
                self.block(block, receiver, owner);
                ways.push(std::mem::replace(&mut self.names, before.clone()));
            }
            let longest = ways.iter().max_by_key(|way| way.len()).cloned().unwrap_or_else(|| before.clone());
            if ways.iter().any(|way| !longest.starts_with(way)) {
                self.certain = false;
            }
            self.names = longest;
            // What one way leaves out could come later than what follows.
            let missing = ways.iter().any(|way| way.len() < self.names.len()) || ways.len() == 1 && self.names.len() > before.len();
            if missing {
                self.late(before.len());
            }
        }
    }

    /// Notes that an object may not have the attributes from this place on yet. They must
    /// not be assigned anywhere else.
    fn late(&mut self, from: usize) {
        for name in self.names[from..].to_vec() {
            let members = self.class.ancestors().flat_map(|class| self.analyzer.classes[class.0.id].methods.values().map(|member| member.key.clone()).collect::<Vec<_>>());
            let count: usize = members.map(|key| assignments(&self.analyzer.functions[&key].def.body, &name)).sum();
            if count > 1 {
                self.certain = false;
            }
        }
    }
}

/// Whether a statement deletes an attribute with this name.
fn deletes(body: &[ast::Stmt], wanted: &str) -> bool {
    body.iter().any(|stmt| {
        let own = matches!(&stmt.kind, ast::StmtKind::Delete(targets)
            if targets.iter().any(|target| matches!(&target.kind, ast::ExprKind::Attribute { name, .. } if name == wanted)));
        own || stmt.parts().1.into_iter().any(|block| deletes(block, wanted))
    })
}

/// How many statements assign an attribute with this name.
fn assignments(body: &[ast::Stmt], wanted: &str) -> usize {
    fn in_target(target: &ast::Expr, wanted: &str) -> usize {
        match &target.kind {
            ast::ExprKind::Attribute { name, .. } => (name == wanted) as usize,
            ast::ExprKind::Tuple(all) | ast::ExprKind::Chain(all) => all.iter().map(|target| in_target(target, wanted)).sum(),
            ast::ExprKind::Starred(target) => in_target(target, wanted),
            _ => 0,
        }
    }
    body.iter().map(|stmt| {
        let own = match &stmt.kind {
            ast::StmtKind::AssignAttribute { name, .. } => (name == wanted) as usize,
            ast::StmtKind::Unpack { target, .. } | ast::StmtKind::For { target, .. } => in_target(target, wanted),
            _ => 0,
        };
        own + stmt.parts().1.into_iter().map(|block| assignments(block, wanted)).sum::<usize>()
    }).sum()
}
