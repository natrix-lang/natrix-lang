//! `@dataclass`

use super::*;

/// How a field gets its value if the call that creates the object has none.
#[derive(Clone)]
pub enum Default {
    /// A number, a text and so on.
    Constant(Expr),
    /// An expression without names of the module, for `list`, `dict` and `set`.
    Fresh(&'static str),
    /// A class variable with the value.
    Variable(String),
    /// A method that makes the value.
    Method(String),
}

#[derive(Clone)]
pub struct Field {
    name: String,
    annotation: Annotation,
    default: Option<Default>,
    init: bool,
    repr: bool,
    /// Whether it counts for the hash; `None` if that is up to `compare`.
    hash: Option<bool>,
    compare: bool,
    keyword_only: bool,
    /// `InitVar`: only an argument.
    is_argument: bool,
}

fn is_constant(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Integer(_) | ExprKind::BigInteger(_) | ExprKind::Float(_) | ExprKind::Str(_) | ExprKind::Bytes(_) | ExprKind::Bool(_) | ExprKind::None => true,
        ExprKind::Unary { op: UnaryOp::Neg, operand } => matches!(operand.kind, ExprKind::Integer(_) | ExprKind::Float(_)),
        _ => false,
    }
}

/// The value of an option, which must be written out.
fn option(keywords: &[(String, Expr)], name: &str, default: bool) -> Result<bool> {
    match keywords.iter().find(|(known, _)| known == name) {
        None => Ok(default),
        Some((_, Expr { kind: ExprKind::Bool(value), .. })) => Ok(*value),
        Some((_, value)) => err(value.pos, format!("'{name}' must be True or False here")),
    }
}

impl Walker<'_> {
    pub(super) fn dataclass(&mut self, def: &mut ClassDef, info: &mut Info, place: &Place, options: &[(String, Expr)]) -> Result<()> {
        const KNOWN: &[&str] = &["init", "repr", "eq", "order", "unsafe_hash", "frozen", "match_args", "kw_only", "slots"];
        if let Some((name, value)) = options.iter().find(|(name, _)| !KNOWN.contains(&name.as_str())) {
            return err(value.pos, format!("dataclass() has no option '{name}', or it is not supported yet"));
        }
        let (frozen, eq, order) = (option(options, "frozen", false)?, option(options, "eq", true)?, option(options, "order", false)?);
        if order && !eq {
            return err(place.pos, "ValueError: eq must be true if order is true");
        }

        let mut fields: Vec<Field> = Vec::new();
        for base in info.bases.iter().rev().filter_map(|base| self.info(base)) {
            let Some(inherited) = &base.fields else { continue };
            if base.is_frozen != frozen {
                let (own, other) = if frozen { ("frozen", "a non-frozen") } else { ("non-frozen", "a frozen") };
                return err(place.pos, format!("TypeError: cannot inherit {own} dataclass from {other} one"));
            }
            for field in inherited {
                match fields.iter_mut().find(|known| known.name == field.name) {
                    Some(known) => *known = field.clone(),
                    None => fields.push(field.clone()),
                }
            }
        }
        for field in self.own_fields(def, place, option(options, "kw_only", false)?)? {
            match fields.iter_mut().find(|known| known.name == field.name) {
                Some(known) => *known = field,
                None => fields.push(field),
            }
        }

        if frozen {
            thaw(def, place);
        }
        info.is_frozen = frozen;
        let post = self.has_method(info, "__post_init__");
        if option(options, "init", true)? && !info.methods.contains("__init__") {
            info.methods.insert("__init__".into());
            def.body.push(self.initializer(&fields, post, place)?);
        }
        let stored: Vec<&Field> = fields.iter().filter(|field| !field.is_argument).collect();
        let tuple = |object: &str, wanted: &dyn Fn(&Field) -> bool| {
            let items: Vec<String> = stored.iter().filter(|field| wanted(field)).map(|field| format!("{object}.{}, ", field.name)).collect();
            format!("({})", items.concat())
        };
        let mut text = String::new();
        if option(options, "repr", true)? {
            let shown: Vec<String> = stored.iter().filter(|field| field.repr).map(|field| format!("{0}={{self.{0}!r}}", field.name)).collect();
            text += &format!("    def __repr__(self):\n        return f\"{{type(self).__qualname__}}({})\"\n", shown.join(", "));
            // For `pprint`.
            text += "    def _dataclass_pretty(self, printer, indent, allowance, level):\n";
            let last = shown.len();
            for (i, field) in stored.iter().filter(|field| field.repr).enumerate() {
                let is_last = if i + 1 == last { "True" } else { "False" };
                text += &format!("        printer._show_field('{0}', self.{0}, indent, allowance, level, {is_last})\n", field.name);
            }
            text += "        return None\n";
        }
        let path = &place.path;
        let same = format!("isinstance(other, {path}) and type(other) is type(self)");
        if eq {
            let equal: Vec<String> = stored.iter().filter(|field| field.compare).map(|field| format!("self.{0} == other.{0}", field.name)).collect();
            let equal = if equal.is_empty() { "True".into() } else { equal.join(" and ") };
            text += &format!("    def __eq__(self, other):\n        if {same}:\n            return self is other or {equal}\n        return NotImplemented\n");
        }
        if order {
            for (name, symbol) in [("__lt__", "<"), ("__le__", "<="), ("__gt__", ">"), ("__ge__", ">=")] {
                if info.methods.contains(name) {
                    return err(place.pos, format!("TypeError: Cannot overwrite attribute {name} in class {}. Consider using functools.total_ordering", def.name));
                }
                let (left, right) = (tuple("self", &|field| field.compare), tuple("other", &|field| field.compare));
                text += &format!("    def {name}(self, other):\n        if {same}:\n            return {left} {symbol} {right}\n        return NotImplemented\n");
            }
        }
        if option(options, "unsafe_hash", false)? || eq && frozen {
            // For fields with lists, for example.
            text += "    def unhashable_(self):\n";
            for field in stored.iter().filter(|field| field.hash.unwrap_or(field.compare)) {
                text += &format!("        LIB__check_hash_IN_dataclasses(self.{})\n", field.name);
            }
            text += "        raise TypeError('unhashable type in a dataclass')\n";
            text += &format!("    def __hash__(self):\n        return hash({})\n", tuple("self", &|field| field.hash.unwrap_or(field.compare)));
        }
        let each = |form: &dyn Fn(&str) -> String| stored.iter().map(|field| form(&field.name)).collect::<Vec<_>>().concat();
        text += &format!("    def {AS_DICT}(self):\n        return {{{}}}\n", each(&|name| format!("'{name}': LIB__dict_of_IN_dataclasses(self.{name}), ")));
        text += &format!("    def _dataclass_astuple(self):\n        return ({})\n", each(&|name| format!("LIB__tuple_of_IN_dataclasses(self.{name}), ")));
        text += &format!("    @staticmethod\n    def _dataclass_fields():\n        return ({})\n", each(&|name| format!("LIB_Field_IN_dataclasses('{name}'), ")));
        let given: Vec<&Field> = fields.iter().filter(|field| field.init).collect();
        let names: Vec<String> = given.iter().map(|field| format!("'{}', ", field.name)).collect();
        // The type checker reads this for `replace`.
        text += &format!("    @staticmethod\n    def {}():\n        return ({})\n", ARGUMENTS, names.concat());
        if option(options, "match_args", true)? {
            let places: Vec<String> = given.iter().filter(|field| !field.keyword_only).map(|field| format!("'{}', ", field.name)).collect();
            text += &format!("    @staticmethod\n    def {}():\n        return ({})\n", MATCH_ARGS, places.concat());
        }
        if frozen {
            text += &format!(
                "    def {FROZEN}(self, name):\n        if name:\n            raise LIB_FrozenInstanceError_IN_dataclasses(f\"cannot assign to field {{name!r}}\")\n        return self\n"
            );
        }
        // Those of a base class are about its fields.
        self.add(def, info, &text, place)?;
        info.fields = Some(fields);
        Ok(())
    }

    /// Takes the fields out of the body of a class.
    fn own_fields(&self, def: &mut ClassDef, place: &Place, keyword_only: bool) -> Result<Vec<Field>> {
        let mut fields: Vec<Field> = Vec::new();
        let mut keyword_only = keyword_only;
        let mut rest = Vec::new();
        for stmt in std::mem::take(&mut def.body) {
            let pos = stmt.pos;
            // Fields are no variables of the class here.
            let is_field = |name: &str| fields.iter().any(|field| field.name == name);
            if let Some(value) = stmt.parts().0.into_iter().find(|value| mentions(value, &is_field)) {
                return err(value.pos, "using a field of a dataclass in the body of the class is not supported");
            }
            let (name, annotation, value) = match stmt.kind {
                StmtKind::Declare { name, annotation } => (name, annotation, None),
                StmtKind::Assign { name, annotation: Some(annotation), value } => (name, annotation, Some(value)),
                StmtKind::Assign { ref name, ref value, .. } if self.call(value).is_some_and(|(function, ..)| function == "field¦dataclasses") => {
                    return err(pos, format!("TypeError: '{name}' is a field but has no type annotation"));
                }
                _ => {
                    rest.push(stmt);
                    continue;
                }
            };
            let last = |name: &str| name.rsplit('.').next().unwrap_or_default().to_string();
            match last(&annotation.name).as_str() {
                "KW_ONLY" => {
                    keyword_only = true;
                    continue;
                }
                "ClassVar" => {
                    if let Some(value) = value {
                        let annotation = annotation.args.into_iter().next();
                        rest.push(Stmt { kind: StmtKind::Assign { name, annotation, value }, pos });
                    }
                    continue;
                }
                _ => {}
            }
            let is_argument = last(&annotation.name) == "InitVar";
            let annotation = if is_argument { annotation.args.into_iter().next().unwrap_or(Annotation { name: String::new(), args: Vec::new() }) } else { annotation };
            let mut field =
                Field { name, annotation, default: None, init: true, repr: true, hash: None, compare: true, keyword_only, is_argument };
            let mut value = value;
            if let Some((_, args, keywords)) = value.as_ref().and_then(|value| self.call(value)).filter(|(function, ..)| function == "field¦dataclasses") {
                if let Some(arg) = args.first() {
                    return err(arg.pos, "TypeError: field() takes only named arguments");
                }
                let known = ["default", "default_factory", "init", "repr", "hash", "compare", "kw_only", "metadata"];
                if let Some((name, value)) = keywords.iter().find(|(name, _)| !known.contains(&name.as_str())) {
                    return err(value.pos, format!("field() has no argument '{name}'"));
                }
                let named = |name: &str| keywords.iter().find(|(known, _)| known == name).map(|(_, value)| value.clone());
                field.init = option(keywords, "init", true)?;
                field.repr = option(keywords, "repr", true)?;
                field.compare = option(keywords, "compare", true)?;
                field.hash = match named("hash") {
                    None | Some(Expr { kind: ExprKind::None, .. }) => None,
                    Some(_) => Some(option(keywords, "hash", true)?),
                };
                field.keyword_only = option(keywords, "kw_only", keyword_only)?;
                if let Some(factory) = named("default_factory") {
                    if named("default").is_some() {
                        return err(pos, "ValueError: cannot specify both default and default_factory");
                    }
                    let builtin = match &factory.kind {
                        ExprKind::Name(name) if self.resolve(name).is_none() => ["list", "dict", "set"].into_iter().position(|known| known == name),
                        _ => None,
                    };
                    field.default = Some(match builtin {
                        Some(index) => Default::Fresh(["[]", "{}", "set()"][index]),
                        None => {
                            let hidden = format!("_dataclass_make_{}_{}", place.unique, field.name);
                            rest.push(factory_method(&hidden, factory, pos)?);
                            Default::Method(hidden)
                        }
                    });
                }
                value = named("default");
            }
            if let Some(value) = value {
                let mutable = match &value.kind {
                    ExprKind::List(_) => "list",
                    ExprKind::Dict(_) => "dict",
                    ExprKind::Set(_) => "set",
                    ExprKind::Call { function, .. } if ["list", "dict", "set"].contains(&function.as_str()) => function,
                    _ => "",
                };
                if !mutable.is_empty() {
                    let name = &field.name;
                    return err(value.pos, format!("ValueError: mutable default <class '{mutable}'> for field {name} is not allowed: use default_factory"));
                }
                field.default = Some(if is_constant(&value) {
                    Default::Constant(value)
                } else {
                    let hidden = format!("{DEFAULT}{}_{}", place.unique, field.name);
                    rest.push(Stmt { kind: StmtKind::Assign { name: hidden.clone(), annotation: Some(field.annotation.clone()), value }, pos });
                    Default::Variable(hidden)
                });
            }
            fields.push(field);
        }
        def.body = rest;
        Ok(fields)
    }

    fn initializer(&self, fields: &[Field], post: bool, place: &Place) -> Result<Stmt> {
        let mut with_default: Option<&Field> = None;
        for field in fields.iter().filter(|field| field.init && !field.keyword_only) {
            match (with_default, &field.default) {
                (Some(before), None) => {
                    return err(place.pos, format!("TypeError: non-default argument '{}' follows default argument '{}'", field.name, before.name));
                }
                (_, Some(_)) => with_default = Some(field),
                _ => {}
            }
        }
        let plain = fields.iter().filter(|field| field.init && !field.keyword_only);
        let named = fields.iter().filter(|field| field.init && field.keyword_only);
        let ordered: Vec<&Field> = plain.chain(named).collect();
        let mut params = String::from("self");
        for (i, field) in ordered.iter().enumerate() {
            if field.keyword_only && (i == 0 || !ordered[i - 1].keyword_only) {
                params += ", *";
            }
            params += &format!(", {}", field.name);
            match &field.default {
                None => {}
                Some(Default::Constant(_)) => params += "=None",
                Some(_) => params += "=LIB__MISSING_IN_dataclasses",
            }
        }
        let value = |field: &Field| {
            let name = &field.name;
            let default = match &field.default {
                Some(Default::Fresh(text)) => text.to_string(),
                Some(Default::Variable(name)) => format!("self.{name}"),
                Some(Default::Method(name)) => format!("self.{name}()"),
                Some(Default::Constant(_)) if !field.init => "None".into(),
                _ => return field.init.then(|| name.clone()),
            };
            Some(if field.init { format!("{default} if isinstance({name}, LIB__Missing_IN_dataclasses) else {name}") } else { default })
        };
        let mut text = format!("    def __init__({params}):\n        pass\n");
        let mut assigned = Vec::new();
        for field in fields {
            let Some(value) = value(field) else { continue };
            assigned.push(field);
            // An argument for `__post_init__` stays a variable.
            let target = if field.is_argument { "" } else { "self." };
            text += &format!("        {target}{} = {value}\n", field.name);
        }
        if post {
            let arguments: Vec<&str> = fields.iter().filter(|field| field.is_argument).map(|field| &field.name[..]).collect();
            text += &format!("        self.__post_init__({})\n", arguments.join(", "));
        }
        let mut stmt = methods_of(&text, place.pos)?.remove(0);
        let StmtKind::FunctionDef(method) = &mut stmt.kind else { unreachable!("it is a method") };
        for (param, field) in method.params[1..].iter_mut().zip(&ordered) {
            if let Some(Default::Constant(value)) = &field.default {
                param.default = Some(value.clone());
            }
            param.annotation = Some(field.annotation.clone());
        }
        for (stmt, field) in method.body[1..].iter_mut().zip(&assigned) {
            let (StmtKind::AssignAttribute { annotation, value, .. } | StmtKind::Assign { annotation, value, .. }) = &mut stmt.kind else { continue };
            *annotation = Some(field.annotation.clone());
            if let (Some(Default::Constant(constant)), false) = (&field.default, field.init) {
                *value = constant.clone();
            }
        }
        Ok(stmt)
    }
}

/// A method that calls a `default_factory`.
fn factory_method(name: &str, factory: Expr, pos: Pos) -> Result<Stmt> {
    let value = match factory.kind {
        ExprKind::Lambda(def) if def.params.is_empty() => match def.body.into_iter().next().map(|stmt| stmt.kind) {
            Some(StmtKind::Return(Some(value))) => value,
            _ => return err(factory.pos, "a lambda like this is not supported as 'default_factory'"),
        },
        ExprKind::Name(function) => Expr { kind: ExprKind::Call { function, args: Vec::new(), keywords: Vec::new() }, pos: factory.pos },
        ExprKind::Attribute { object, name } => {
            Expr { kind: ExprKind::MethodCall { object, method: name, args: Vec::new(), keywords: Vec::new() }, pos: factory.pos }
        }
        kind => {
            let callee = Box::new(Expr { kind, pos: factory.pos });
            Expr { kind: ExprKind::CallValue { callee, args: Vec::new(), keywords: Vec::new() }, pos: factory.pos }
        }
    };
    let mut stmt = methods_of(&format!("    def {name}(self):\n        return None\n"), pos)?.remove(0);
    if let StmtKind::FunctionDef(method) = &mut stmt.kind {
        method.body = vec![Stmt { kind: StmtKind::Return(Some(value)), pos }];
    }
    Ok(stmt)
}

/// In the methods of a frozen class, `object.__setattr__(self, "x", value)` becomes
/// `self.x = value`. The position of `self` tells the type checker that this one is
/// allowed.
fn thaw(def: &mut ClassDef, place: &Place) {
    fn block(body: &mut [Stmt], place: &Place) {
        for stmt in body {
            if let StmtKind::Expr(Expr { kind: ExprKind::MethodCall { object, method, args, .. }, .. }) = &stmt.kind {
                let is_object = method == "__setattr__" && matches!(&object.kind, ExprKind::Name(name) if name == "object");
                if let (true, [target, Expr { kind: ExprKind::Str(name), .. }, value]) = (is_object, &args[..]) {
                    let object = Expr { kind: target.kind.clone(), pos: place.pos };
                    stmt.kind = StmtKind::AssignAttribute { object, name: name.clone(), annotation: None, value: value.clone() };
                }
            }
            stmt.kind.blocks_mut().into_iter().for_each(|inner| block(inner, place));
        }
    }
    for stmt in &mut def.body {
        if let StmtKind::FunctionDef(method) = &mut stmt.kind {
            block(&mut method.body, place);
        }
    }
}
