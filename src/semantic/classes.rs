//! Classes: which attributes their objects have, and calls of methods.
//!
//! Methods, properties and class variables are found by the method resolution
//! order that Python uses. Each method is specialized like a function, with the
//! class that defines it as the type of `self`. When subclasses override a
//! method, the class of the object selects one of the functions at run time.
//!
//! An attribute has one type in all classes that share it: those that mention
//! it as `self.name` or have a class variable `name`, as far as one object can
//! belong to several of them. It is stored in the same place in all their
//! objects, so with several base classes there can be unused places.
//!
//! A class as a value is a function that creates objects, see `functions.rs`.
//! That is also what `cls` is in a class method.

use crate::typing::{PROTOCOL, RUNTIME_PROTOCOL};
use crate::made_classes;
use crate::copies;
use crate::named_tuples::{UNHASHABLE, UNORDERED};
use super::*;
use std::collections::BTreeSet;

pub(super) struct ClassData<'a> {
    pub info: Class,
    pub def: &'a ast::ClassDef,
    pub pos: Pos,
    /// The name that refers to this class and nothing else. If the class has
    /// decorators, its own name is a variable for what they return.
    pub lookup: String,
    /// The names that the class body assigns, except for methods.
    pub variables: HashSet<String>,
    pub methods: HashMap<String, Member>,
    /// Whether the program creates objects of exactly this class.
    pub created: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Kind {
    /// Gets the object.
    Plain,
    Static,
    /// Gets the class.
    Class,
    Property,
}

/// A method or property of a class.
#[derive(Clone, Debug)]
pub(super) struct Member {
    /// The key in [`Analyzer::functions`], for a property that of its getter.
    pub key: String,
    pub kind: Kind,
    /// The key of the function that sets a property.
    pub setter: Option<String>,
    /// The key of the function that deletes a property.
    pub deleter: Option<String>,
}

/// What a dispatched call is for.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Method,
    Getter,
    Setter,
    Deleter,
}

/// What a function gets as its first argument.
#[derive(Clone, Copy, PartialEq)]
enum First {
    /// The object, as one of the given class.
    Object(Class),
    /// The class that the call is for.
    Class(Class),
    Nothing,
}

/// A function that a call can end up at.
struct Choice {
    key: String,
    first: First,
    /// The classes that select it.
    classes: Vec<usize>,
}

/// Special methods that operators, builtins and loops call through `invoke`.
const OPERATORS: &[&str] = &[
    "__init__", "__add__", "__sub__", "__mul__", "__matmul__", "__truediv__", "__floordiv__", "__mod__", "__pow__",
    "__radd__", "__rsub__", "__rmul__", "__rmatmul__", "__rtruediv__", "__rfloordiv__", "__rmod__", "__rpow__",
    "__iadd__", "__isub__", "__imul__", "__imatmul__", "__itruediv__", "__ifloordiv__", "__imod__", "__ipow__",
    "__and__", "__or__", "__xor__", "__lshift__", "__rshift__", "__rand__", "__ror__", "__rxor__", "__rlshift__",
    "__rrshift__", "__iand__", "__ior__", "__ixor__", "__ilshift__", "__irshift__", "__neg__", "__pos__",
    "__invert__", "__abs__", "__int__", "__float__", "__round__", "__divmod__", "__format__", "__getitem__",
    "__setitem__", "__delitem__", "__contains__", "__iter__", "__next__", "__reversed__", "__call__",
    "__getattr__", "__enter__", "__exit__", "__ne__", "__index__", "__bytes__", "__trunc__", "__floor__", "__ceil__",
    "__fspath__", "__aenter__", "__aexit__", "__aiter__", "__anext__", "__await__",
];

/// Whether a method with this name can return `NotImplemented`.
pub(super) fn can_decline(name: &str) -> bool {
    let others = ["init", "neg", "pos", "invert", "abs", "int", "float", "round", "divmod", "format", "getitem"];
    let is_operator = OPERATORS.iter().position(|known| *known == name);
    let end = OPERATORS.iter().position(|known| *known == "__neg__").expect("it is one of them");
    let is_other = others.iter().any(|other| name == format!("__{other}__"));
    is_operator.is_some_and(|at| at < end) && !is_other
        || matches!(name, "__eq__" | "__ne__" | "__lt__" | "__le__" | "__gt__" | "__ge__")
}

/// The method that gets values for attributes of objects like those of `argparse.Namespace`.
const SET_ATTRIBUTE: &str = "_set_attribute";
/// The key of the constructor of `object`, for calls through `super()`.
const OBJECT_INIT: &str = "object.__init__";

/// What the body of a class says about attributes.
#[derive(Default)]
struct Mentions {
    /// Attributes assigned through `self`, in order.
    assigned: Vec<String>,
    /// Attributes read through `self`.
    read: HashSet<String>,
    /// Whether `__setattr__` decides what an assignment does.
    asks: bool,
}

/// Before the name of a class variable that no class body assigns, in [`Extra`].
pub(super) const LATE: &str = "=";

type Methods<'a> = HashMap<String, Source<'a>>;

/// The parts of an [`ast`] class that matter before types are known.
struct Raw<'a> {
    def: &'a ast::ClassDef,
    pos: Pos,
    /// Indexes of the base classes.
    bases: Vec<usize>,
    /// The class itself and all it derives from, in the order of a search.
    order: Vec<usize>,
    variables: HashSet<String>,
    methods: HashMap<String, Member>,
    mentions: Mentions,
    /// Whether the body contains `__hash__ = None`.
    no_hash: bool,
}

/// Finds a representative in a union-find structure.
fn find(sets: &mut [usize], mut i: usize) -> usize {
    while sets[i] != i {
        sets[i] = sets[sets[i]];
        i = sets[i];
    }
    i
}

/// The method resolution order (C3): every class comes before its base
/// classes, which keep the order in which they are written.
fn resolution_order(id: usize, bases: &[usize], raw: &[Raw]) -> Option<Vec<usize>> {
    let mut lists: Vec<Vec<usize>> = bases.iter().map(|base| raw[*base].order.clone()).collect();
    lists.push(bases.to_vec());
    let mut order = vec![id];
    loop {
        lists.retain(|list| !list.is_empty());
        if lists.is_empty() {
            return Some(order);
        }
        let fits = |class: &usize| !lists.iter().any(|list| list[1..].contains(class));
        let next = lists.iter().map(|list| list[0]).find(fits)?;
        order.push(next);
        lists.iter_mut().for_each(|list| list.retain(|class| *class != next));
    }
}

/// Collects a class and those in its body.
fn gather<'a>(def: &'a ast::ClassDef, pos: Pos, out: &mut Vec<(&'a ast::ClassDef, Pos)>) {
    out.push((def, pos));
    for stmt in &def.body {
        if let ast::StmtKind::ClassDef(inner) = &stmt.kind {
            gather(inner, stmt.pos, out);
        }
    }
}

/// Collects the classes of the module, also in blocks.
fn gather_blocks<'a>(body: &'a [ast::Stmt], out: &mut Vec<(&'a ast::ClassDef, Pos)>) {
    for stmt in body {
        if let ast::StmtKind::ClassDef(def) = &stmt.kind {
            gather(def, stmt.pos, out);
        }
        stmt.parts().1.into_iter().for_each(|block| gather_blocks(block, out));
    }
}

/// Collects the classes in functions and methods.
fn gather_local<'a>(body: &'a [ast::Stmt], in_function: bool, out: &mut Vec<(&'a ast::ClassDef, Pos)>) {
    for stmt in body {
        match &stmt.kind {
            ast::StmtKind::FunctionDef(def) => gather_local(&def.body, true, out),
            ast::StmtKind::ClassDef(def) => {
                if in_function {
                    gather(def, stmt.pos, out);
                }
                gather_local(&def.body, false, out);
            }
            _ => stmt.parts().1.into_iter().for_each(|block| gather_local(block, in_function, out)),
        }
    }
}

/// Makes a function that calls the variable `callee` with all its arguments.
fn forwarder(name: &str, first: Option<&str>, value: bool, rest: bool, callee: &str, pos: Pos) -> &'static ast::FunctionDef {
    let new = |kind| ast::Expr { kind, pos };
    let variable = |name: &str| new(ast::ExprKind::Name(name.into()));
    let param = |name: &str, kind| ast::Param { name: name.into(), kind, annotation: None, default: None };
    let plain: Vec<&str> = first.into_iter().chain(value.then_some("value")).collect();
    let mut params: Vec<_> = plain.iter().map(|name| param(name, ast::ParamKind::PositionalOnly)).collect();
    let mut args: Vec<_> = plain.iter().map(|name| variable(name)).collect();
    let mut keywords = Vec::new();
    if rest {
        params.extend([param("args", ast::ParamKind::Rest), param("kwargs", ast::ParamKind::KeywordRest)]);
        args.push(new(ast::ExprKind::Starred(Box::new(variable("args")))));
        keywords.push(("**".to_string(), variable("kwargs")));
    }
    let call = new(ast::ExprKind::Call { function: callee.into(), args, keywords });
    let body = vec![ast::Stmt { kind: ast::StmtKind::Return(Some(call)), pos }];
    Box::leak(Box::new(ast::FunctionDef { name: name.into(), params, body, decorators: Vec::new(), is_async: false }))
}

/// The hidden variable for what the decorators of a method return.
pub(super) fn decorated_name(key: &str) -> String {
    format!("{key} decorated")
}

/// Splits the decorators of a method into what is built in, which must come
/// first, and the others.
fn split_decorators(def: &ast::FunctionDef) -> Result<(Option<(&'static str, Option<String>)>, &[ast::Expr])> {
    fn known(decorator: &ast::Expr) -> Option<(&'static str, Option<String>)> {
        let find = |all: [&'static str; 3], name: &str| all.into_iter().find(|known| *known == name);
        match &decorator.kind {
            ast::ExprKind::Name(name) => Some((find(["property", "staticmethod", "classmethod"], name)?, None)),
            ast::ExprKind::Attribute { object, name } => {
                Some((find(["setter", "getter", "deleter"], name)?, Some(object.dotted()?)))
            }
            _ => None,
        }
    }
    let Some((first, rest)) = def.decorators.split_first() else { return Ok((None, &[])) };
    if let Some(other) = rest.iter().find(|decorator| known(decorator).is_some()) {
        return err(other.pos, "'@property', '@staticmethod' and the like must be the first decorator");
    }
    match known(first) {
        None => Ok((None, &def.decorators)),
        found => Ok((found, rest)),
    }
}

/// The key of the function for a method, the builtin decorator with its
/// property, and the other decorators.
type MethodParts<'d> = (String, Option<(&'static str, Option<String>)>, &'d [ast::Expr]);

pub(super) fn method_parts<'d>(class: &str, def: &'d ast::FunctionDef) -> Result<MethodParts<'d>> {
    let (builtin, others) = split_decorators(def)?;
    let key = match builtin {
        Some((accessor @ ("setter" | "getter" | "deleter"), _)) => format!("{class}.{}.{accessor}", def.name),
        _ => format!("{class}.{}", def.name),
    };
    Ok((key, builtin, others))
}

/// Reads the body of a class. Adds its methods to the functions, and its
/// variables to the module's names.
fn read_body<'a>(
    raw: &mut Raw<'a>,
    id: usize,
    functions: &mut Methods<'a>,
    names: &mut HashSet<String>,
) -> Result<()> {
    let def = raw.def;
    let class = &def.name;
    for item in &def.body {
        if let ast::StmtKind::FunctionDef(method) = &item.kind {
            let name = &method.name;
            let special = name.starts_with("__") && name.ends_with("__");
            let known = OPERATORS.contains(&name.as_str()) || HOOKS.iter().any(|(n, _)| n == name) || name == "__post_init__" || special::KNOWN.contains(&name.as_str()) || name == "__missing__";
            if special && !known {
                return err(item.pos, format!("the special method '{name}' is not supported yet"));
            }
            let (key, builtin, others) = method_parts(class, method)?;
            let kind = match &builtin {
                None => Kind::Plain,
                Some(("staticmethod", _)) => Kind::Static,
                Some(("classmethod", _)) => Kind::Class,
                _ => Kind::Property,
            };
            if special && kind != Kind::Plain && !special::OF_CLASSES.contains(&name.as_str()) {
                return err(item.pos, format!("the special method '{name}' cannot be a static method, class method or property"));
            }
            let setter = matches!(builtin, Some(("setter", _)));
            let deleter = matches!(builtin, Some(("deleter", _)));
            if let Some(("setter" | "getter" | "deleter", Some(property))) = &builtin {
                if !raw.methods.get(property).is_some_and(|member| member.kind == Kind::Property) {
                    return err(item.pos, format!("'{property}' is not a property of this class"));
                }
            }
            let receiver = match method.params.first() {
                _ if kind == Kind::Static => None,
                Some(ast::Param { name, kind: ast::ParamKind::Plain | ast::ParamKind::PositionalOnly, .. }) => Some(name),
                _ => return err(item.pos, "a method needs a first parameter for the object, usually 'self'"),
            };
            let bound = receiver.is_some();
            let source = |def, pos| Ok(Source { class: Some(id), bound, ..Source::new(def, pos)? });
            if functions.contains_key(&key) {
                return err(item.pos, format!("method '{key}' is defined twice"));
            }
            if others.is_empty() {
                functions.insert(key.clone(), source(method, item.pos)?);
            } else {
                // The method itself is a nested function to the rest of the
                // compiler. This one passes everything on to the result.
                functions.insert(scopes::nested_key(name, item.pos), source(method, item.pos)?);
                let callee = decorated_name(&key);
                names.insert(callee.clone());
                let first = match kind {
                    Kind::Static => None,
                    Kind::Class => Some("cls"),
                    _ => Some("self"),
                };
                // The runtime calls some methods with a fixed number of arguments.
                let is_hook = HOOKS.iter().any(|(hook, _)| hook == name);
                let value = setter || (is_hook && matches!(name.as_str(), "__eq__" | "__lt__" | "__le__" | "__gt__" | "__ge__"));
                let def = forwarder(name, first, value, kind != Kind::Property && !is_hook, &callee, item.pos);
                functions.insert(key.clone(), source(def, item.pos)?);
            }
            // The copies of `__setattr__` are for all names, and only some are ever used.
            let is_copy = name.starts_with(special::SET) || name.starts_with(special::DELETE);
            if let (Some(receiver), true) = (receiver, kind != Kind::Class && !is_copy) {
                raw.mentions.block(receiver, &method.body);
            }
            let property = builtin.and_then(|(_, property)| property);
            let known = property.as_ref().and_then(|property| raw.methods.get(property)).cloned();
            let member = match known {
                Some(known) if setter => Member { setter: Some(key), ..known },
                Some(known) if deleter => Member { deleter: Some(key), ..known },
                Some(known) => Member { key, ..known },
                None => Member { key, kind, setter: None, deleter: None },
            };
            if raw.methods.insert(name.clone(), member).is_some() && property.as_ref() != Some(name) {
                return err(item.pos, format!("method '{class}.{name}' is defined twice"));
            }
            continue;
        }
        if let ast::StmtKind::Assign { name, value, .. } = &item.kind {
            if name == "__hash__" && value.kind == ast::ExprKind::None {
                raw.no_hash = true;
                continue;
            }
            if let Some(member) = derived_member(&raw.methods, value) {
                let member = member?;
                if member.kind == Kind::Static {
                    // What it gets first need not be an object.
                    functions.get_mut(&member.key).unwrap().bound = false;
                }
                raw.methods.insert(name.clone(), member);
                continue;
            }
        }
        if let ast::StmtKind::Global(_) = &item.kind {
            return err(item.pos, "'global' in a class body is not supported");
        }
        let mut assigned = HashSet::new();
        assigned_names(std::slice::from_ref(item), &mut assigned);
        if let ast::StmtKind::ClassDef(inner) = &item.kind {
            if !inner.decorators.is_empty() {
                assigned.insert(last_part(&inner.name).to_string());
            }
        }
        names.extend(assigned.iter().map(|name| format!("{class}.{name}")));
        raw.variables.extend(assigned);
    }
    if let Some(name) = raw.variables.iter().find(|name| raw.methods.contains_key(*name)) {
        return err(raw.pos, format!("'{name}' is both a method and a variable of '{class}'"));
    }
    Ok(())
}

/// Handles `name = method` in a class body, and `name = property(getter)` and
/// the like. `None` if the value is something else.
fn derived_member(methods: &HashMap<String, Member>, value: &ast::Expr) -> Option<Result<Member>> {
    let method = |expr: &ast::Expr| match &expr.kind {
        ast::ExprKind::Name(name) => methods.get(name),
        _ => None,
    };
    if let Some(member) = method(value) {
        return Some(Ok(member.clone()));
    }
    let ast::ExprKind::Call { function, args, keywords } = &value.kind else { return None };
    let kind = match function.as_str() {
        "property" => Kind::Property,
        "staticmethod" => Kind::Static,
        "classmethod" => Kind::Class,
        _ => return None,
    };
    let (Some(first), true) = (args.first(), keywords.is_empty()) else {
        return Some(err(value.pos, format!("{function}() needs a method of this class here")));
    };
    let other = |at: usize| args.get(at).map(|arg| method(arg).map(|member| member.key.clone()));
    match (method(first), other(1), other(2), args.len()) {
        (Some(first), None, None, 1) => Some(Ok(Member { kind, ..first.clone() })),
        (Some(first), Some(Some(setter)), None | Some(Some(_)), 2 | 3) if kind == Kind::Property => {
            Some(Ok(Member { kind, setter: Some(setter), deleter: other(2).flatten(), key: first.key.clone() }))
        }
        _ => Some(err(value.pos, format!("{function}() needs a method of this class here"))),
    }
}

/// The part of the name of a class that Python's `__name__` gives.
pub(super) fn last_part(name: &str) -> &str {
    name.rsplit('.').next().unwrap()
}

/// Finds all classes and works out the attributes of their objects. Adds the
/// methods to the functions, and the class variables to the module's names.
pub(super) fn collect<'a>(
    module: &'a ast::Module,
    functions: &mut Methods<'a>,
    names: &mut HashSet<String>,
    extra: &Extra,
) -> Result<(Vec<ClassData<'a>>, Vec<FieldInfo>)> {
    let mut found = Vec::new();
    gather_blocks(&module.body, &mut found);
    gather_local(&module.body, false, &mut found);
    let mut raw: Vec<Raw> = Vec::new();
    for (id, (def, pos)) in found.iter().enumerate() {
        let (def, pos) = (*def, *pos);
        let taken = raw.iter().any(|other| other.def.name == def.name);
        if taken || names.contains(&def.name) || functions.contains_key(&def.name) {
            return err(pos, format!("the name '{}' is used for a class and for something else", def.name));
        }
        let mut bases = Vec::new();
        for (base, _) in &def.bases {
            // In a class body, the names there come first.
            let outer = def.name.rsplit_once('.').map(|(outer, _)| format!("{outer}.{base}"));
            let find = |name: &str| raw.iter().position(|other| other.def.name == name);
            match outer.and_then(|name| find(&name)).or_else(|| find(base)) {
                Some(base) => bases.push(base),
                None => return err(pos, format!("the base class '{base}' is not defined before this class")),
            }
        }
        let Some(order) = resolution_order(id, &bases, &raw) else {
            return err(pos, format!("the base classes of '{}' contradict each other about their order", def.name));
        };
        let (variables, methods, mentions) = Default::default();
        let mut new = Raw { def, pos, bases, order, variables, methods, mentions, no_hash: false };
        let defines = |def: &ast::ClassDef| def.body.iter().any(|stmt| matches!(&stmt.kind, ast::StmtKind::FunctionDef(def) if def.name == "__setattr__"));
        new.mentions.asks = defines(def) || new.order.iter().any(|class| raw.get(*class).is_some_and(|class| defines(class.def)));
        read_body(&mut new, id, functions, names)?;
        raw.push(new);
    }
    for class in raw.iter().filter(|class| !class.def.decorators.is_empty()) {
        names.insert(class.def.name.clone());
    }
    if !raw.is_empty() {
        // `super()` can also lead to no class at all.
        let param = ast::Param { name: "self".into(), kind: ast::ParamKind::PositionalOnly, annotation: None, default: None };
        let def = ast::FunctionDef { name: "__init__".into(), params: vec![param], body: Vec::new(), decorators: Vec::new(), is_async: false };
        let source = Source::new(Box::leak(Box::new(def)), Pos::default())?;
        functions.insert(OBJECT_INIT.into(), Source { bound: true, ..source });
    }

    // Class variables can be overridden in an object from anywhere.
    let mut overridden = HashSet::new();
    let is_class = |name: &str| name == "cls" || raw.iter().any(|class| class.def.name == name);
    attribute_targets(&module.body, &is_class, &mut overridden);
    for class in &mut raw {
        let mut names: Vec<_> = class.variables.intersection(&overridden).collect();
        names.sort();
        names.into_iter().for_each(|name| class.mentions.assign(name));
    }

    for (class, name) in extra {
        if let Some(class) = raw.iter_mut().find(|raw| raw.def.name == *class) {
            match name.strip_prefix(LATE) {
                Some(name) => {
                    names.insert(format!("{}.{name}", class.def.name));
                    class.variables.insert(name.to_string());
                }
                None => class.mentions.assign(name),
            }
        }
    }

    // Classes are related if they have a common base class or subclass.
    let mut groups: Vec<usize> = (0..raw.len()).collect();
    for (id, class) in raw.iter().enumerate() {
        for base in &class.bases {
            let (a, b) = (find(&mut groups, id), find(&mut groups, *base));
            groups[a.max(b)] = a.min(b);
        }
    }
    let groups: Vec<usize> = (0..raw.len()).map(|id| find(&mut groups, id)).collect();
    let related_defines = |id: usize, name: &str| (0..raw.len()).any(|c| groups[c] == groups[id] && raw[c].methods.contains_key(name));

    // The attributes that the program assigns, with the classes that share
    // each one.
    let mut fields: Vec<(String, Vec<usize>)> = Vec::new();
    for (id, class) in raw.iter().enumerate() {
        let hidden = if class.pos.line == 0 { exceptions::hidden_fields(&class.def.name) } else { &[] };
        fields.extend(hidden.iter().map(|(name, _)| (name.to_string(), vec![id])));
    }
    let builtin = fields.len();
    let mentions = |id: usize, name: &String| {
        let class: &Raw = &raw[id];
        class.mentions.assigned.contains(name) || class.mentions.read.contains(name) || class.variables.contains(name)
    };
    for id in 0..raw.len() {
        for name in &raw[id].mentions.assigned {
            if fields[builtin..].iter().any(|(known, classes)| known == name && classes.contains(&id)) {
                continue;
            }
            let is_a = |known: &str| {
                let same = |c: &usize| raw[*c].pos.line == 0 && raw[*c].def.name.trim_start_matches('@') == known;
                raw[id].order.iter().any(same)
            };
            if exceptions::is_builtin_attribute(name, is_a) {
                continue;
            }
            let is_property = |c: usize| raw[c].methods.get(name).is_some_and(|member| member.kind == Kind::Property);
            if (0..raw.len()).any(|c| groups[c] == groups[id] && is_property(c)) {
                continue;
            }
            let mut sets: Vec<usize> = (0..raw.len()).collect();
            for class in raw.iter() {
                let mut sharing = class.order.iter().copied().filter(|c| mentions(*c, name));
                let Some(first) = sharing.next() else { continue };
                for other in sharing {
                    let (a, b) = (find(&mut sets, first), find(&mut sets, other));
                    sets[a.max(b)] = a.min(b);
                }
            }
            let own = find(&mut sets, id);
            fields.push((name.clone(), (0..raw.len()).filter(|c| mentions(*c, name) && find(&mut sets, *c) == own).collect()));
        }
    }
    // Attributes of base classes come first.
    fields[builtin..].sort_by_key(|(_, classes)| classes[0]);
    let has = |class: &Raw, field: usize| fields[field].1.iter().any(|c| class.order.contains(c));
    for class in &raw {
        for (field, (name, _)) in fields.iter().enumerate() {
            if class.methods.contains_key(name) && has(class, field) {
                return err(class.pos, format!("'{name}' is both a method and an attribute of '{}'", class.def.name));
            }
        }
    }

    // No two attributes of one object can have the same place.
    let present: Vec<Vec<usize>> = raw.iter().map(|c| (0..fields.len()).filter(|f| has(c, *f)).collect()).collect();
    let mut slots: Vec<usize> = Vec::new();
    for field in 0..fields.len() {
        let mut taken = BTreeSet::new();
        for all in present.iter().filter(|all| all.contains(&field)) {
            taken.extend(all.iter().filter(|other| **other < field).map(|other| slots[*other]));
        }
        slots.push((0..).find(|slot| !taken.contains(slot)).unwrap());
    }

    let mut result: Vec<ClassData> = Vec::new();
    for (id, class) in raw.iter().enumerate() {
        let mut layout = Vec::new();
        for field in &present[id] {
            if layout.len() <= slots[*field] {
                layout.resize(slots[*field] + 1, (String::new(), usize::MAX));
            }
            layout[slots[*field]] = (fields[*field].0.clone(), *field);
        }
        let any = |name: &str| class.order.iter().any(|c| raw[*c].methods.contains_key(name));
        // The first class that says something about hashes or equality decides.
        let hashing = |id: usize| {
            let says = |c: &&usize| {
                raw[**c].no_hash || raw[**c].methods.contains_key("__eq__") || raw[**c].methods.contains_key("__hash__")
            };
            let owner = raw[id].order.iter().find(says).copied();
            owner.map(|owner| (owner, raw[owner].methods.contains_key("__hash__")))
        };
        let info = Class(Box::leak(Box::new(ClassInfo {
            id,
            name: class.def.name.clone(),
            order: class.order[1..].iter().map(|c| result[*c].info).collect(),
            group: groups[id],
            fields: layout,
            has_hooks: HOOKS.iter().any(|(name, _)| related_defines(id, name)),
            is_hashable: hashing(id).map_or(true, |(_, hashable)| hashable),
            can_hash: (0..raw.len()).any(|c| raw[c].order.contains(&id) && hashing(c).map_or(true, |(_, hashable)| hashable)),
            is_ordered: any("__lt__") || any("__gt__"),
            is_named_tuple: class.order.iter().any(|c| raw[*c].methods.contains_key(TUPLE)),
            value: [(made_classes::INT_VALUE, Type::Int), (made_classes::TEXT_VALUE, Type::Str)].into_iter().find(|(name, _)| any(name)).map(|(_, ty)| ty),
            is_exception: class.order.iter().any(|c| {
                raw[*c].pos.line == 0 && raw[*c].def.name.trim_start_matches('@') == "BaseException"
            }),
        })));
        let decorated = !class.def.decorators.is_empty();
        result.push(ClassData {
            info,
            def: class.def,
            pos: class.pos,
            lookup: if decorated { format!("{} class", class.def.name) } else { class.def.name.clone() },
            variables: class.variables.clone(),
            methods: class.methods.clone(),
            created: class.pos.line == 0,
        });
    }
    let mut infos: Vec<FieldInfo> = Vec::new();
    for (i, (name, classes)) in fields.iter().enumerate() {
        let hidden = if i < builtin { exceptions::hidden_fields(&raw[classes[0]].def.name) } else { &[] };
        let ty = match name.as_str() {
            // The first class is the one for all exceptions.
            "@cause" | "@context" => Type::Class(result[0].info),
            "@group" => Type::Optional(Type::List(Type::Class(result[0].info).leak()).leak()),
            ORDER => Type::Optional(&Type::Str),
            _ => hidden.iter().find(|(hidden, _)| hidden == name).map_or(Type::Unknown, |(_, ty)| *ty),
        };
        infos.push(FieldInfo { ty, checked: false, order: None, is_weak: name == typed::WEAK });
    }
    for (id, info) in infos.iter_mut().enumerate() {
        // All classes that share the attribute must keep the order, at the same place.
        let having = result.iter().filter(|class| class.info.0.fields.iter().any(|(name, field)| *field == id && !name.contains('@')));
        let mut places = having.map(|class| class.info.field(ORDER).map(|field| field.slot));
        let first = places.next().flatten();
        info.order = first.filter(|_| places.all(|place| place == first));
    }
    for class in &result {
        let (assigned, _) = initialized(&result, functions, class.info, 0);
        for (name, id) in class.info.0.fields.iter().filter(|(name, _)| !name.is_empty()) {
            // Those with `@` are for variables of functions around the class.
            // Something else can see the object before, or not assign what it is asked to.
            let is_open = ["__new__", "__setattr__"].iter().any(|method| class.info.ancestors().any(|class| result[class.0.id].methods.contains_key(*method)));
            infos[*id].checked |= *id >= builtin && (is_open || !assigned.contains(name)) && !name.contains('@');
        }
    }
    Ok((result, infos))
}

/// Gives the classes in the body of a class names such as `Outer.Inner`.
pub(crate) fn name_inner_classes(def: &mut ast::ClassDef) {
    for stmt in &mut def.body {
        if let ast::StmtKind::ClassDef(inner) = &mut stmt.kind {
            inner.name = format!("{}.{}", def.name, inner.name);
            name_inner_classes(inner);
        }
    }
}

/// Does that for the classes at the top level. `None` if there are none in them.
pub(super) fn with_nested_names(module: &ast::Module) -> Option<ast::Module> {
    let is_class = |stmt: &ast::Stmt| matches!(stmt.kind, ast::StmtKind::ClassDef(_));
    let nests = |stmt: &ast::Stmt| matches!(&stmt.kind, ast::StmtKind::ClassDef(def) if def.body.iter().any(is_class));
    fn any(body: &[ast::Stmt], test: &impl Fn(&ast::Stmt) -> bool) -> bool {
        body.iter().any(|stmt| test(stmt) || stmt.parts().1.into_iter().any(|block| any(block, test)))
    }
    fn rename(body: &mut [ast::Stmt]) {
        for stmt in body {
            match &mut stmt.kind {
                ast::StmtKind::ClassDef(def) => name_inner_classes(def),
                kind => kind.blocks_mut().into_iter().for_each(|block| rename(block)),
            }
        }
    }
    if !any(&module.body, &nests) {
        return None;
    }
    let mut module = module.clone();
    rename(&mut module.body);
    Some(module)
}

/// Collects the names of attributes that statements assign, except for those of
/// classes themselves.
pub(super) fn attribute_targets(body: &[ast::Stmt], is_class: &impl Fn(&str) -> bool, out: &mut HashSet<String>) {
    fn target(object: &ast::Expr, name: &str, is_class: &impl Fn(&str) -> bool, out: &mut HashSet<String>) {
        if !matches!(&object.kind, ast::ExprKind::Name(object) if is_class(object)) {
            out.insert(name.to_string());
        }
    }
    fn unpack(expr: &ast::Expr, is_class: &impl Fn(&str) -> bool, out: &mut HashSet<String>) {
        match &expr.kind {
            ast::ExprKind::Attribute { object, name } => target(object, name, is_class, out),
            ast::ExprKind::Tuple(targets) | ast::ExprKind::Chain(targets) => {
                targets.iter().for_each(|expr| unpack(expr, is_class, out));
            }
            ast::ExprKind::Starred(target) => unpack(target, is_class, out),
            _ => {}
        }
    }
    for stmt in body {
        match &stmt.kind {
            ast::StmtKind::AssignAttribute { object, name, .. }
            | ast::StmtKind::AugAssignAttribute { object, name, .. } => target(object, name, is_class, out),
            ast::StmtKind::Unpack { target, .. } | ast::StmtKind::For { target, .. } => unpack(target, is_class, out),
            ast::StmtKind::With { target: Some(target), .. } => unpack(target, is_class, out),
            ast::StmtKind::FunctionDef(def) => attribute_targets(&def.body, is_class, out),
            ast::StmtKind::ClassDef(def) => attribute_targets(&def.body, is_class, out),
            _ => {}
        }
        stmt.parts().1.into_iter().for_each(|block| attribute_targets(block, is_class, out));
    }
}

/// The attribute that an expression names, if it is one of `receiver`.
fn own_attribute<'e>(receiver: &str, expr: &'e ast::Expr) -> Option<&'e str> {
    match &expr.kind {
        ast::ExprKind::Attribute { object, name } => {
            matches!(&object.kind, ast::ExprKind::Name(object) if object == receiver).then_some(name)
        }
        _ => None,
    }
}

impl Mentions {
    fn block(&mut self, receiver: &str, body: &[ast::Stmt]) {
        for stmt in body {
            match &stmt.kind {
                ast::StmtKind::AssignAttribute { object, name, .. }
                | ast::StmtKind::AugAssignAttribute { object, name, .. } => {
                    let is_raw = matches!(&stmt.kind, ast::StmtKind::AssignAttribute { annotation: Some(annotation), .. } if annotation.name == special::RAW);
                    if matches!(&object.kind, ast::ExprKind::Name(object) if object == receiver) && (is_raw || !self.asks) {
                        self.assign(name);
                    }
                }
                ast::StmtKind::Unpack { target, .. }
                | ast::StmtKind::For { target, .. }
                | ast::StmtKind::With { target: Some(target), .. } => {
                    self.target(receiver, target);
                }
                ast::StmtKind::FunctionDef(def) => self.block(receiver, &def.body),
                _ => {}
            }
            let (exprs, blocks) = stmt.parts();
            exprs.into_iter().for_each(|expr| self.expr(receiver, expr));
            blocks.into_iter().for_each(|block| self.block(receiver, block));
        }
    }

    fn assign(&mut self, name: &str) {
        if !self.assigned.iter().any(|known| known == name) {
            self.assigned.push(name.to_string());
        }
    }

    fn target(&mut self, receiver: &str, target: &ast::Expr) {
        match (own_attribute(receiver, target), &target.kind) {
            (Some(_), _) if self.asks => {}
            (Some(name), _) => self.assign(name),
            (_, ast::ExprKind::Tuple(targets) | ast::ExprKind::Chain(targets)) => {
                targets.iter().for_each(|target| self.target(receiver, target));
            }
            (_, ast::ExprKind::Starred(target)) => self.target(receiver, target),
            _ => self.expr(receiver, target),
        }
    }

    fn expr(&mut self, receiver: &str, expr: &ast::Expr) {
        if let Some(name) = own_attribute(receiver, expr) {
            self.read.insert(name.to_string());
        }
        expr.children().into_iter().for_each(|child| self.expr(receiver, child));
    }
}

/// The attributes that every new object of a class certainly has before
/// anything else can see it, and whether that is known up to the end of its
/// `__init__`. Only considers the classes from number `from` on in the order
/// of the search.
fn initialized(classes: &[ClassData], functions: &Methods, class: Class, from: usize) -> (HashSet<String>, bool) {
    let methods = |class: &Class| &classes[class.0.id].methods;
    let mut order = class.ancestors().enumerate().skip(from);
    let Some((at, owner)) = order.find(|(_, class)| methods(class).contains_key("__init__")) else {
        return (HashSet::new(), true);
    };
    let def = functions[&methods(&owner)["__init__"].key].def;
    let mut assigned = HashSet::new();
    let scan = Initializer { classes, functions, class, at, receiver: &def.params[0].name };
    let complete = scan.block(&def.body, &mut assigned);
    (assigned, complete)
}

struct Initializer<'a, 'b> {
    classes: &'b [ClassData<'a>],
    functions: &'b Methods<'a>,
    /// The class of the object.
    class: Class,
    /// Which of the classes it derives from defines the method.
    at: usize,
    receiver: &'b str,
}

impl Initializer<'_, '_> {
    /// Collects what is certainly assigned. Stops with `false` at anything that
    /// may use the unfinished object or leave the method.
    fn block(&self, body: &[ast::Stmt], assigned: &mut HashSet<String>) -> bool {
        body.iter().all(|stmt| self.statement(stmt, assigned))
    }

    fn statement(&self, stmt: &ast::Stmt, assigned: &mut HashSet<String>) -> bool {
        use ast::StmtKind::*;
        if let Expr(expr) = &stmt.kind {
            if let Some(result) = self.parent_call(expr, assigned) {
                return result;
            }
        }
        if let AssignAttribute { object, name, value, .. } = &stmt.kind {
            if matches!(&object.kind, ast::ExprKind::Name(object) if object == self.receiver) {
                // Properties can do anything.
                return self.class.field(name).is_some() && self.harmless(value, assigned) && {
                    assigned.insert(name.clone());
                    true
                };
            }
        }
        let (exprs, _) = stmt.parts();
        if !exprs.into_iter().all(|expr| self.harmless(expr, assigned)) {
            return false;
        }
        match &stmt.kind {
            // The function may use the object as soon as it exists.
            Return(_) | FunctionDef(_) => false,
            Assign { name, .. } | AugAssign { name, .. } => name != self.receiver,
            Unpack { target, .. } => self.target(target, assigned),
            If { body, else_body, .. } => {
                let (mut a, mut b) = (assigned.clone(), assigned.clone());
                let complete = [self.block(body, &mut a), self.block(else_body, &mut b)];
                // Nobody gets to see the object after a `raise`.
                let raises = |body: &[ast::Stmt]| matches!(body.last().map(|stmt| &stmt.kind), Some(Raise { .. }));
                assigned.extend(match (raises(body), raises(else_body)) {
                    (true, false) => b,
                    (false, true) => a,
                    _ => a.intersection(&b).cloned().collect(),
                });
                complete == [true, true]
            }
            For { target, body, else_body, .. } => {
                self.target(target, assigned)
                    && self.block(body, &mut assigned.clone())
                    && self.block(else_body, &mut assigned.clone())
            }
            While { body, else_body, .. } => {
                self.block(body, &mut assigned.clone()) && self.block(else_body, &mut assigned.clone())
            }
            Try { .. } => stmt.parts().1.into_iter().all(|block| self.block(block, &mut assigned.clone())),
            With { target, body, .. } => {
                target.as_ref().map_or(true, |target| self.target(target, &mut assigned.clone()))
                    && self.block(body, &mut assigned.clone())
            }
            _ => true,
        }
    }

    fn target(&self, target: &ast::Expr, assigned: &mut HashSet<String>) -> bool {
        if let Some(name) = own_attribute(self.receiver, target) {
            assigned.insert(name.to_string());
            return self.class.field(name).is_some();
        }
        match &target.kind {
            ast::ExprKind::Name(name) => name != self.receiver,
            ast::ExprKind::Tuple(targets) | ast::ExprKind::Chain(targets) => {
                targets.iter().all(|target| self.target(target, assigned))
            }
            ast::ExprKind::Starred(target) => self.target(target, assigned),
            _ => self.harmless(target, assigned),
        }
    }

    /// Whether the unfinished object is only used to read attributes it has.
    fn harmless(&self, expr: &ast::Expr, assigned: &HashSet<String>) -> bool {
        match own_attribute(self.receiver, expr) {
            Some(name) => assigned.contains(name),
            None if matches!(&expr.kind, ast::ExprKind::Name(name) | ast::ExprKind::Named { name, .. }
                if name == self.receiver) => false,
            None => expr.children().into_iter().all(|child| self.harmless(child, assigned)),
        }
    }

    /// Handles `super().__init__(...)`.
    fn parent_call(&self, expr: &ast::Expr, assigned: &mut HashSet<String>) -> Option<bool> {
        let ast::ExprKind::MethodCall { object, method, args, keywords } = &expr.kind else { return None };
        if method != "__init__" || !matches!(&object.kind, ast::ExprKind::Call { function, args, .. } if function == "super" && args.is_empty()) {
            return None;
        }
        if !args.iter().chain(keywords.iter().map(|(_, arg)| arg)).all(|arg| self.harmless(arg, assigned)) {
            return Some(false);
        }
        let (names, complete) = initialized(self.classes, self.functions, self.class, self.at + 1);
        assigned.extend(names);
        Some(complete)
    }
}

/// Whether values of a builtin type could have all these attributes. Only says no if one
/// of them is surely missing.
fn may_have(ty: Type, names: &[String]) -> bool {
    // All that any builtin type has, except for names such as `__len__`.
    const KNOWN: &str = " add aiter append as_integer_ratio bit_count bit_length capitalize casefold center clear close conjugate \
        copy count decode denominator difference difference_update discard encode endswith expandtabs extend find format \
        format_map from_bytes fromhex fromkeys get gi_code gi_frame gi_running gi_yieldfrom hex imag index insert \
        intersection intersection_update is_integer isalnum isalpha isascii isdecimal isdigit isdisjoint isidentifier \
        islower isnumeric isprintable isspace issubset issuperset istitle isupper items join keys ljust lower lstrip \
        maketrans mapping name numerator partition pop popitem real remove removeprefix removesuffix replace reverse rfind \
        rindex rjust rpartition rsplit rstrip send setdefault sort split splitlines startswith strip swapcase \
        symmetric_difference symmetric_difference_update throw title to_bytes translate union update upper values zfill \
        cancel cancelled done result exception add_done_callback remove_done_callback get_coro get_name set_name \
        get_loop get_stack print_stack cancelling uncancel set_result set_exception get_context ";
    !matches!(ty, Type::None) && names.iter().all(|name| name.starts_with("__") || KNOWN.contains(&format!(" {name} ")))
}

/// Whether values of a type are instances of the builtin type with this name.
/// `None` if there is no such type.
fn is_builtin(ty: Type, name: &str) -> Option<bool> {
    Some(match name {
        "int" => matches!(ty, Type::Int | Type::Big | Type::Bool),
        "float" => ty == Type::Float,
        "complex" => ty == Type::Complex,
        "bool" => ty == Type::Bool,
        "str" => ty == Type::Str,
        "bytes" => ty == Type::Bytes,
        "list" => matches!(ty, Type::List(_)),
        "dict" => matches!(ty, Type::Dict(..)),
        "set" => matches!(ty, Type::Set(_)),
        "frozenset" => matches!(ty, Type::Frozen(_)),
        "tuple" => ty.is_tuple(),
        _ => return None,
    })
}

impl<'a> Analyzer<'a> {
    // ---- Finding classes and what is in them ----

    /// The class that a name, which can contain dots, refers to, unless a
    /// variable hides it.
    pub(super) fn class_named(&self, cx: &Context, name: &str) -> Option<Class> {
        if name.contains(LOCALS) {
            // `modules` has resolved it.
            return self.classes.iter().find(|class| class.lookup == name || self.is_unchanged(class, name)).map(|class| class.info);
        }
        let mut parts = name.split('.');
        let first = parts.next()?;
        let scoped = cx.scoped(first);
        if scoped.contains('@') || self.is_local(cx, first) {
            return None;
        }
        let class = self.classes.iter().find(|class| class.lookup == scoped || self.is_unchanged(class, scoped))?.info;
        parts.try_fold(class, |class, part| self.member_class(class, part))
    }

    /// Whether the decorators of a class return the class itself, so that its
    /// name still stands for it.
    fn is_unchanged(&self, class: &ClassData, name: &str) -> bool {
        if class.def.decorators.is_empty() || class.def.name != name {
            return false;
        }
        let variable = self.globals.iter().chain(&self.instances[0].locals).find(|variable| variable.name == name);
        variable.is_some_and(|variable| self.classes_of(variable.ty).is_some_and(|all| all[..] == [class.info]))
    }

    /// The classes that a function value can be, if it always is a class.
    pub(super) fn classes_of(&self, ty: Type) -> Option<Vec<Class>> {
        let Type::Function(functions) = ty else { return None };
        let class = |info: &&FunctionInfo| match &self.callables[info.id].key {
            functions::CallableKey::Class(name) => self.classes.iter().find(|c| c.lookup == *name).map(|c| c.info),
            _ => None,
        };
        functions.0.iter().map(class).collect()
    }

    /// Notes that two values are compared, which can also be classes, as in
    /// `type(x) is deque`.
    pub(super) fn meet(&self, a: Type, b: Type) {
        a.meet(b);
        let (Some(a), Some(b)) = (self.classes_of(a.some()), self.classes_of(b.some())) else { return };
        for (a, b) in a.iter().flat_map(|a| b.iter().map(move |b| (a, b))) {
            if copies::are_copies(&a.0.name, &b.0.name) {
                copies::meet(&a.0.name, &b.0.name);
            }
        }
    }

    /// A class defined in the body of this one, or of one it derives from.
    pub(super) fn member_class(&self, outer: Class, name: &str) -> Option<Class> {
        let class = |outer: Class| {
            let full = format!("{}.{name}", outer.0.name);
            self.classes.iter().find(|class| class.lookup == full || self.is_unchanged(class, &full))
        };
        outer.ancestors().find_map(class).map(|class| class.info)
    }

    /// The class that an expression stands for whenever it is evaluated.
    pub(super) fn class_ref(&self, cx: &Context, expr: &ast::Expr) -> Option<Class> {
        match &expr.kind {
            ast::ExprKind::Name(name) => self.class_named(cx, name).or_else(|| {
                // `cls` in a class method, which is compiled for each class.
                let source = self.functions.get(&self.instances[cx.instance].name)?;
                let is_first = source.def.params.first().is_some_and(|param| param.name == *name);
                if !is_first || source.class.is_none() || cx.scoped(name) != name || self.reassigns(source.def, name) {
                    return None;
                }
                match self.classes_of(self.instances[cx.instance].args[0])?[..] {
                    [class] => Some(class),
                    _ => None,
                }
            }),
            ast::ExprKind::Attribute { object, name } => self.member_class(self.class_ref(cx, object)?, name),
            _ => None,
        }
    }

    fn reassigns(&self, def: &ast::FunctionDef, name: &str) -> bool {
        let mut assigned = HashSet::new();
        assigned_names(&def.body, &mut assigned);
        scopes::nonlocal_names(&def.body, true, &mut assigned);
        assigned.contains(name)
    }

    /// The class and its subclasses.
    pub(super) fn family(&self, class: Class) -> Vec<Class> {
        self.classes.iter().map(|c| c.info).filter(|c| c.is_a(class)).collect()
    }

    /// The class that defines the method that objects of `class` have.
    pub(super) fn find_method(&self, class: Class, name: &str) -> Option<Class> {
        class.ancestors().find(|class| self.classes[class.0.id].methods.contains_key(name))
    }

    pub(super) fn find_member(&self, class: Class, name: &str) -> Option<(Class, Member)> {
        let owner = self.find_method(class, name)?;
        Some((owner, self.classes[owner.0.id].methods[name].clone()))
    }

    /// The definitions of a method in a class and its subclasses.
    pub(super) fn methods_named<'s>(&'s self, class: Class, name: &'s str) -> impl Iterator<Item = &'s ast::FunctionDef> {
        let members = self.family(class).into_iter().filter_map(move |class| self.find_member(class, name));
        members.map(move |(_, member)| self.functions[&member.key].def)
    }

    /// Whether objects of a class, or of subclasses, have a method.
    pub(super) fn has_method(&self, class: Class, name: &str) -> bool {
        self.family(class).into_iter().any(|class| self.find_method(class, name).is_some())
    }

    /// Whether objects of exactly this class can have an attribute.
    pub(super) fn has_own(&self, class: Class, name: &str) -> bool {
        class.field(name).is_some()
            || self.find_variable(class, name).is_some()
            || self.find_method(class, name).is_some()
            || self.find_method(class, "__getattr__").is_some()
            || self.member_class(class, name).is_some()
            || class.0.is_exception && self.has_exception_attribute(class, name)
    }

    pub(super) fn is_property(&self, class: Class, name: &str) -> bool {
        let is = |class| self.find_member(class, name).is_some_and(|(_, member)| member.kind == Kind::Property);
        self.family(class).into_iter().any(is)
    }

    /// Makes sure that objects of a class, or of subclasses, have a method.
    pub(super) fn method_of(&self, class: Class, name: &str, pos: Pos) -> Result<()> {
        if self.has_method(class, name) {
            return Ok(());
        }
        let what = if self.has_field(class, name) {
            format!("'{name}' is an attribute of '{}', not a method", class.0.name)
        } else {
            format!("'{}' has no method '{name}'", class.0.name)
        };
        err(pos, what)
    }

    /// Whether objects of a class, or of subclasses, have an attribute.
    pub(super) fn has_field(&self, class: Class, name: &str) -> bool {
        self.family(class).into_iter().any(|class| class.field(name).is_some())
    }

    /// Whether an attribute exists that is neither a method nor in the objects.
    pub(super) fn has_attribute(&self, class: Class, name: &str) -> bool {
        let has = |class| self.find_variable(class, name).is_some() || self.member_class(class, name).is_some();
        name == "__class__" || self.is_property(class, name) || self.family(class).into_iter().any(has)
    }

    /// The name of the class variable that objects of `class` see.
    pub(super) fn find_variable(&self, class: Class, name: &str) -> Option<String> {
        let owner = class.ancestors().find(|class| self.classes[class.0.id].variables.contains(name))?;
        Some(format!("{}.{name}", owner.0.name))
    }

    /// Resolves the target `Class.name`. `None` if `object` is not a class.
    pub(super) fn class_variable(&mut self, cx: &Context, object: &ast::Expr, name: &str) -> Result<Option<String>> {
        let Some(class) = self.class_ref(cx, object) else { return Ok(None) };
        if self.is_enum(class) && !name.starts_with('_') {
            return err(object.pos, format!("AttributeError: cannot reassign member '{name}'"));
        }
        match self.find_variable(class, name) {
            Some(variable) if self.classes[class.0.id].variables.contains(name) => Ok(Some(variable)),
            _ => {
                let data = &self.classes[class.0.id];
                let class = class.0.name.clone();
                if data.pos.in_library() || data.pos.line == 0 || self.find_member(data.info, name).is_some() || self.member_class(data.info, name).is_some() {
                    return err(object.pos, format!("'{class}' has no class variable '{name}'; assign it in the class body first"));
                }
                // The analysis starts again with this variable.
                self.extra.insert((class, format!("{LATE}{name}")));
                err(object.pos, "more class variables were found")
            }
        }
    }

    /// Whether a class variable only exists once something assigns it, outside of the
    /// body of its class.
    pub(super) fn is_late(&self, variable: &str) -> bool {
        variable.rsplit_once('.').is_some_and(|(class, name)| self.extra.contains(&(class.to_string(), format!("{LATE}{name}"))))
    }

    /// Reads the class variable that objects of a class see. Until something assigns the
    /// one of a class, that is the one of a class it derives from.
    fn load_variable(&mut self, cx: &mut Context, class: Class, name: &str, pos: Pos) -> Result<Expr> {
        let variable = self.find_variable(class, name).expect("checked by the caller");
        let mut value = self.load(cx, &variable, pos)?;
        if !self.is_late(&variable) || !matches!(value.kind, ExprKind::Load { checked: true, .. }) {
            return Ok(value);
        }
        let owner = class.ancestors().find(|class| self.classes[class.0.id].variables.contains(name)).expect("just found");
        let next = class.ancestors().skip_while(|class| *class != owner).skip(1).find(|class| self.classes[class.0.id].variables.contains(name));
        let mut otherwise = match next {
            Some(next) => self.load_variable(cx, next, name, pos)?,
            None => {
                let text = format!("AttributeError: type object '{}' has no attribute '{name}'", last_part(&plain(&class.0.name)));
                Expr { kind: ExprKind::Fail(text), ty: value.ty, pos }
            }
        };
        let ty = self.same_type(cx, &mut value, &mut otherwise, pos)?;
        let class = self.builtin_class("NameError").0.id;
        Ok(Expr { kind: ExprKind::Catch { value: Box::new(value), class, otherwise: Box::new(otherwise) }, ty, pos })
    }

    // ---- Class bodies ----

    /// Types the body of a class, in order.
    pub(super) fn class_body(&mut self, cx: &mut Context, def: &ast::ClassDef, pos: Pos, out: &mut Vec<Stmt>) -> Result<()> {
        let id = self.classes.iter().position(|c| c.pos == pos && c.def.name == def.name).expect("all were collected");
        let mut decorators = Vec::new();
        for decorator in &def.decorators {
            decorators.push(self.expr(cx, decorator)?);
        }
        // The names of a class around this one are not visible here.
        let scopes = std::mem::take(&mut cx.scopes);
        for stmt in &def.body {
            match &stmt.kind {
                ast::StmtKind::FunctionDef(method) => {
                    let (key, _, others) = method_parts(&def.name, method)?;
                    if others.is_empty() {
                        self.defaults(cx, &key, method, out)?;
                    } else {
                        let mut value = self.decorated(cx, others, &scopes::nested_key(&method.name, stmt.pos), stmt.pos)?;
                        let var = self.assign_value(cx, &decorated_name(&key), &mut value, stmt.pos)?;
                        out.push(Stmt::Assign { var, value });
                    }
                    // What follows can use the plain name.
                    cx.defined.insert(key.clone());
                    cx.scopes.push((method.name.clone(), key));
                }
                ast::StmtKind::ClassDef(inner) => {
                    self.class_body(cx, inner, stmt.pos, out)?;
                    cx.scopes.push((last_part(&inner.name).to_string(), inner.name.clone()));
                }
                ast::StmtKind::If { condition: ast::Expr { kind: ast::ExprKind::Str(mark), .. }, .. } if mark == special::AFTER || mark == special::MADE => {}
                ast::StmtKind::Assign { name, .. } if name == "__hash__" || self.classes[id].methods.contains_key(name) => {}
                ast::StmtKind::Assign { name, annotation, value } => {
                    let mut value = self.expr(cx, value)?;
                    self.declare(cx, annotation.as_ref(), &mut value);
                    let variable = format!("{}.{name}", def.name);
                    out.push(Stmt::Assign { var: self.assign_value(cx, &variable, &mut value, stmt.pos)?, value });
                    cx.scopes.push((name.clone(), variable));
                }
                _ => {
                    let mut names = HashSet::new();
                    assigned_names(std::slice::from_ref(stmt), &mut names);
                    cx.scopes.extend(names.into_iter().map(|name| (name.clone(), format!("{}.{name}", def.name))));
                    out.extend(self.block(cx, std::slice::from_ref(stmt))?);
                }
            }
        }
        cx.scopes = scopes;
        cx.defined.extend([def.name.clone(), self.classes[id].lookup.clone()]);
        for stmt in &def.body {
            match &stmt.kind {
                ast::StmtKind::If { condition: ast::Expr { kind: ast::ExprKind::Str(mark), .. }, body, .. } if mark == special::AFTER => {
                    out.extend(self.block(cx, body)?);
                }
                _ => {}
            }
        }
        let info = self.classes[id].info;
        let hook = info.ancestors().skip(1).find_map(|class| self.classes[class.0.id].methods.get("__init_subclass__").cloned());
        if let Some(member) = hook {
            let given = self.given(cx, &[], &def.options)?;
            let call = self.call_directly(cx, &member.key, Some(info), given, pos)?;
            out.push(Stmt::Expr(call));
        } else if let Some((_, option)) = def.options.first() {
            return err(option.pos, format!("TypeError: {}.__init_subclass__() takes no keyword arguments", last_part(&plain(&def.name))));
        }
        for stmt in &def.body {
            match &stmt.kind {
                ast::StmtKind::If { condition: ast::Expr { kind: ast::ExprKind::Str(mark), .. }, body, .. } if mark == special::MADE => {
                    out.extend(self.block(cx, body)?);
                }
                _ => {}
            }
        }
        if !decorators.is_empty() {
            let mut value = self.class_value(cx, self.classes[id].info, pos)?;
            for decorator in decorators.into_iter().rev() {
                let at = decorator.pos;
                value = self.call_value(cx, decorator, Given::plain(vec![value]), at)?;
            }
            out.push(Stmt::Assign { var: self.assign_value(cx, &def.name, &mut value, pos)?, value });
        }
        Ok(())
    }

    // ---- Attributes ----

    /// Whether an expression is the unchanged `self` of a method.
    fn is_receiver(&self, cx: &Context, object: &Expr) -> bool {
        let ExprKind::Load { var: VarRef::Local(0), .. } = object.kind else { return false };
        let source = self.functions.get(&self.instances[cx.instance].name);
        source.is_some_and(|source| source.bound && !self.reassigns(source.def, &source.def.params[0].name))
    }

    /// Makes sure at run time that an object is not None.
    pub(super) fn not_none(&self, cx: &Context, object: Expr, name: &str) -> Expr {
        if self.is_receiver(cx, &object) || matches!(object.kind, ExprKind::New { .. }) {
            return object;
        }
        let (ty, pos) = (object.ty, object.pos);
        Expr { kind: ExprKind::Require { object: Box::new(object), name: name.to_string(), classes: None }, ty, pos }
    }

    /// Evaluates an object of which `value` does not need anything.
    fn after(&mut self, cx: &mut Context, mut object: Expr, value: Expr, pos: Pos) -> Result<Expr> {
        if let ExprKind::Load { checked: false, .. } = object.kind {
            return Ok(value);
        }
        let var = self.assign_value(cx, &format!("object@{}:{}", pos.line, pos.col), &mut object, pos)?;
        let ty = value.ty;
        Ok(Expr { kind: ExprKind::Let { var, value: Box::new(object), body: Box::new(value) }, ty, pos })
    }

    /// If only some subclasses have an attribute, using it on an object that may
    /// be of another class is fine as long as the object has it at run time.
    fn narrow(&mut self, object: Expr, class: Class, name: &str) -> Result<(Expr, Class)> {
        if class.field(name).is_some() || self.find_variable(class, name).is_some() {
            return Ok((object, class));
        }
        let having: Vec<Class> = self.family(class).into_iter().filter(|c| c.field(name).is_some()).collect();
        let Some(first) = having.first() else { return Ok((object, class)) };
        let id = first.field(name).unwrap().id;
        if having.iter().any(|c| c.field(name).unwrap().id != id || !c.is_a(*first)) {
            let base = &self.classes[class.0.id];
            if !base.pos.in_library() && base.pos.line != 0 {
                // The analysis starts again, and the class gets a place for it.
                self.extra.insert((class.0.name.clone(), name.into()));
            }
            let message = format!("several subclasses of '{}' have an attribute '{name}'; assign it in '{}' too", class.0.name, class.0.name);
            return err(object.pos, message);
        }
        let (pos, ty) = (object.pos, Type::Class(*first));
        let classes = Some(having.iter().map(|c| c.0.id).collect());
        Ok((Expr { kind: ExprKind::Require { object: Box::new(object), name: name.to_string(), classes }, ty, pos }, *first))
    }

    /// Whether reading an attribute calls `__getattribute__`.
    pub(super) fn asks_reading(&self, class: Class, name: &str) -> bool {
        self.has_method(class, "__getattribute__") && self.has_method(class, &format!("{}{name}", special::GET))
    }

    /// Types `object.name`.
    pub(super) fn attribute(&mut self, cx: &mut Context, object: &ast::Expr, name: &str, pos: Pos) -> Result<Expr> {
        if self.is_super(object) {
            return self.super_attribute(cx, name, pos);
        }
        if let Some(class) = self.class_ref(cx, object) {
            if cx.instance == 0 && !cx.defined.contains(&class.0.name) && self.classes[class.0.id].pos.line != 0 && !self.is_enum(class) {
                return err(object.pos, format!("'{}' is used before it is defined", class.0.name));
            }
            if let ("__members__", Some((_, member))) = (name, self.find_member(class, made_classes::DICT)) {
                return self.call_directly(cx, &member.key, None, Some(Given::plain(Vec::new())), pos);
            }
            return self.class_attribute(cx, class, name, pos);
        }
        let object = self.expr(cx, object)?;
        self.attribute_of(cx, object, name, pos)
    }

    /// Types `Class.name`.
    fn class_attribute(&mut self, cx: &mut Context, class: Class, name: &str, pos: Pos) -> Result<Expr> {
        if let Some(inner) = self.member_class(class, name) {
            return self.class_value(cx, inner, pos);
        }
        if self.find_variable(class, name).is_some() {
            return self.load_variable(cx, class, name, pos);
        }
        if let Some((_, member)) = self.find_member(class, &format!("{}{name}", special::CLASS_GET)) {
            return self.call_directly(cx, &member.key, Some(class), Some(Given::plain(Vec::new())), pos);
        }
        match self.find_member(class, name) {
            Some((_, member)) if member.kind == Kind::Static => self.function_value(cx, &member.key, pos),
            Some((_, member)) if member.kind == Kind::Property => {
                err(pos, format!("'{name}' is a property, which only objects of '{}' have", class.0.name))
            }
            Some((owner, _)) => Ok(self.method_value(class, owner, name, pos)),
            None if matches!(name, "__name__" | "__qualname__") => {
                let full = plain(&class.0.name);
                let text = if name == "__name__" { last_part(&full) } else { &full };
                Ok(Expr { kind: ExprKind::Str(text.trim_start_matches('@').into()), ty: Type::Str, pos })
            }
            None if matches!(name, "__doc__" | "__module__") => {
                let data = &self.classes[class.0.id];
                let text = if name == "__doc__" { functions::doc(&data.def.body) } else { Some(functions::module_of(&class.0.name, data.pos)) };
                Ok(match text {
                    Some(text) => Expr { kind: ExprKind::Str(text), ty: Type::Str, pos },
                    None => Expr { kind: ExprKind::None, ty: Type::None, pos },
                })
            }
            // Code that follows can show that something assigns it.
            None if !self.strict && self.assigned_attributes.contains(name) => Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos }),
            None => err(pos, format!("class '{}' has no variable '{name}'", class.0.name)),
        }
    }

    /// The class of an object as a value.
    pub(super) fn class_of_object(&mut self, cx: &mut Context, mut object: Expr, pos: Pos) -> Result<Expr> {
        self.soften(&mut object);
        if object.ty.is_mixed() && object.ty.members().iter().all(|ty| matches!(ty, Type::Class(_))) {
            self.some_object(&mut object, "__class__");
            let split = self.split(cx.instance, vec![object], pos, &|_, _| Some("TypeError: the type of None cannot be used here".into()), &mut |s, mut values| {
                s.class_of_object(cx, values.remove(0), pos)
            })?;
            return self.unsplit(cx, split);
        }
        let class = match object.ty {
            Type::Class(class) => class,
            Type::Unknown => return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos }),
            _ => return self.builtin_type_of(cx, object, pos),
        };
        let mut found = self.family(class);
        found.retain(|class| self.classes[class.0.id].created);
        if found.is_empty() {
            found.push(class);
        }
        let choices = found.into_iter().map(|class| (vec![class.0.id], class)).collect();
        self.class_by_object(cx, object, choices, "__class__", pos)
    }

    /// The class that belongs to the class of an object, given by number.
    pub(super) fn class_by_object(
        &mut self,
        cx: &mut Context,
        object: Expr,
        mut choices: Vec<(Vec<usize>, Class)>,
        attribute: &str,
        pos: Pos,
    ) -> Result<Expr> {
        let (_, last) = choices.pop().expect("there is at least one class");
        let name = format!("object@{}:{}", pos.line, pos.col);
        let mut object = self.not_none(cx, object, attribute);
        let var = self.assign_value(cx, &name, &mut object, pos)?;
        let mut value = self.class_value(cx, last, pos)?;
        for (classes, class) in choices.into_iter().rev() {
            let loaded = Box::new(self.load(cx, &name, pos)?);
            let kind = ExprKind::IsInstance { object: loaded, classes, otherwise: false };
            let condition = Box::new(Expr { kind, ty: Type::Bool, pos });
            let then_value = Box::new(self.class_value(cx, class, pos)?);
            let ty = value.ty.merge(then_value.ty).expect("functions can be merged");
            let kind = ExprKind::Conditional { condition, then_value, else_value: Box::new(value) };
            value = Expr { kind, ty, pos };
        }
        let ty = value.ty;
        Ok(Expr { kind: ExprKind::Let { var, value: Box::new(object), body: Box::new(value) }, ty, pos })
    }

    pub(super) fn attribute_of(&mut self, cx: &mut Context, mut object: Expr, name: &str, pos: Pos) -> Result<Expr> {
        self.some_object(&mut object, name);
        if object.ty.is_mixed() {
            return self.mixed_attribute(cx, object, name, pos);
        }
        let class = match object.ty {
            Type::Class(class) => class,
            Type::Function(_) if name == "__name__" && !self.has_own_attribute(object.ty, name) => {
                return Ok(Expr { kind: ExprKind::FunctionName(Box::new(object)), ty: Type::Str, pos });
            }
            Type::Function(_) if self.classes_of(object.ty).is_some() => {
                return self.call_member(cx, object, name, None, pos);
            }
            Type::Function(_) => return self.function_attribute(cx, object, name, None, pos),
            Type::List(_) | Type::Dict(..) | Type::Set(_) | Type::Frozen(_) | Type::Str | Type::Task(_) => return self.bound_method(cx, object, name, pos),
            Type::Unknown => return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos }),
            Type::Complex if name == "real" || name == "imag" => {
                return Ok(Self::complex_part(object, (name == "imag") as i64));
            }
            Type::Int | Type::Big | Type::Bool | Type::Float if matches!(name, "real" | "imag" | "numerator" | "denominator") => {
                return self.number_attribute(cx, object, name, pos);
            }
            Type::Iterator(_) if name.starts_with("gi_") || name == "__name__" || name == "__qualname__" => {
                return self.generator_attribute(object, name, pos);
            }
            Type::None => return err(pos, format!("this is always None, which has no attribute '{name}'")),
            // `sum` starts with the integer 0, which the method often tells apart by its value.
            ty @ (Type::Int | Type::Big | Type::Bool) if self.instances[cx.instance].name.ends_with(".__radd__") => {
                let message = format!("AttributeError: '{}' object has no attribute '{name}'", ty.python_name());
                // The other operand usually has the same attribute as `self`.
                let like = match self.instances[cx.instance].args.first() {
                    Some(&own @ Type::Class(_)) => {
                        let own = Expr { kind: ExprKind::None, ty: own, pos };
                        self.attribute_of(cx, own, name, pos).map_or(Type::Unknown, |value| value.ty)
                    }
                    _ => Type::Unknown,
                };
                return Ok(Expr { kind: ExprKind::Fail(message), ty: like, pos });
            }
            ty => return err(pos, format!("{ty} has no attribute '{name}'")),
        };
        if name == "__class__" {
            return self.class_of_object(cx, object, pos);
        }
        if self.asks_reading(class, name) {
            return self.invoke(cx, object, &format!("{}{name}", special::GET), Given::plain(Vec::new()), 0, pos);
        }
        let raw = name.strip_prefix(special::RAW_GET);
        let name = raw.unwrap_or(name);
        if raw.is_some() {
            let known = |class: Class| self.has_attribute(class, name) || self.has_field(class, name) || self.has_method(class, name);
            if !self.has_method(class, "__getattr__") && !self.family(class).into_iter().any(known) {
                let message = format!("AttributeError: '{}' object has no attribute '{name}'", last_part(&plain(&class.0.name)));
                return Ok(Expr { kind: ExprKind::Fail(message), ty: Type::Unknown, pos });
            }
        }
        if self.is_property(class, name) {
            return self.dispatch(cx, object, name, Role::Getter, Given::plain(Vec::new()), 0, pos);
        }
        if self.member_class(class, name).is_some() {
            // A subclass can have another class with this name.
            let mut choices: Vec<(Vec<usize>, Class)> = Vec::new();
            for class in self.family(class) {
                let Some(inner) = self.member_class(class, name) else { continue };
                match choices.iter_mut().find(|(_, known)| *known == inner) {
                    Some((classes, _)) => classes.push(class.0.id),
                    None => choices.push((vec![class.0.id], inner)),
                }
            }
            if choices.len() > 1 {
                return self.class_by_object(cx, object, choices, name, pos);
            }
            let value = self.class_value(cx, choices[0].1, pos)?;
            return self.after(cx, object, value, pos);
        }
        let mut given = Some(object);
        if let Some(value) = self.exception_attribute(cx, &mut given, class, name, pos)? {
            return Ok(value);
        }
        let object = given.expect("only taken for a result");
        let (object, class) = self.narrow(object, class, name)?;
        let field = class.field(name);
        let mut ty = Type::Unknown;
        let mut found = Vec::new();
        if let Some(field) = field {
            ty = self.fields[field.id].ty;
        }
        if field.map_or(true, |field| self.fields[field.id].checked) {
            // Objects of each class see their own class variable.
            let mut variables: Vec<(String, Vec<usize>)> = Vec::new();
            for class in self.family(class) {
                let Some(variable) = self.find_variable(class, name) else { continue };
                match variables.iter_mut().find(|(known, _)| *known == variable) {
                    Some((_, classes)) => classes.push(class.0.id),
                    None => variables.push((variable, vec![class.0.id])),
                }
            }
            for (variable, classes) in variables {
                let owner = self.classes[classes[0]].info;
                let value = self.load_variable(cx, owner, name, pos)?;
                let Some(merged) = ty.mix(value.ty) else {
                    return err(pos, format!("the attribute '{name}' is {ty}, but '{variable}' is {}", value.ty));
                };
                ty = merged;
                found.push((classes, value));
            }
        }
        if field.is_none() && found.is_empty() {
            if self.has_method(class, name) {
                let object = self.not_none(cx, object, name);
                return self.bound_method(cx, object, name, pos);
            }
            if self.has_method(class, "__getattr__") {
                let text = Expr { kind: ExprKind::Str(name.into()), ty: Type::Str, pos };
                return self.invoke(cx, object, "__getattr__", Given::plain(vec![text]), 0, pos);
            }
            if !self.strict && self.assigned_attributes.contains(name) {
                // Code that follows can show that the objects have it.
                return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
            }
            return err(pos, format!("'{}' has no attribute '{name}', and nothing assigns it", class.0.name));
        }
        if self.strict && ty == Type::Unknown {
            let having = |c: &ClassData| field.map_or(c.info.is_a(class), |field| c.info.0.fields.iter().any(|(_, id)| *id == field.id));
            let created = self.classes.iter().any(|class| class.created && having(class));
            let reason = if created { "nothing assigns it" } else { "no object that has it is ever created" };
            return err(pos, format!("cannot infer the type of the attribute '{name}', because {reason}"));
        }
        let object = Box::new(self.not_none(cx, object, name));
        let mut result = Expr { ty, pos, kind: ExprKind::Attribute { object, name: name.to_string(), field, defaults: found } };
        if let ExprKind::Attribute { defaults, .. } = &mut result.kind {
            defaults.iter_mut().for_each(|(_, value)| self.refine(cx, value, ty));
        }
        Ok(result)
    }

    pub(super) fn assign_field(&mut self, id: usize, name: &str, ty: Type, pos: Pos) -> Result<()> {
        let field = &mut self.fields[id];
        let Some(merged) = field.ty.mix(ty) else {
            return err(pos, format!("cannot assign {ty} to the attribute '{name}', which is {}", field.ty));
        };
        self.changed |= merged != field.ty;
        field.ty = merged;
        Ok(())
    }

    /// Types `object.name = value` for a property. Gives the value back if
    /// `name` is something else.
    pub(super) fn set_property(
        &mut self,
        cx: &Context,
        object: Expr,
        name: &str,
        value: Expr,
        pos: Pos,
    ) -> Result<std::result::Result<Expr, (Expr, Expr)>> {
        match object.ty {
            Type::Class(class) if self.is_property(class, name) => {
                self.dispatch(cx, object, name, Role::Setter, Given::plain(vec![value]), 1, pos).map(Ok)
            }
            Type::Function(_) if self.classes_of(object.ty).is_none() => {
                self.function_attribute(cx, object, name, Some(value), pos).map(Ok)
            }
            Type::Class(class) if class.0.is_exception && name == "__traceback__" && class.field(name).is_none() => {
                let function = format!("_with_traceback{MODULE_MARK}_builtins");
                self.call_directly(cx, &function, None, Some(Given::plain(vec![object, value])), pos).map(Ok)
            }
            Type::Class(class) if self.keeps_attributes(class, name) => {
                let name = Expr { kind: ExprKind::Str(name.into()), ty: Type::Str, pos };
                self.invoke(cx, object, SET_ATTRIBUTE, Given::plain(vec![name, value]), 0, pos).map(Ok)
            }
            _ => Ok(Err((object, value))),
        }
    }

    /// Whether `__setattr__` or `__delattr__` decides what happens to an attribute. `start`
    /// says which of them.
    pub(super) fn asks_method(&self, object: &Expr, start: &str) -> bool {
        let name = if start == special::SET { "__setattr__" } else { "__delattr__" };
        matches!(object.ty, Type::Class(class) if self.has_method(class, name))
    }

    /// Types `object.name = value` if the class has `__setattr__`. Gives the value back if
    /// it does not, or if that is not to be asked.
    pub(super) fn ask_setattr(&mut self, cx: &Context, object: &Expr, name: &str, value: Expr, is_raw: bool, pos: Pos) -> Result<std::result::Result<Expr, Expr>> {
        if is_raw || !self.asks_method(object, special::SET) {
            return Ok(Err(value));
        }
        self.ask_method(cx, object, special::SET, name, vec![value], pos).map(Ok)
    }

    /// Calls the version of `__setattr__` or `__delattr__` for one attribute.
    pub(super) fn ask_method(&mut self, cx: &Context, object: &Expr, start: &str, name: &str, mut given: Vec<Expr>, pos: Pos) -> Result<Expr> {
        let Type::Class(class) = object.ty else { unreachable!("checked by the caller") };
        let first = given.len();
        let (object, copy) = (mixed::again(object), format!("{start}{name}"));
        let Some(object) = object else { return err(pos, "keep the object in a variable first, because its class has '__setattr__' or '__delattr__'") };
        if self.has_method(class, &copy) {
            return self.invoke(cx, object, &copy, Given::plain(given), first, pos);
        }
        given.insert(0, Expr { kind: ExprKind::Str(name.into()), ty: Type::Str, pos });
        self.invoke(cx, object, if start == special::SET { "__setattr__" } else { "__delattr__" }, Given::plain(given), first + 1, pos)
    }

    /// Types `del object.name` for a property.
    pub(super) fn delete_property(&mut self, cx: &Context, object: Expr, name: &str, pos: Pos) -> Result<Expr> {
        if let Type::Function(_) = object.ty {
            return self.delete_attribute(cx, object, name, pos);
        }
        self.dispatch(cx, object, name, Role::Deleter, Given::plain(Vec::new()), 0, pos)
    }

    /// Whether `object.name` is a property, or an attribute of a function, which
    /// works in the same way.
    pub(super) fn is_property_of(&self, object: &Expr, name: &str) -> bool {
        matches!(object.ty, Type::Function(_)) && self.classes_of(object.ty).is_none()
            || matches!(object.ty, Type::Class(class) if self.is_property(class, name) || self.keeps_attributes(class, name)
                || class.0.is_exception && name == "__traceback__" && class.field(name).is_none())
    }

    /// Whether assigning the attribute calls a method, because only the running program
    /// knows the attributes, as in a namespace of `argparse`.
    fn keeps_attributes(&self, class: Class, name: &str) -> bool {
        class.field(name).is_none()
            && !self.has_method(class, name)
            && self.find_member(class, SET_ATTRIBUTE).is_some_and(|(owner, _)| self.classes[owner.0.id].pos.in_library())
    }

    /// Types the target `object.name`, which gets a value of type `ty`. No field
    /// is returned while the type of the object is unknown.
    pub(super) fn attribute_target(
        &mut self,
        cx: &mut Context,
        mut object: Expr,
        name: &str,
        ty: Type,
        pos: Pos,
    ) -> Result<(Expr, Option<Field>)> {
        self.soften(&mut object);
        let class = match object.ty {
            Type::Class(class) => class,
            Type::Unknown => return Ok((object, None)),
            Type::None => return err(pos, format!("this is always None, which has no attribute '{name}'")),
            ty => return err(pos, format!("{ty} has no attribute '{name}'")),
        };
        if let Some(field) = self.exception_target(class, name, ty, pos)? {
            return Ok((self.not_none(cx, object, name), Some(field)));
        }
        let (object, class) = self.narrow(object, class, name)?;
        if class.0.is_named_tuple && self.tuple_fields(class).iter().any(|field| field == name) {
            let owner = self.find_member(class, TUPLE).expect("checked").1.key.replace(TUPLE, "__init__");
            if self.instances[cx.instance].name != owner {
                return err(pos, format!("can't set attribute '{name}' of a named tuple; '_replace({name}=...)' returns a changed one"));
            }
        }
        if class.0.is_named_tuple && class.field(name).is_none() {
            return err(pos, format!("'{}' has no attribute '{name}', and a named tuple cannot get new ones", class.0.name));
        }
        if (name == "name" || name == "value") && self.is_enum(class) && self.classes[class.0.id].pos != object.pos {
            return err(pos, format!("AttributeError: <enum 'Enum'> cannot set attribute '{name}'"));
        }
        let object = if self.is_frozen(&object) { self.refuse_change(cx, object, name, pos)? } else { object };
        let Some(field) = class.field(name) else {
            let library = self.classes[class.0.id].pos.in_library() || self.classes[class.0.id].pos.line == 0;
            if library || self.has_method(class, name) {
                return err(pos, format!("cannot assign the attribute '{name}' of '{}'", class.0.name));
            }
            self.extra.insert((class.0.name.clone(), name.into()));
            return Ok((object, None));
        };
        self.assign_field(field.id, name, ty, pos)?;
        Ok((self.not_none(cx, object, name), Some(field)))
    }

    /// Makes sure that `target` can be changed with `+=` and the like.
    pub(super) fn updatable(&self, target: &Expr, name: &str) -> Result<()> {
        if self.strict && !matches!(target.kind, ExprKind::Attribute { field: Some(_), .. }) {
            return err(target.pos, format!("'{name}' is a class variable; change it with 'Class.{name}'"));
        }
        Ok(())
    }

    // ---- Calls ----

    /// Types `object.name(...)`. Of the object and the arguments, in that order,
    /// the one at `first` is evaluated before the others.
    pub(super) fn invoke(&mut self, cx: &Context, object: Expr, name: &str, given: Given, first: usize, pos: Pos) -> Result<Expr> {
        self.dispatch(cx, object, name, Role::Method, given, first, pos)
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch(
        &mut self,
        cx: &Context,
        object: Expr,
        name: &str,
        role: Role,
        given: Given,
        first: usize,
        pos: Pos,
    ) -> Result<Expr> {
        let Type::Class(class) = object.ty else { unreachable!("checked by the caller") };
        self.method_of(class, name, pos)?;
        let (choices, complete) = self.choices(class, name, role, None, pos)?;
        let given = given.with_object(self.not_none(cx, object, name), first);
        self.call_targets(cx, name, choices, complete, given, pos)
    }

    /// The functions that a call for an object of `class` can end up at, and
    /// whether all such objects have one. With `after`, only considers classes
    /// that follow this one in the order of the search.
    fn choices(&self, class: Class, name: &str, role: Role, after: Option<Class>, pos: Pos) -> Result<(Vec<Choice>, bool)> {
        let mut choices: Vec<Choice> = Vec::new();
        let mut complete = true;
        // A class whose property has no function for this.
        let mut lacking = None;
        let mut family = self.family(class);
        family.retain(|class| self.classes[class.0.id].created);
        // If nothing creates such objects (yet), the call never runs.
        let unused = family.is_empty();
        if unused {
            family = self.family(class);
            family.retain(|class| self.find_method(*class, name).is_some());
            family.truncate(1);
        }
        for class in family {
            let skipped = after.map_or(0, |after| class.ancestors().position(|c| c == after).map_or(0, |at| at + 1));
            let owner = class.ancestors().skip(skipped).find(|c| self.classes[c.0.id].methods.contains_key(name));
            let (key, first) = match owner {
                Some(owner) => {
                    let member = &self.classes[owner.0.id].methods[name];
                    let key = match role {
                        Role::Setter => member.setter.clone(),
                        Role::Deleter => member.deleter.clone(),
                        _ => Some(member.key.clone()),
                    };
                    let Some(key) = key else {
                        lacking = Some(owner);
                        complete = false;
                        continue;
                    };
                    let first = match member.kind {
                        Kind::Static => First::Nothing,
                        Kind::Class => First::Class(class),
                        _ => First::Object(owner),
                    };
                    (key, first)
                }
                None if after.is_some() && name == "__init__" => (OBJECT_INIT.to_string(), First::Object(after.unwrap())),
                None => {
                    complete = false;
                    continue;
                }
            };
            let id = class.0.id;
            match choices.iter_mut().find(|choice| choice.key == key && choice.first == first) {
                Some(choice) => choice.classes.push(id),
                None => choices.push(Choice { key, first, classes: vec![id] }),
            }
        }
        if let (Some(owner), true) = (lacking, choices.is_empty()) {
            let owner = &owner.0.name;
            let (change, function) = if role == Role::Setter { ("assigned", "setter") } else { ("deleted", "deleter") };
            return err(pos, format!("the property '{name}' of '{owner}' cannot be {change}, because it has no {function}"));
        }
        if unused {
            choices.iter_mut().for_each(|choice| choice.classes.clear());
        }
        Ok((choices, complete))
    }

    fn call_targets(
        &mut self,
        cx: &Context,
        name: &str,
        choices: Vec<Choice>,
        mut complete: bool,
        mut given: Given,
        pos: Pos,
    ) -> Result<Expr> {
        let mut name = name.to_string();
        // With several base classes, `super()` means different classes for
        // different objects. Those that a call does not fit may never get here.
        let is_uncertain = choices.len() > 1 && self.is_diamond_call(cx, &choices);
        let mut ty = Type::Unknown;
        let mut targets = Vec::new();
        let mut returns = false;
        let object = given.positional[0];
        let mut accepted = Vec::new();
        for Choice { key, first, classes } in choices {
            let mut passed = if let First::Object(_) = first {
                let count = given.values.len();
                match self.match_arguments(cx, &key, &mut given, 0, pos) {
                    Err(_) if is_uncertain => {
                        given.values.truncate(count);
                        complete = false;
                        name = format!("TypeError: {}() does not accept these arguments", label(&key));
                        continue;
                    }
                    passed => passed?,
                }
            } else {
                given.positional.remove(0);
                let passed = self.match_arguments(cx, &key, &mut given, (first != First::Nothing) as usize, pos);
                given.positional.insert(0, object);
                passed?
            };
            if let First::Class(class) = first {
                let at = passed.iter().take_while(|passed| matches!(passed, Passed::Check(_))).count();
                passed.insert(at, Passed::Default(self.class_value(cx, class, pos)?));
            }
            let mut types = self.passed_types(&passed, &given.values)?;
            if let First::Object(owner) = first {
                types[0] = Type::Class(owner);
            }
            let keywords = self.passed_keywords(&key, &passed);
            let Some(function) = self.specialize_in(&key, None, types.clone(), keywords, pos)? else { continue };
            self.pass(cx, function, &mut passed, &mut given.values);
            let owner = if let First::Object(owner) = first { Some(owner) } else { None };
            accepted.push((targets.len(), key, owner, types));
            if self.instances[function].never_returns {
                targets.push((classes, Target { function, passed }));
                continue;
            }
            returns = true;
            let ret = self.instances[function].ret;
            let Some(merged) = ty.mix(ret) else {
                return err(pos, format!("the methods '{name}' of different classes return {ty} and {ret}"));
            };
            ty = merged;
            targets.push((classes, Target { function, passed }));
        }
        // A later method can need a list with more general items than an earlier one.
        for (at, key, owner, before) in accepted {
            let target = &mut targets[at].1;
            let mut types = self.passed_types(&target.passed, &given.values)?;
            if let Some(owner) = owner {
                types[0] = Type::Class(owner);
            }
            if types == before {
                continue;
            }
            let keywords = self.passed_keywords(&key, &target.passed);
            let Some(function) = self.specialize_in(&key, None, types, keywords, pos)? else { continue };
            self.pass(cx, function, &mut target.passed, &mut given.values);
            target.function = function;
            if !self.instances[function].never_returns {
                ty = ty.mix(self.instances[function].ret).unwrap_or(ty);
            }
        }
        if !returns && !targets.is_empty() {
            // Those that the runtime can call have another type than None.
            let mut all = targets.iter().map(|(_, target): &(_, Target)| self.instances[target.function].ret);
            let first = all.next().expect("there is one");
            ty = if all.all(|ret| ret == first) { first } else { Type::None };
        }
        if self.strict && ty == Type::Unknown {
            return err(pos, format!("cannot infer what the method '{name}' returns"));
        }
        if ty.is_heap() && !ty.is_nullable() {
            // All methods must agree on what is in containers.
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
        let kind = ExprKind::Invoke { name, targets, complete, args: given.values, object };
        Ok(Expr { kind, ty, pos })
    }

    /// Whether an expression is a call that always ends with an exception.
    pub(super) fn never_returns(&self, call: &Expr) -> bool {
        match &call.kind {
            ExprKind::Invoke { targets, complete: true, .. } => {
                !targets.is_empty() && targets.iter().all(|(_, target)| self.instances[target.function].never_returns)
            }
            _ => false,
        }
    }

    /// Whether a call goes past the class that the calling method belongs to, in
    /// a class that others share with it.
    fn is_diamond_call(&self, cx: &Context, choices: &[Choice]) -> bool {
        let class = self.functions.get(&self.instances[cx.instance].name).and_then(|source| source.class);
        let Some(class) = class.map(|id| self.classes[id].info) else { return false };
        choices.iter().any(|choice| matches!(choice.first, First::Object(owner) if !class.is_a(owner) && !owner.is_a(class)))
    }

    /// Calls one function of a class without an object. `class` is passed as
    /// the first argument of a class method.
    pub(super) fn call_directly(&mut self, cx: &Context, key: &str, class: Option<Class>, given: Option<Given>, pos: Pos) -> Result<Expr> {
        let unknown = Expr { kind: ExprKind::None, ty: Type::Unknown, pos };
        let Some(mut given) = given else { return Ok(unknown) };
        let mut passed = self.match_arguments(cx, key, &mut given, class.is_some() as usize, pos)?;
        if let Some(class) = class {
            let at = passed.iter().take_while(|passed| matches!(passed, Passed::Check(_))).count();
            passed.insert(at, Passed::Default(self.class_value(cx, class, pos)?));
        }
        let types = self.passed_types(&passed, &given.values)?;
        let keywords = self.passed_keywords(key, &passed);
        let Some(function) = self.specialize_in(key, None, types, keywords, pos)? else { return Ok(unknown) };
        self.pass(cx, function, &mut passed, &mut given.values);
        let ty = self.instances[function].ret;
        if self.strict && ty == Type::Unknown {
            return err(pos, format!("cannot infer what '{key}' returns; does it always call itself?"));
        }
        Ok(Expr { kind: ExprKind::Call { function, args: given.values, passed }, ty, pos })
    }

    fn is_super(&self, object: &ast::Expr) -> bool {
        matches!(&object.kind, ast::ExprKind::Call { function, args, .. }
            if function == "super" && args.is_empty() && !self.functions.contains_key("super"))
    }

    /// The class that `super()` starts from, and the object or class it is for.
    fn super_receiver(&mut self, cx: &mut Context, pos: Pos) -> Result<(Class, Expr)> {
        let source = self.functions.get(&self.instances[cx.instance].name);
        let class = source.and_then(|source| Some((self.classes[source.class?].info, source.def.params.first()?.name.clone())));
        let Some((class, name)) = class else { return err(pos, "super() can only be used directly in a method") };
        let receiver = self.load(cx, &name, pos)?;
        match receiver.ty {
            Type::Class(own) if own.is_a(class) => Ok((class, receiver)),
            ty if self.classes_of(ty).is_some_and(|all| all.len() == 1 && all[0].is_a(class)) => Ok((class, receiver)),
            _ => err(pos, "super() needs a method whose first parameter is the object or class"),
        }
    }

    /// Types `super().name`.
    fn super_attribute(&mut self, cx: &mut Context, name: &str, pos: Pos) -> Result<Expr> {
        let (class, receiver) = self.super_receiver(cx, pos)?;
        let owner = class.ancestors().skip(1).find(|c| {
            let data = &self.classes[c.0.id];
            data.methods.contains_key(name) || data.variables.contains(name)
        });
        let Some(owner) = owner else {
            return err(pos, format!("no base class of '{}' has '{name}'; attributes of the object belong to 'self'", class.0.name));
        };
        if self.classes[owner.0.id].variables.contains(name) {
            return self.load(cx, &format!("{}.{name}", owner.0.name), pos);
        }
        if self.classes[owner.0.id].methods[name].kind != Kind::Property || !matches!(receiver.ty, Type::Class(_)) {
            return err(pos, format!("'super().{name}' can only be called"));
        }
        let (choices, complete) = self.choices(class, name, Role::Getter, Some(class), pos)?;
        self.call_targets(cx, name, choices, complete, Given::plain(vec![receiver]), pos)
    }

    /// Types `super().name(...)`.
    fn super_call(
        &mut self,
        cx: &mut Context,
        name: &str,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        let (class, receiver) = self.super_receiver(cx, pos)?;
        if let Some(classes) = self.classes_of(receiver.ty) {
            // In a class method.
            let at = classes[0].ancestors().position(|c| c == class).expect("checked") + 1;
            let owner = classes[0].ancestors().skip(at).find(|c| self.classes[c.0.id].methods.contains_key(name));
            if name == "__new__" {
                let member = owner.map(|owner| self.classes[owner.0.id].methods[name].clone());
                return self.new_object(cx, member, args, keywords, pos);
            }
            if let ("__init_subclass__", None) = (name, owner) {
                // That of `object` does nothing.
                let given = self.given(cx, args, keywords)?;
                let is_wrong = given.is_some_and(|given| !given.named.is_empty() || !given.positional.is_empty());
                let text = format!("TypeError: {}.__init_subclass__() takes no keyword arguments", last_part(&plain(&classes[0].0.name)));
                return Ok(Expr { kind: if is_wrong { ExprKind::Fail(text) } else { ExprKind::None }, ty: Type::None, pos });
            }
            let Some(owner) = owner else {
                return err(pos, format!("no base class of '{}' has a method '{name}'", class.0.name));
            };
            let member = self.classes[owner.0.id].methods[name].clone();
            let given = self.given(cx, args, keywords)?;
            return match member.kind {
                Kind::Static => self.call_directly(cx, &member.key, None, given, pos),
                Kind::Class => self.call_directly(cx, &member.key, Some(classes[0]), given, pos),
                _ => err(pos, format!("'{name}' needs an object, but this is a class method")),
            };
        }
        let (choices, complete) = self.choices(class, name, Role::Method, Some(class), pos)?;
        let builtin = choices.iter().filter(|choice| choice.key == OBJECT_INIT).count();
        if choices.is_empty() || choices.len() == builtin {
            if name != "__init__" {
                return err(pos, format!("no base class of '{}' has a method '{name}'", class.0.name));
            }
            if class.0.is_exception {
                let given = self.given(cx, args, keywords)?;
                return self.init_exception(cx, class, receiver, given, pos);
            }
            if args.is_empty() && keywords.is_empty() {
                return Ok(Expr { kind: ExprKind::None, ty: Type::None, pos });
            }
        }
        if builtin > 0 && class.0.is_exception {
            return err(pos, "calling the constructor of a builtin exception is not supported here, because of several base classes");
        }
        let Some(given) = self.given(cx, args, keywords)? else {
            return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
        };
        let call = self.call_targets(cx, name, choices, complete, given.with_object(receiver, 0), pos)?;
        if let ExprKind::Invoke { targets, .. } = &call.kind {
            // What the method of a base class raises for NotImplemented passes
            // through this one.
            if can_decline(name) && targets.iter().any(|(_, target)| self.instances[target.function].declines) {
                self.changed |= !self.instances[cx.instance].declines;
                self.instances[cx.instance].declines = true;
            }
        }
        Ok(call)
    }

    /// In a method that `total_ordering` adds, NotImplemented from the comparison
    /// that it calls passes through it.
    pub(super) fn pass_decline(&mut self, cx: &Context, name: &str, call: &Expr) {
        let ExprKind::Invoke { targets, .. } = &call.kind else { return };
        if !can_decline(name) || !targets.iter().any(|(_, target)| self.instances[target.function].declines) {
            return;
        }
        let around = self.functions.get(&self.instances[cx.instance].name);
        let is_added = around.is_some_and(|around| around.class.is_some_and(|class| self.classes[class].pos == around.pos));
        if is_added && !self.instances[cx.instance].declines {
            self.changed = true;
            self.instances[cx.instance].declines = true;
        }
    }

    /// Types `Class.__new__(cls, ...)`, where `member` is the method, or `None` for the one
    /// of `object`.
    fn new_object(&mut self, cx: &mut Context, member: Option<Member>, args: &[ast::Expr], keywords: &[(String, ast::Expr)], pos: Pos) -> Result<Expr> {
        let class = args.first().and_then(|class| self.class_ref(cx, class));
        let Some(class) = class else { return err(pos, "__new__() needs the class of the new object as its first argument, usually 'cls'") };
        if let Some(member) = member {
            let given = self.given(cx, &args[1..], keywords)?;
            return self.call_directly(cx, &member.key, Some(class), given, pos);
        }
        if class.0.is_exception {
            return err(pos, "__new__() is not supported for exceptions yet");
        }
        if class.0.is_named_tuple {
            let keywords: Vec<(String, ast::Expr)> = keywords.to_vec();
            return self.construct_directly(cx, class, &args[1..], &keywords, pos);
        }
        if args.len() > 1 || !keywords.is_empty() {
            return err(pos, "TypeError: object.__new__() takes exactly one argument (the type to instantiate)");
        }
        let data = &mut self.classes[class.0.id];
        self.changed |= !data.created;
        data.created = true;
        let captures = self.captured_attributes(cx, class, pos)?;
        let kind = ExprKind::New { class: class.0.id, init: None, args: Vec::new(), positional: 0, captures, rest: None };
        Ok(Expr { kind, ty: Type::Class(class), pos })
    }

    /// Handles `super().name(...)` and `Class.name(...)`. `None` if `object` is
    /// something else.
    pub(super) fn class_call(
        &mut self,
        cx: &mut Context,
        object: &ast::Expr,
        name: &str,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Option<Expr>> {
        if self.is_super(object) {
            return self.super_call(cx, name, args, keywords, pos).map(Some);
        }
        if name == "__new__" {
            let is_object = matches!(&object.kind, ast::ExprKind::Name(name) if name == "object");
            let class = if is_object { None } else { self.class_ref(cx, object) };
            if is_object || class.is_some() {
                let member = class.and_then(|class| self.find_member(class, name)).map(|(_, member)| member);
                return self.new_object(cx, member, args, keywords, pos).map(Some);
            }
        }
        if let Some(class) = self.builtin_type(cx, object) {
            // str.upper(x) is x.upper().
            let Some((object, args)) = args.split_first() else {
                return err(pos, format!("'{class}.{name}' needs an object as its first argument"));
            };
            return self.method(cx, object, name, args, keywords, pos).map(Some);
        }
        let Some(class) = self.class_ref(cx, object) else { return Ok(None) };
        if let Some(inner) = self.member_class(class, name) {
            return self.construct(cx, inner, args, keywords, pos).map(Some);
        }
        let member = self.find_member(class, name);
        if let (None, Some(_)) = (&member, self.find_variable(class, name)) {
            let callee = self.load_variable(cx, class, name, pos)?;
            return self.call_with(cx, callee, args, keywords, pos).map(Some);
        }
        let (owner, key) = match member {
            Some((_, member)) if matches!(member.kind, Kind::Static | Kind::Class) => {
                let given = self.given(cx, args, keywords)?;
                let class = (member.kind == Kind::Class).then_some(class);
                return self.call_directly(cx, &member.key, class, given, pos).map(Some);
            }
            Some((owner, member)) => (owner, Some(member.key)),
            None if name == "__init__" => (class, None),
            None => return err(pos, format!("'{}' has no method '{name}'", class.0.name)),
        };
        let Some((object, args)) = args.split_first() else {
            return err(pos, format!("'{}.{name}' needs an object of the class as its first argument", class.0.name));
        };
        let object = self.expr(cx, object)?;
        let Some(given) = self.given(cx, args, keywords)? else {
            return Ok(Some(Expr { kind: ExprKind::None, ty: Type::Unknown, pos }));
        };
        match object.ty {
            Type::Class(actual) if actual.is_a(owner) => {}
            Type::Unknown => return Ok(Some(Expr { kind: ExprKind::None, ty: Type::Unknown, pos })),
            _ => return err(pos, format!("'{}.{name}' needs an object of the class as its first argument", class.0.name)),
        }
        let object = self.not_none(cx, object, name);
        let key = match key {
            Some(key) => key,
            None if class.0.is_exception => return self.init_exception(cx, class, object, Some(given), pos).map(Some),
            None => OBJECT_INIT.to_string(),
        };
        let choice = Choice { key, first: First::Object(owner), classes: Vec::new() };
        self.call_targets(cx, name, vec![choice], true, given.with_object(object, 0), pos).map(Some)
    }

    /// What the methods of a class use of the functions around it, with the
    /// hidden attributes for that.
    pub(super) fn captured_attributes(&mut self, cx: &Context, class: Class, pos: Pos) -> Result<Vec<(Field, Expr)>> {
        let Some(local) = self.local_classes.get(&class.0.name) else { return Ok(Vec::new()) };
        let mut values = Vec::new();
        for capture in local.captures.clone() {
            let name = capture.name_in(self.owner_key(cx.instance));
            if !self.instances[cx.instance].locals.iter().any(|variable| variable.name == name) {
                let (class, name) = (last_part(&class.0.name), label(&capture.name));
                if class_variables::is_holder(&capture.name) {
                    return err(pos, format!("the class '{class}' cannot be used here, because each call of the function around it makes another one"));
                }
                let message = format!("the class '{class}' uses the variable '{name}' of a function around it, which does not exist here");
                return err(pos, message);
            }
            let field = class.field(&capture.hidden()).expect("`analyze` starts again until it exists");
            let index = self.captured_variable(cx.instance, &capture);
            let ty = self.instances[cx.instance].locals[index].ty;
            let mut value = Expr { kind: ExprKind::Load { var: VarRef::Local(index), name, checked: false }, ty, pos };
            self.assign_field(field.id, label(&capture.name), ty, pos)?;
            self.refine(cx, &mut value, self.fields[field.id].ty);
            values.push((field, value));
        }
        Ok(values)
    }

    /// Reads the hidden attributes at the start of a method.
    pub(super) fn load_attributes(&mut self, cx: &mut Context, out: &mut Vec<Stmt>) -> Result<()> {
        let Some(source) = self.functions.get(&self.instances[cx.instance].name) else { return Ok(()) };
        if source.attributes.is_empty() {
            return Ok(());
        }
        let (attributes, pos) = (source.attributes.clone(), source.pos);
        let object = source.def.params.first().map(|param| param.name.clone()).unwrap_or_default();
        for capture in attributes {
            let object = if object.is_empty() { None } else { Some(self.load(cx, &object, pos)?) };
            let (Some(object), true) = (object, matches!(self.instances[cx.instance].args.first(), Some(Type::Class(_)))) else {
                let name = label(&capture.name);
                return err(pos, format!("only methods that get an object can use the variable '{name}' of a function around their class"));
            };
            let Type::Class(class) = object.ty else { unreachable!("just checked") };
            let name = capture.hidden();
            let field = class.field(&name).expect("`analyze` starts again until it exists");
            let ty = self.fields[field.id].ty;
            let kind = ExprKind::Attribute { object: Box::new(object), name: name.clone(), field: Some(field), defaults: Vec::new() };
            let mut value = Expr { kind, ty, pos };
            let var = self.assign_value(cx, &name, &mut value, pos)?;
            cx.scopes.insert(0, (capture.visible.clone(), name));
            out.push(Stmt::Assign { var, value });
        }
        Ok(())
    }

    /// Types `Class(...)`.
    pub(super) fn construct(
        &mut self,
        cx: &mut Context,
        class: Class,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        let name = &class.0.name;
        if cx.instance == 0 && !cx.defined.contains(name) && self.classes[class.0.id].pos.line != 0 && !self.is_enum(class) {
            return err(pos, format!("'{name}' is used before it is defined"));
        }
        let is_new = keywords.iter().any(|(name, _)| name == made_classes::NEW);
        let keywords = if is_new { &[] } else { keywords };
        // `Color(1)` finds a member, and an abstract class only raises an error.
        let other = match self.classes[class.0.id].methods.get(made_classes::ABSTRACT) {
            Some(member) => Some((member.key.clone(), &[][..])),
            None if !is_new => self.find_member(class, made_classes::FIND).map(|(_, member)| (member.key, args)),
            None => None,
        };
        if let Some((key, args)) = other {
            let given = self.given(cx, args, &[])?;
            return self.call_directly(cx, &key, None, given, pos);
        }
        if let Some((_, member)) = self.find_member(class, special::MAKE) {
            let given = self.given(cx, args, keywords)?;
            return self.call_directly(cx, &member.key, Some(class), given, pos);
        }
        self.construct_directly(cx, class, args, keywords, pos)
    }

    /// Types `Class(...)` without asking `__new__`.
    fn construct_directly(&mut self, cx: &mut Context, class: Class, args: &[ast::Expr], keywords: &[(String, ast::Expr)], pos: Pos) -> Result<Expr> {
        let name = &class.0.name;
        let in_library = self.classes[class.0.id].pos.in_library();
        let converted = if in_library { self.library_arguments(name, args) } else { None };
        let given = self.given(cx, converted.as_deref().unwrap_or(args), keywords)?;
        let data = &mut self.classes[class.0.id];
        self.changed |= !data.created;
        data.created = true;
        let ty = Type::Class(class);
        let captures = self.captured_attributes(cx, class, pos)?;
        let Some(mut given) = given else {
            return Ok(Expr { kind: ExprKind::New { class: class.0.id, init: None, args: Vec::new(), positional: 0, captures, rest: None }, ty, pos });
        };
        let mut init = None;
        if let Some((owner, member)) = self.find_member(class, "__init__") {
            let key = member.key;
            // The object itself is not among the arguments.
            let mut passed = self.match_arguments(cx, &key, &mut given, 1, pos)?;
            let mut types = vec![Type::Class(owner)];
            types.extend(self.passed_types(&passed, &given.values)?);
            let keywords = self.passed_keywords(&key, &passed);
            if let Some(function) = self.specialize_in(&key, None, types, keywords, pos)? {
                self.pass(cx, function, &mut passed, &mut given.values);
                if !matches!(self.instances[function].ret, Type::None | Type::Unknown) {
                    return err(pos, format!("'{}.__init__' must not return a value", owner.0.name));
                }
                init = Some((function, passed));
            }
        } else if class.0.is_exception {
            self.exception_arguments(class, &given, pos)?;
        } else if !given.values.is_empty() {
            return err(pos, format!("'{name}' takes no arguments, because it has no __init__"));
        }
        let rest = if class.0.is_exception { self.note_arguments(cx, class, &mut given, pos)? } else { None };
        let positional = given.positional.len();
        Ok(Expr { kind: ExprKind::New { class: class.0.id, init, args: given.values, positional, captures, rest }, ty, pos })
    }

    /// Whether a class says what an operator does with its objects.
    pub(super) fn has_operator(&self, ty: Type, op: BinaryOp) -> bool {
        let name = operator_name(op);
        matches!(ty, Type::Class(class) if self.has_method(class, &format!("__{name}__")) || self.has_method(class, &format!("__r{name}__")))
    }

    pub(super) fn is_enum(&self, class: Class) -> bool {
        self.find_member(class, made_classes::MEMBERS).is_some()
    }

    /// Whether `isinstance(x, name)` is true for a class because of what the loader
    /// added to it.
    pub(super) fn is_made(&self, class: Class, name: &str) -> bool {
        match name {
            made_classes::ANY_DATA => self.find_member(class, made_classes::AS_DICT).is_some(),
            "int" => self.is_enum(class) && self.find_member(class, "__index__").is_some(),
            "str" => self.is_enum(class) && self.find_member(class, "__radd__").is_some() && self.find_member(class, "__index__").is_none(),
            _ => false,
        }
    }

    /// Whether assigning an attribute raises an error, because the object belongs to
    /// a frozen dataclass. What the loader added may do it, see `made_classes`.
    pub(super) fn is_frozen(&self, object: &Expr) -> bool {
        let Type::Class(class) = object.ty.some() else { return false };
        self.find_member(class, made_classes::FROZEN).is_some()
            && !class.ancestors().any(|class| self.classes[class.0.id].pos == object.pos)
    }

    /// Raises that error, instead of giving the object.
    pub(super) fn refuse_change(&mut self, cx: &mut Context, object: Expr, name: &str, pos: Pos) -> Result<Expr> {
        let name = Expr { kind: ExprKind::Str(name.into()), ty: Type::Str, pos };
        let mut object = object;
        self.some_object(&mut object, "__setattr__");
        self.invoke(cx, object, made_classes::FROZEN, Given::plain(vec![name]), 0, pos)
    }

    /// The names of the fields of a named tuple, or of those that `__init__` of a
    /// dataclass takes.
    pub(super) fn tuple_fields(&self, class: Class) -> Vec<String> {
        let found = self.find_member(class, TUPLE).or_else(|| self.find_member(class, made_classes::ARGUMENTS));
        let Some((_, member)) = found else { return Vec::new() };
        let Some(ast::StmtKind::Return(Some(value))) = self.functions[&member.key].def.body.first().map(|stmt| &stmt.kind) else {
            return Vec::new();
        };
        let ast::ExprKind::Tuple(items) = &value.kind else { return Vec::new() };
        let name = |item: &ast::Expr| match &item.kind {
            ast::ExprKind::Attribute { name, .. } | ast::ExprKind::Str(name) => Some(name.clone()),
            _ => None,
        };
        items.iter().filter_map(name).collect()
    }

    /// The method that the runtime calls instead of `__hash__` or a comparison of
    /// a named tuple, if its fields cannot do that. It raises the error.
    fn failing_hook(&self, class: Class, name: &str) -> Option<&'static str> {
        if name == "__hash__" {
            // Of a dataclass: `return hash((self.a, self.b))`.
            let (owner, member) = self.find_member(class, name)?;
            let source = &self.functions[&member.key];
            if self.classes[owner.0.id].methods.contains_key(UNHASHABLE) && source.pos == self.classes[owner.0.id].pos && !class.0.is_named_tuple {
                let ast::StmtKind::Return(Some(value)) = &source.def.body.first()?.kind else { return None };
                let types: Vec<Type> = value.children().into_iter().flat_map(|tuple| tuple.children()).filter_map(|item| match &item.kind {
                    ast::ExprKind::Attribute { name, .. } => class.field(name).map(|field| self.fields[field.id].ty),
                    _ => None,
                }).collect();
                return (!types.iter().all(|ty| ty.is_hashable())).then_some(UNHASHABLE);
            }
        }
        if !class.0.is_named_tuple || self.find_method(class, name) != self.find_method(class, TUPLE) {
            return None;
        }
        let ty = |name: String| class.field(&name).map_or(Type::Unknown, |field| self.fields[field.id].ty);
        let mut types = self.tuple_fields(class).into_iter().map(ty);
        match name {
            "__hash__" => (!types.all(|ty| ty.is_hashable())).then_some(UNHASHABLE),
            "__lt__" | "__le__" | "__gt__" | "__ge__" => (!types.all(|ty| ty == Type::None || ty.is_ordered())).then_some(UNORDERED),
            _ => None,
        }
    }

    /// Types an arithmetic operator of which one operand is an object.
    pub(super) fn operator(&mut self, cx: &Context, left: Expr, op: BinaryOp, right: Expr, pos: Pos) -> Result<Expr> {
        if self.uses_not_implemented {
            return self.declinable_operator(cx, left, op, right, pos);
        }
        let name = operator_name(op);
        let has = |ty: Type, name: &str| match ty {
            Type::Class(class) => self.has_method(class, name),
            _ => false,
        };
        let (direct, reflected) = (format!("__{name}__"), format!("__r{name}__"));
        if let (Type::Class(a), Type::Class(b)) = (left.ty, right.ty) {
            // Python prefers the reflected method of a subclass.
            let overrides = |class: &Class| *class != a && self.find_method(*class, &reflected) == Some(*class);
            if has(left.ty, &direct) && a.0.group == b.0.group {
                let base = self.find_method(a, &reflected);
                if let Some(class) = self.family(b).iter().find(|class| overrides(class) && Some(**class) != base) {
                    let message = format!("'{reflected}' in '{}' for objects of related classes is not supported yet", class.0.name);
                    return err(pos, message);
                }
            }
        }
        if has(left.ty, &direct) {
            return self.invoke(cx, left, &direct, Given::plain(vec![right]), 0, pos);
        }
        if left.ty == Type::Unknown || (left.ty == Type::None && !self.strict) {
            return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
        }
        if has(right.ty, &reflected) {
            return self.invoke(cx, right, &reflected, Given::plain(vec![left]), 1, pos);
        }
        err(pos, format!("unsupported operand types for {}: {} and {}", op.symbol(), left.ty, right.ty))
    }

    /// Types `left op right` for `left op= right`.
    pub(super) fn augmented(&mut self, cx: &Context, left: Expr, op: BinaryOp, right: Expr, pos: Pos) -> Result<Expr> {
        if let Type::Class(class) = left.ty {
            let name = format!("__i{}__", operator_name(op));
            if self.has_method(class, &name) && self.uses_not_implemented {
                return self.with_fallback(cx, left, &name, vec![right], pos, |s, left, mut right, _| {
                    s.binary(cx, left, op, right.remove(0), pos)
                });
            }
            if self.has_method(class, &name) {
                return self.invoke(cx, left, &name, Given::plain(vec![right]), 0, pos);
            }
        }
        self.binary(cx, left, op, right, pos)
    }

    /// Calls `object.name(args)`. If it can return NotImplemented, evaluates what
    /// `otherwise` makes of the same operands then. It also gets the type that
    /// the call has.
    pub(super) fn with_fallback(
        &mut self,
        cx: &Context,
        object: Expr,
        name: &str,
        args: Vec<Expr>,
        pos: Pos,
        otherwise: impl FnOnce(&mut Self, Expr, Vec<Expr>, Type) -> Result<Expr>,
    ) -> Result<Expr> {
        let values = std::iter::once(object).chain(args).collect();
        let (mut operands, parts) = self.keep(cx.instance, values, pos);
        let same = || parts.iter().map(|part| mixed::again(part).expect("kept in a variable, or simple"));
        let mut call = self.invoke(cx, same().next().unwrap(), name, Given::plain(same().skip(1).collect()), 0, pos)?;
        let ExprKind::Invoke { targets, .. } = &call.kind else { unreachable!("made by `invoke`") };
        let declines = targets.iter().any(|(_, target)| self.instances[target.function].declines);
        let returns = call.ty != Type::None || targets.iter().any(|(_, target)| !self.instances[target.function].never_returns);
        let mut result = if declines {
            let class = self.builtin_class("NotImplemented").0.id;
            let wanted = if returns { call.ty } else if self.strict { Type::None } else { Type::Unknown };
            let mut otherwise = otherwise(self, same().next().unwrap(), same().skip(1).collect(), wanted)?;
            if returns {
                let ty = self.same_type(cx, &mut call, &mut otherwise, pos)?;
                Expr { kind: ExprKind::Catch { value: Box::new(call), class, otherwise: Box::new(otherwise) }, ty, pos }
            } else {
                // The call has no result that could have the right type.
                let none = Box::new(Expr { kind: ExprKind::None, ty: Type::None, pos });
                let step = Expr { kind: ExprKind::Catch { value: Box::new(call), class, otherwise: none }, ty: Type::None, pos };
                let var = self.hidden(cx.instance, format!("declined@{}:{}:{name}", pos.line, pos.col), Type::None);
                Self::with_operands(vec![(var, step)], otherwise)
            }
        } else {
            call
        };
        for (var, value) in &mut operands {
            let ty = self.variable_type(cx, *var);
            self.refine(cx, value, ty);
        }
        result = Self::with_operands(operands, result);
        Ok(result)
    }

    /// Like [`Self::operator`], for programs with methods that can return
    /// NotImplemented.
    fn declinable_operator(&mut self, cx: &Context, left: Expr, op: BinaryOp, right: Expr, pos: Pos) -> Result<Expr> {
        let name = operator_name(op);
        let (direct, reflected) = (format!("__{name}__"), format!("__r{name}__"));
        let has = |s: &Self, ty: Type, name: &str| matches!(ty, Type::Class(class) if s.has_method(class, name));
        let (a, b) = (left.ty, right.ty);
        let message = optional::operand_error(op, false, &a.python_name(), &b.python_name());
        let failure = |ty| Ok(Expr { kind: ExprKind::Fail(message.clone()), ty, pos });
        if has(self, a, &direct) {
            if has(self, b, &reflected) {
                self.uses_not_implemented = false;
                let supported = self.prefers_left(a, b, &direct, &reflected, pos);
                self.uses_not_implemented = true;
                supported?;
            }
            return self.with_fallback(cx, left, &direct, vec![right], pos, |s, left, mut right, ty| {
                let right = right.remove(0);
                if a == b || !has(s, b, &reflected) {
                    return failure(ty);
                }
                s.with_fallback(cx, right, &reflected, vec![left], pos, |_, _, _, ty| failure(ty))
            });
        }
        if a == Type::Unknown || (a == Type::None && !self.strict) {
            return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
        }
        if has(self, b, &reflected) {
            // The left operand is evaluated first.
            let (mut operands, mut parts) = self.keep(cx.instance, vec![left, right], pos);
            let (right, left) = (parts.pop().unwrap(), parts.pop().unwrap());
            let result = self.with_fallback(cx, right, &reflected, vec![left], pos, |_, _, _, ty| failure(ty))?;
            for (var, value) in &mut operands {
                let ty = self.variable_type(cx, *var);
                self.refine(cx, value, ty);
            }
            return Ok(Self::with_operands(operands, result));
        }
        err(pos, format!("unsupported operand types for {}: {a} and {b}", op.symbol()))
    }

    /// Fails if Python would call the reflected method of a subclass first.
    fn prefers_left(&self, a: Type, b: Type, direct: &str, reflected: &str, pos: Pos) -> Result<()> {
        let (Type::Class(a), Type::Class(b)) = (a, b) else { return Ok(()) };
        if a.0.group != b.0.group || !self.has_method(a, direct) {
            return Ok(());
        }
        let base = self.find_method(a, reflected);
        let overrides = |class: &Class| *class != a && self.find_method(*class, reflected) == Some(*class);
        if let Some(class) = self.family(b).iter().find(|class| overrides(class) && Some(**class) != base) {
            let message = format!("'{reflected}' in '{}' for objects of related classes is not supported yet", class.0.name);
            return err(pos, message);
        }
        Ok(())
    }

    /// Types `left op right` for an ordering, if one side is an object with a
    /// method for it and the other side is something else.
    pub(super) fn ordering(&mut self, cx: &Context, left: Expr, op: ast::CompareOp, right: Expr, pos: Pos) -> Result<Expr> {
        let (name, reflected, symbol) = match op {
            ast::CompareOp::Lt => ("__lt__", "__gt__", "<"),
            ast::CompareOp::Le => ("__le__", "__ge__", "<="),
            ast::CompareOp::Gt => ("__gt__", "__lt__", ">"),
            _ => ("__ge__", "__le__", ">="),
        };
        let (a, b) = (left.ty.python_name(), right.ty.python_name());
        let failure = move |_: &mut Self, _: Expr, _: Vec<Expr>, ty: Type| {
            let message = format!("TypeError: '{symbol}' not supported between instances of '{a}' and '{b}'");
            Ok(Expr { kind: ExprKind::Fail(message), ty, pos })
        };
        let result = if self.orders(left.ty, name) {
            self.with_fallback(cx, left, name, vec![right], pos, failure)?
        } else {
            let (mut operands, mut parts) = self.keep(cx.instance, vec![left, right], pos);
            let (right, left) = (parts.pop().unwrap(), parts.pop().unwrap());
            let result = self.with_fallback(cx, right, reflected, vec![left], pos, failure)?;
            for (var, value) in &mut operands {
                let ty = self.variable_type(cx, *var);
                self.refine(cx, value, ty);
            }
            Self::with_operands(operands, result)
        };
        Ok(Expr { kind: ExprKind::Truthy(Box::new(result)), ty: Type::Bool, pos })
    }

    /// Library classes are only compared with their like, `bytearray` also with
    /// bytes, `Fraction` and `Decimal` with numbers, and `struct_time` with tuples.
    fn orders(&self, ty: Type, name: &str) -> bool {
        let Type::Class(class) = ty else { return false };
        const OPEN: [&str; 4] = [BYTEARRAY, "Fraction¦fractions", "Decimal¦decimal", "struct_time¦time"];
        let is_open = OPEN.contains(&&*class.0.name);
        self.has_method(class, name) && (!self.is_library_class(class) || is_open)
    }

    pub(super) fn is_library_class(&self, class: Class) -> bool {
        self.classes[class.0.id].pos.in_library()
    }

    /// Whether `a op b` can be left to [`Self::ordering`].
    pub(super) fn can_order(&self, a: Type, op: ast::CompareOp, b: Type) -> bool {
        let (name, reflected) = match op {
            ast::CompareOp::Lt => ("__lt__", "__gt__"),
            ast::CompareOp::Le => ("__le__", "__ge__"),
            ast::CompareOp::Gt => ("__gt__", "__lt__"),
            ast::CompareOp::Ge => ("__ge__", "__le__"),
            _ => return false,
        };
        let is_other = |ty: Type| !ty.is_mixed() && !matches!(ty, Type::Class(_) | Type::Unknown | Type::None | Type::Optional(_));
        let fits = |object: Type, other: Type| match object {
            Type::Class(class) if class.0.name == BYTEARRAY => other == Type::Bytes,
            _ => is_other(other),
        };
        self.orders(a, name) && fits(a, b) || self.orders(b, reflected) && fits(b, a)
    }

    /// Types `object == None` for an object with `__eq__`. `None` if its method
    /// cannot be compiled for that. Python would then fail in most cases.
    pub(super) fn equals_none(&mut self, cx: &Context, object: Expr, op: ast::CompareOp, pos: Pos) -> Result<Option<Expr>> {
        let Type::Class(class) = object.ty else { return Ok(None) };
        let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
        let none = || Expr { kind: ExprKind::None, ty: Type::None, pos };
        let unequal = op == ast::CompareOp::Ne && self.has_method(class, "__ne__");
        let (mut operands, parts) = self.keep(cx.instance, vec![object], pos);
        let same = || mixed::again(&parts[0]).expect("kept in a variable, or simple");
        let missing = boolean(ExprKind::Is { left: Box::new(same()), right: Box::new(none()), negated: unequal });
        let name = if unequal { "__ne__" } else { "__eq__" };
        let by_identity = |_: &mut Self, _: Expr, _: Vec<Expr>, _: Type| Ok(boolean(ExprKind::Bool(unequal)));
        let result = if self.has_method(class, name) {
            match self.with_fallback(cx, same(), name, vec![none()], pos, by_identity) {
                Ok(result) => boolean(ExprKind::Truthy(Box::new(result))),
                Err(_) => boolean(ExprKind::Bool(unequal)),
            }
        } else {
            boolean(ExprKind::Bool(unequal))
        };
        // The object could be None itself.
        let (a, b) = (Box::new(missing), Box::new(result));
        let mut result = boolean(if unequal { ExprKind::And(a, b) } else { ExprKind::Or(a, b) });
        if op == ast::CompareOp::Ne && !unequal {
            result = boolean(ExprKind::Not(Box::new(result)));
        }
        for (var, value) in &mut operands {
            let ty = self.variable_type(cx, *var);
            self.refine(cx, value, ty);
        }
        Ok(Some(Self::with_operands(operands, result)))
    }

    /// Types `a == b` for objects of classes that are not related, if one has
    /// `__eq__`. Their methods get the other object. If they cannot be compiled
    /// for that, the objects are different.
    pub(super) fn equals_other(&mut self, cx: &Context, left: Expr, op: ast::CompareOp, right: Expr, pos: Pos) -> Result<Expr> {
        let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
        let differ = |_: &mut Self, _: Expr, _: Vec<Expr>, _: Type| Ok(boolean(ExprKind::Bool(false)));
        let asks = |s: &Self, ty: Type| matches!(ty, Type::Class(class) if s.has_method(class, "__eq__") && !s.has_plain_equality(class));
        let (a, b) = (asks(self, left.ty), asks(self, right.ty));
        let (mut operands, parts) = self.keep(cx.instance, vec![left, right], pos);
        let same = |at: usize| mixed::again(&parts[at]).expect("kept in a variable, or simple");
        let truth = |value: Expr| boolean(ExprKind::Truthy(Box::new(value)));
        let result = if a {
            self.with_fallback(cx, same(0), "__eq__", vec![same(1)], pos, |s, left, mut right, _| {
                let right = right.remove(0);
                if !b {
                    return Ok(boolean(ExprKind::Bool(false)));
                }
                s.with_fallback(cx, right, "__eq__", vec![left], pos, differ).map(truth)
            })
        } else {
            self.with_fallback(cx, same(1), "__eq__", vec![same(0)], pos, differ)
        };
        let result = result.map_or_else(
            |error| {
                let (a, b) = (parts[0].ty.python_name(), parts[1].ty.python_name());
                boolean(ExprKind::Fail(format!("NotImplementedError: natrix cannot compare {a} with {b}: {}", error.message)))
            },
            truth,
        );
        let is_none = |at: usize, negated| {
            let none = Expr { kind: ExprKind::None, ty: Type::None, pos };
            boolean(ExprKind::Is { left: Box::new(same(at)), right: Box::new(none), negated })
        };
        let both = |a, b| boolean(ExprKind::And(Box::new(a), Box::new(b)));
        let equal = both(is_none(0, true), both(is_none(1, true), result));
        let mut result = boolean(ExprKind::Or(Box::new(both(is_none(0, false), is_none(1, false))), Box::new(equal)));
        if op == ast::CompareOp::Ne {
            result = boolean(ExprKind::Not(Box::new(result)));
        }
        for (var, value) in &mut operands {
            let ty = self.variable_type(cx, *var);
            self.refine(cx, value, ty);
        }
        Ok(Self::with_operands(operands, result))
    }

    /// What `left != right` gives if the `__ne__` of `left` returns NotImplemented.
    pub(super) fn reflected_unequal(&mut self, cx: &Context, left: Expr, right: Expr, pos: Pos) -> Result<Expr> {
        let boolean = move |kind| Expr { kind, ty: Type::Bool, pos };
        let is = move |left: Expr, right: Expr, negated| boolean(ExprKind::Is { left: Box::new(left), right: Box::new(right), negated });
        let truth = |value: Expr| boolean(ExprKind::Truthy(Box::new(value)));
        let has = |s: &Self, name: &str| matches!(right.ty, Type::Class(class) if s.has_method(class, name));
        if has(self, "__ne__") {
            let last = move |_: &mut Self, right: Expr, mut left: Vec<Expr>, _: Type| Ok(is(left.remove(0), right, true));
            return self.with_fallback(cx, right, "__ne__", vec![left], pos, last).map(truth);
        }
        if has(self, "__eq__") {
            let last = move |_: &mut Self, right: Expr, mut left: Vec<Expr>, _: Type| Ok(is(left.remove(0), right, false));
            let equal = self.with_fallback(cx, right, "__eq__", vec![left], pos, last)?;
            return Ok(boolean(ExprKind::Not(Box::new(truth(equal)))));
        }
        Ok(is(left, right, true))
    }

    /// Replaces an object with `__index__` by what the method returns.
    pub(super) fn as_index(&mut self, cx: &Context, value: &mut Expr) -> Result<()> {
        let has_index = |s: &Self, ty: Type| matches!(ty, Type::Class(class) if s.has_method(class, "__index__"));
        if value.ty.is_mixed() && value.ty.members().into_iter().any(|ty| has_index(self, ty)) {
            let pos = value.pos;
            let given = std::mem::replace(value, Expr { kind: ExprKind::None, ty: Type::None, pos });
            let split = self.split(cx.instance, vec![given], pos, &|_, _| None, &mut |s, mut values| {
                let mut value = values.remove(0);
                s.as_index(cx, &mut value)?;
                Ok(value)
            })?;
            *value = self.unsplit(cx, split)?;
        } else if let Type::Class(class) = value.ty {
            if self.has_method(class, "__index__") {
                let pos = value.pos;
                let object = std::mem::replace(value, Expr { kind: ExprKind::None, ty: Type::None, pos });
                *value = self.invoke(cx, object, "__index__", Given::plain(Vec::new()), 0, pos)?;
                if !matches!(value.ty, Type::Int | Type::Big | Type::Bool | Type::Unknown) {
                    return err(pos, format!("'__index__' must return int, not {}", value.ty));
                }
            }
        }
        Ok(())
    }

    /// Types `target op= value` as separate steps, for targets that need more
    /// than one call. The target uses the hidden variables `parts`.
    pub(super) fn update_through(
        &mut self,
        cx: &mut Context,
        parts: Vec<(String, ast::Expr)>,
        target: ast::Expr,
        op: BinaryOp,
        value: &ast::Expr,
        pos: Pos,
    ) -> Result<Stmt> {
        let new = |kind| ast::Stmt { kind, pos };
        let assign = |(name, value)| new(ast::StmtKind::Assign { name, annotation: None, value });
        let name = format!("value@{}:{}", pos.line, pos.col);
        let result = ast::Expr { kind: ast::ExprKind::Name(name.clone()), pos };
        let mut steps: Vec<ast::Stmt> = parts.into_iter().map(assign).collect();
        steps.push(assign((name.clone(), target.clone())));
        steps.push(new(ast::StmtKind::AugAssign { name, op, value: value.clone() }));
        steps.push(new(match target.kind {
            ast::ExprKind::Attribute { object, name } => {
                ast::StmtKind::AssignAttribute { object: *object, name, annotation: None, value: result }
            }
            ast::ExprKind::Index { base, index } => ast::StmtKind::AssignIndex { base: *base, index: *index, value: result },
            _ => unreachable!("other targets take one step"),
        }));
        let body = self.block(cx, &steps)?;
        let condition = Expr { kind: ExprKind::Bool(true), ty: Type::Bool, pos };
        Ok(Stmt::If { condition, body, else_body: Vec::new() })
    }

    // ---- Iteration ----

    /// Whether `__iter__` must not return a value, because it is no iterator.
    fn is_iterable_only(ty: Type) -> bool {
        ty.is_tuple() || ty.is_set() || matches!(ty, Type::None | Type::Int | Type::Big | Type::Bool | Type::Float | Type::Str | Type::Bytes | Type::List(_) | Type::Dict(..))
    }

    fn no_iterator(ty: Type) -> String {
        format!("TypeError: iter() returned non-iterator of type '{}'", ty.python_name())
    }

    /// Types a loop over an object, and what it yields.
    pub(super) fn object_iterable(&mut self, cx: &mut Context, object: Expr, pos: Pos) -> Result<(Iterable, Type)> {
        let Type::Class(class) = object.ty else { unreachable!("checked by the caller") };
        let (name, count) = (format!("iterator@{}:{}", pos.line, pos.col), format!("count@{}:{}", pos.line, pos.col));
        let (mut iterator, method, stop) = if self.has_method(class, "__iter__") {
            let iterator = self.invoke(cx, object, "__iter__", Given::plain(Vec::new()), 0, pos)?;
            match iterator.ty {
                Type::Class(class) if self.has_method(class, "__next__") => {}
                Type::Class(class) => return err(pos, format!("'__iter__' returns an object of '{}', which has no '__next__'", class.0.name)),
                ty if Self::is_iterable_only(ty) => {
                    let (message, item) = (Self::no_iterator(ty), if matches!(ty, Type::List(_) | Type::Dict(..)) || ty.is_set() { ty.item() } else { Type::None });
                    let failure = self.never(cx.instance, vec![iterator], ExprKind::Fail(message), item.list(), pos);
                    return self.iterate(cx, failure, (true, false), pos);
                }
                _ => return self.iterate(cx, iterator, (true, false), pos),
            }
            (iterator, "__next__", "StopIteration")
        } else if self.has_method(class, "__getitem__") {
            (object, "__getitem__", "IndexError")
        } else {
            return err(pos, format!("cannot iterate over {}, because it has no '__iter__'", class.0.name));
        };
        let var = self.assign_value(cx, &name, &mut iterator, pos)?;
        let mut setup = vec![(var, iterator)];
        let mut args = Vec::new();
        if method == "__getitem__" {
            let int = |n| Expr { kind: ExprKind::Int(n), ty: Type::Int, pos };
            let var = self.assign(cx, &count, Type::Int, pos)?;
            setup.push((var, int(-1)));
            let sum = ExprKind::Binary { left: Box::new(self.load(cx, &count, pos)?), op: BinaryOp::Add, right: Box::new(int(1)) };
            let value = Box::new(Expr { kind: sum, ty: Type::Int, pos });
            args.push(Expr { kind: ExprKind::Keep { var, value }, ty: Type::Int, pos });
        }
        let iterator = self.load(cx, &name, pos)?;
        let next = self.invoke(cx, iterator, method, Given::plain(args), 0, pos)?;
        let ty = next.ty;
        Ok((Iterable::Object { setup, next: Box::new(next), stop: self.builtin_class(stop).0.id }, ty))
    }

    /// Types a call of a builtin function with an object as its first argument.
    /// Gives the arguments back if it works like for other values.
    pub(super) fn object_builtin(
        &mut self,
        cx: &Context,
        name: &str,
        mut args: Vec<Expr>,
        pos: Pos,
    ) -> Result<std::result::Result<Expr, Vec<Expr>>> {
        let method = match (name, args.len()) {
            ("abs" | "int" | "float" | "iter" | "next", 1) | ("round", 1 | 2) | ("divmod" | "format", 2) => format!("__{name}__"),
            ("next", 2) => {
                let mut otherwise = Box::new(args.pop().unwrap());
                let mut value = Box::new(self.invoke(cx, args.pop().unwrap(), "__next__", Given::plain(Vec::new()), 0, pos)?);
                let ty = self.same_type(cx, &mut value, &mut otherwise, pos)?;
                let class = self.builtin_class("StopIteration").0.id;
                return Ok(Ok(Expr { kind: ExprKind::Catch { value, class, otherwise }, ty, pos }));
            }
            _ => return Ok(Err(args)),
        };
        let Type::Class(class) = args[0].ty else { return Ok(Err(args)) };
        if name == "format" && !self.has_method(class, &method) {
            return Ok(Err(args));
        }
        if name == "int" && !self.has_method(class, &method) && self.has_method(class, "__index__") {
            let mut object = args.remove(0);
            self.as_index(cx, &mut object)?;
            return Ok(Ok(object));
        }
        let object = args.remove(0);
        let result = self.invoke(cx, object, &method, Given::plain(args), 0, pos)?;
        let wanted = match name {
            "int" => Type::Int,
            "float" => Type::Float,
            "format" => Type::Str,
            "iter" if Self::is_iterable_only(result.ty) => {
                let (message, ty) = (Self::no_iterator(result.ty), Type::iterator(Type::None, Type::None, Type::None));
                return Ok(Ok(self.never(cx.instance, vec![result], ExprKind::Fail(message), ty, pos)));
            }
            _ => return Ok(Ok(result)),
        };
        let fits = result.ty == wanted || (name == "int" && result.ty == Type::Big);
        if !fits && result.ty != Type::Unknown {
            return err(pos, format!("'{method}' must return {wanted}, not {}", result.ty));
        }
        Ok(Ok(result))
    }

    /// Checks that `a op b` works for objects of two classes.
    pub(super) fn comparable(&self, a: Class, op: ast::CompareOp, b: Class, pos: Pos) -> Result<()> {
        let (name, reflected) = match op {
            // Without __eq__, objects are only equal to themselves.
            ast::CompareOp::Eq | ast::CompareOp::Ne => return Ok(()),
            ast::CompareOp::Lt => ("__lt__", "__gt__"),
            ast::CompareOp::Le => ("__le__", "__ge__"),
            ast::CompareOp::Gt => ("__gt__", "__lt__"),
            ast::CompareOp::Ge => ("__ge__", "__le__"),
        };
        if self.method_of(a, name, pos).is_ok() || self.method_of(b, reflected, pos).is_ok() {
            return Ok(());
        }
        err(pos, format!("cannot compare {} with {}, because '{name}' is not defined", a.0.name, b.0.name))
    }

    pub(super) fn is_instance(&mut self, cx: &mut Context, args: &[ast::Expr], pos: Pos) -> Result<Expr> {
        let [object, wanted] = args else { return err(pos, "isinstance() takes a value and a class") };
        let object = self.expr(cx, object)?;
        let is_value = |s: &Self, e: &ast::Expr| {
            let is_name = matches!(&e.kind, ast::ExprKind::Name(name) if s.resolve_only(cx, name));
            s.class_ref(cx, e).is_none() && (is_name || !matches!(e.kind, ast::ExprKind::Name(_) | ast::ExprKind::Tuple(_)))
        };
        let parts = if let ast::ExprKind::Tuple(items) = &wanted.kind { &items[..] } else { std::slice::from_ref(wanted) };
        let is_none = |e: &ast::Expr| matches!(&e.kind, ast::ExprKind::Call { function, args, .. } if function == "type" && matches!(args[..], [ast::Expr { kind: ast::ExprKind::None, .. }]));
        if parts.iter().any(is_none) {
            // The class of None is compared with None.
            let others: Vec<ast::Expr> = parts.iter().filter(|part| !is_none(part)).cloned().collect();
            let others = ast::Expr { kind: ast::ExprKind::Tuple(others), pos: wanted.pos };
            let name = format!("maybe@{}:{}", wanted.pos.line, wanted.pos.col);
            let mut object = object;
            let var = self.assign_value(cx, &name, &mut object, pos)?;
            let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
            let left = Box::new(self.load(cx, &name, pos)?);
            let right = Box::new(Expr { kind: ExprKind::None, ty: Type::None, pos });
            let is = boolean(ExprKind::Is { left, right, negated: false });
            let instance = self.load(cx, &name, pos)?;
            let other = self.is_instance_of(cx, instance, &others, pos)?;
            let body = boolean(ExprKind::Or(Box::new(is), Box::new(other)));
            return Ok(boolean(ExprKind::Let { var, value: Box::new(object), body: Box::new(body) }));
        }
        if parts.iter().any(|part| is_value(self, part)) {
            return self.is_instance_of_value(cx, object, wanted, pos);
        }
        self.is_instance_of(cx, object, wanted, pos)
    }

    /// Types `isinstance(object, wanted)` where `wanted` is not just the name of
    /// a class. Compares it with each class that it can be.
    fn is_instance_of_value(&mut self, cx: &mut Context, mut object: Expr, wanted: &ast::Expr, pos: Pos) -> Result<Expr> {
        let mut class = self.expr(cx, wanted)?;
        self.soften(&mut class);
        let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
        if class.ty == Type::Unknown {
            return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
        }
        if !matches!(class.ty, Type::Tuple(_)) && class.ty.members().into_iter().all(|ty| matches!(ty, Type::Tuple(_) | Type::Row(_))) {
            // How many there are depends on how the program runs.
            let function = format!("_is_instance_of_any{MODULE_MARK}_builtins");
            return self.call_directly(cx, &function, None, Some(Given::plain(vec![object, class])), pos);
        }
        let at = format!("@{}:{}", wanted.pos.line, wanted.pos.col);
        let (object_name, class_name) = (format!("instance{at}"), format!("wanted{at}"));
        let object_var = self.assign_value(cx, &object_name, &mut object, pos)?;
        let class_var = self.assign_value(cx, &class_name, &mut class, pos)?;
        let mut choices = Vec::new();
        let count = if let Type::Tuple(items) = class.ty { items.len() } else { 1 };
        for i in 0..count {
            let mut part = self.load(cx, &class_name, wanted.pos)?;
            if let Type::Tuple(_) = class.ty {
                let index = ast::Expr { kind: ast::ExprKind::Integer(i as i64), pos };
                part = self.tuple_item(cx, part, &index, wanted.pos)?;
            }
            let Type::Function(functions) = part.ty else {
                return err(wanted.pos, format!("isinstance() needs a class, or a tuple of classes, not {}", class.ty));
            };
            for info in functions.0 {
                let Some((name, value)) = self.class_by_id(cx, info.id, wanted.pos)? else {
                    return err(wanted.pos, format!("'{}' is not a class", info.name));
                };
                let same = mixed::again(&part).unwrap_or(Expr { kind: ExprKind::None, ty: Type::None, pos });
                let same = if same.ty == part.ty { same } else {
                    let index = ast::Expr { kind: ast::ExprKind::Integer(i as i64), pos };
                    let whole = self.load(cx, &class_name, wanted.pos)?;
                    self.tuple_item(cx, whole, &index, wanted.pos)?
                };
                let is_it = boolean(ExprKind::Compare { first: Box::new(same), rest: vec![(ast::CompareOp::Eq, value)] });
                let instance = self.load(cx, &object_name, pos)?;
                let test = self.is_instance_of(cx, instance, &ast::Expr { kind: ast::ExprKind::Name(name), pos: wanted.pos }, pos)?;
                choices.push(if functions.0.len() == 1 { test } else { boolean(ExprKind::And(Box::new(is_it), Box::new(test))) });
            }
        }
        let any = |a, b| boolean(ExprKind::Or(Box::new(a), Box::new(b)));
        let body = choices.into_iter().reduce(any).unwrap_or(boolean(ExprKind::Bool(false)));
        let body = boolean(ExprKind::Let { var: class_var, value: Box::new(class), body: Box::new(body) });
        Ok(boolean(ExprKind::Let { var: object_var, value: Box::new(object), body: Box::new(body) }))
    }

    /// Types `issubclass(class, base)` where these are values, by comparing them with all
    /// classes that they can be.
    pub(super) fn is_subclass_value(&mut self, cx: &mut Context, class: &ast::Expr, base: &ast::Expr, pos: Pos) -> Result<Expr> {
        let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
        let mut operands = Vec::new();
        let bases = if let ast::ExprKind::Tuple(items) = &base.kind { &items[..] } else { std::slice::from_ref(base) };
        let mut names = Vec::new();
        for (i, part) in std::iter::once(class).chain(bases).enumerate() {
            let mut value = self.expr(cx, part)?;
            self.soften(&mut value);
            if value.ty == Type::Unknown {
                return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
            }
            if i == 1 && value.ty.members().into_iter().all(|ty| matches!(ty, Type::Tuple(_) | Type::Row(_))) {
                // The tuple is a value too, so its classes are tried one after the other.
                let class = self.load(cx, &format!("class0@{}:{}", pos.line, pos.col), pos)?;
                let function = format!("_is_subclass_of_any{MODULE_MARK}_builtins");
                let found = self.call_directly(cx, &function, None, Some(Given::plain(vec![class, value])), pos)?;
                return Ok(Self::with_operands(operands, found));
            }
            let name = format!("class{i}@{}:{}", pos.line, pos.col);
            let ty = value.ty;
            let var = self.assign_value(cx, &name, &mut value, pos)?;
            operands.push((var, value));
            let Type::Function(functions) = ty else {
                return err(part.pos, format!("TypeError: issubclass() arg {} must be a class", if i == 0 { 1 } else { 2 }));
            };
            let mut choices = Vec::new();
            for info in functions.0 {
                let Some((class, _)) = self.class_by_id(cx, info.id, part.pos)? else {
                    return err(part.pos, format!("'{}' is not a class", info.name));
                };
                // Comparing is only needed if there are several.
                choices.push((class, (functions.0.len() > 1).then(|| (name.clone(), info.id))));
            }
            names.push(choices);
        }
        let find = |s: &Self, name: &str| s.classes.iter().find(|class| class.lookup == name).map(|class| class.info);
        let mut result = boolean(ExprKind::Bool(false));
        let mut wanted = names.into_iter();
        let classes = wanted.next().expect("the class itself is first");
        for (base, is_base) in wanted.flatten() {
            for (class, is_class) in &classes {
                let fits = match (find(self, class), find(self, &base)) {
                    (Some(class), Some(base)) => class.is_a(base),
                    (None, None) => *class == base || class == "bool" && base == "int",
                    _ => false,
                };
                if fits {
                    let mut both = boolean(ExprKind::Bool(true));
                    for (name, id) in [is_class, &is_base].into_iter().flatten() {
                        let first = Box::new(self.load(cx, name, pos)?);
                        let (_, value) = self.class_by_id(cx, *id, pos)?.expect("checked before");
                        let test = boolean(ExprKind::Compare { first, rest: vec![(ast::CompareOp::Eq, value)] });
                        both = boolean(ExprKind::And(Box::new(test), Box::new(both)));
                    }
                    result = boolean(ExprKind::Or(Box::new(both), Box::new(result)));
                }
            }
        }
        Ok(Self::with_operands(operands, result))
    }

    /// Types `isinstance` with the name of a class, or a tuple of them.
    fn is_instance_of(&mut self, cx: &mut Context, object: Expr, wanted: &ast::Expr, pos: Pos) -> Result<Expr> {
        let object = Box::new(object);
        let wanted = if let ast::ExprKind::Tuple(items) = &wanted.kind { &items[..] } else { std::slice::from_ref(wanted) };
        let (mut classes, mut otherwise) = (BTreeSet::new(), false);
        let mut names = Vec::new();
        for item in wanted {
            if let ast::ExprKind::Name(name) = &item.kind {
                classes.extend(self.classes.iter().filter(|class| self.is_made(class.info, name)).map(|class| class.info.0.id));
            }
            if let Some(class) = self.class_ref(cx, item) {
                classes.extend(self.family(class).into_iter().map(|class| class.0.id));
                if let Some(members) = self.protocol_members(class, item.pos)? {
                    if let Some(ty) = object.ty.members().into_iter().find(|ty| !matches!(ty, Type::Class(_)) && may_have(*ty, &members)) {
                        return err(item.pos, format!("isinstance() cannot tell whether {ty} has the members of the protocol '{}'", class.0.name));
                    }
                    let fits = |class: &&ClassData| members.iter().all(|name| self.has_member(class.info, name));
                    classes.extend(self.classes.iter().filter(fits).map(|class| class.info.0.id));
                }
                continue;
            }
            let ast::ExprKind::Name(name) = &item.kind else { return err(item.pos, "expected the name of a class") };
            if item.pos.in_library() && matches!(name.as_str(), "bytearray" | "memoryview") {
                // Nothing in the program makes one.
                continue;
            }
            if name == "object" {
                // Everything is one, also None.
                let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
                let always = boolean(ExprKind::Bool(true));
                if calls::is_loaded(&object) {
                    return Ok(always);
                }
                let evaluated = boolean(ExprKind::IsInstance { object, classes: Vec::new(), otherwise: false });
                return Ok(boolean(ExprKind::Or(Box::new(evaluated), Box::new(always))));
            }
            let name = &name[..];
            if name == "tuple" {
                classes.extend(self.classes.iter().filter(|class| class.info.0.is_named_tuple).map(|class| class.info.0.id));
            }
            if copies::is_copied(name) || name == "dict" {
                let original = if name == "dict" { copies::DICT } else { name };
                let copy = |class: &&ClassData| class.info.ancestors().any(|class| copies::original(&class.0.name) == Some(original));
                classes.extend(self.classes.iter().filter(copy).map(|class| class.info.0.id));
                if name != "dict" && name != "tuple" {
                    continue;
                }
            }
            // Until its decorators are typed, the name of a class says nothing.
            if !self.strict && self.classes.iter().any(|class| class.def.name == *name) {
                classes.extend(self.classes.iter().map(|class| class.info.0.id));
                continue;
            }
            let Some(result) = is_builtin(object.ty.some(), name) else {
                return err(item.pos, format!("'{name}' is not a class"));
            };
            otherwise |= result;
            names.push(name);
        }
        if object.ty.is_mixed() {
            let is = |ty| names.iter().any(|name| is_builtin(ty, name) == Some(true));
            return self.mixed_is_instance(cx, *object, classes.into_iter().collect(), is, pos);
        }
        if let Type::Class(class) = object.ty.some() {
            if !self.family(class).iter().any(|class| classes.contains(&class.0.id)) {
                classes.clear();
            } else if class.0.name == made_classes::MISSING && !matches!(object.ty, Type::Optional(_)) {
                // It only stands for a default, and is never None.
                (classes, otherwise) = (BTreeSet::new(), true);
            }
        }
        let kind = ExprKind::IsInstance { object, classes: classes.into_iter().collect(), otherwise };
        Ok(Expr { kind, ty: Type::Bool, pos })
    }

    /// The names that a class needs to be an instance of a protocol. `None` if the class is
    /// not a protocol.
    fn protocol_members(&self, class: Class, pos: Pos) -> Result<Option<Vec<String>>> {
        let marker = |class: Class, name: &str| self.classes[class.0.id].methods.get(name).map(|member| member.key.clone());
        if marker(class, PROTOCOL).is_some() {
            return err(pos, "TypeError: Instance and class checks can only be used with @runtime_checkable protocols");
        }
        if marker(class, RUNTIME_PROTOCOL).is_none() {
            return Ok(None);
        }
        let mut members = Vec::new();
        for class in class.ancestors() {
            let Some(key) = marker(class, RUNTIME_PROTOCOL).or_else(|| marker(class, PROTOCOL)) else { continue };
            for stmt in &self.functions[&key].def.body {
                if let ast::StmtKind::Return(Some(ast::Expr { kind: ast::ExprKind::Str(names), .. })) = &stmt.kind {
                    members.extend(names.split_whitespace().map(String::from));
                }
            }
        }
        Ok(Some(members))
    }

    /// Whether objects of exactly this class have something with this name.
    fn has_member(&self, class: Class, name: &str) -> bool {
        class.field(name).is_some() || self.find_member(class, name).is_some() || self.find_variable(class, name).is_some()
    }

    /// Specializes the methods that the runtime calls, for every class that the
    /// program creates objects of.
    pub(super) fn class_hooks(&mut self) -> Result<()> {
        for id in 0..self.classes.len() {
            if !self.classes[id].created {
                continue;
            }
            for (index, (name, ret)) in HOOKS.iter().enumerate() {
                let Some((owner, member)) = self.find_member(self.classes[id].info, name) else { continue };
                if *name == "__hash__" && !self.classes[id].info.0.is_hashable {
                    continue;
                }
                let key = match self.failing_hook(self.classes[id].info, name) {
                    Some(failing) => self.find_member(self.classes[id].info, failing).expect("it is generated too").1.key,
                    None => member.key,
                };
                let pos = self.functions[&key].pos;
                let is_comparison = matches!(*name, "__eq__" | "__lt__" | "__le__" | "__gt__" | "__ge__");
                let mut types = vec![Type::Class(owner)];
                if is_comparison {
                    types.push(Type::Class(self.comparison_operand(owner, name)));
                }
                let Some(function) = self.specialize(&key, types, pos)? else { continue };
                let found = self.instances[function].ret;
                let returns = !self.instances[function].never_returns;
                if returns && found != *ret && (self.strict || found != Type::Unknown) {
                    return err(pos, format!("'{}.{name}' must return {ret}, not {found}", owner.0.name));
                }
                self.hooks.insert((id, index), function);
            }
        }
        Ok(())
    }

    /// What a comparison method accepts as its second operand: objects of the
    /// topmost class that defines the method too.
    pub(super) fn comparison_operand(&self, owner: Class, name: &str) -> Class {
        let defines = |class: &Class| self.classes[class.0.id].methods.contains_key(name);
        owner.ancestors().filter(defines).last().unwrap_or(owner)
    }

    pub(super) fn class_layouts(&self) -> Vec<ClassLayout> {
        let layout = |class: &ClassData| {
            let hook = |(index, (name, _)): (usize, &(&str, Type))| {
                let function = *self.hooks.get(&(class.info.0.id, index))?;
                let owner = self.find_method(class.info, name)?;
                // What the library and the compiler write does not expect None.
                let source = self.find_member(class.info, name).and_then(|(_, member)| self.functions.get(&member.key));
                let is_written = source.is_some_and(|source| !source.pos.in_library() && source.pos != self.classes[owner.0.id].pos);
                let takes_none = if is_written && name.ends_with("__") && self.instances[function].args.len() == 2 { typed::TAKES_NONE } else { 0 };
                Some((index, function, self.comparison_operand(owner, name).0.id | takes_none))
            };
            let hooks = HOOKS.iter().enumerate().filter_map(hook).collect();
            ClassLayout { info: class.info, hooks, equality: self.equality_of(class.info) }
        };
        self.classes.iter().map(layout).collect()
    }

    /// Reports code that was not checked, because nothing uses it.
    pub(super) fn class_warnings(&self) -> Vec<(Pos, String)> {
        let used = |key: &str| self.instances.iter().any(|instance| instance.name == key);
        let mut warnings = Vec::new();
        for class in self.classes.iter().filter(|class| class.pos.line != 0) {
            let name = &class.def.name;
            if self.local_classes.get(name).is_some_and(|class| !used(&class.parent) && !self.local_classes.contains_key(&class.parent)) {
                continue;
            }
            let family = self.family(class.info);
            if class.methods.contains_key(TUPLE) {
                // Nobody wrote its methods.
                continue;
            }
            let is_protocol = [PROTOCOL, RUNTIME_PROTOCOL].iter().any(|name| class.methods.contains_key(*name));
            if class.methods.contains_key(made_classes::ABSTRACT) || is_protocol {
                continue;
            }
            // The loader gives the methods that it adds the position of the class.
            let own = |(key, source): &(&String, &Source)| {
                source.class == Some(class.info.0.id) && !key.contains('@') && source.pos != class.pos && !source.def.name.starts_with("_dataclass_")
                    && !special::is_added(&source.def.name) && !class.variables.contains(&format!("{}{}", special::DESCRIPTOR, source.def.name))
            };
            // Calls of some methods use a copy.
            let used = |key: &str| {
                used(key) || special::copies_of(last_part(key)).iter().any(|copy| {
                    let start = format!("{name}.{copy}");
                    self.instances.iter().any(|instance| instance.name.starts_with(&start))
                })
            };
            let mut methods: Vec<(&String, &Source)> = self.functions.iter().filter(own).collect();
            methods.sort_by_key(|(_, source)| (source.pos.line, source.pos.col));
            let created = family.iter().any(|class| self.classes[class.0.id].created);
            if !created && !methods.iter().any(|(key, _)| used(key)) {
                // Some classes only hold variables or other classes.
                if !methods.is_empty() || class.def.body.iter().all(|stmt| matches!(stmt.kind, ast::StmtKind::Pass)) {
                    let text = format!("no object of class '{name}' is ever created, so its methods were not type-checked or compiled");
                    warnings.push((class.pos, text));
                }
                continue;
            }
            for (key, source) in methods {
                let method = &source.def.name;
                let overridden = family.iter().any(|c| *c != class.info && self.find_method(*c, method) != Some(class.info));
                if !used(key) && !overridden && !class_variables::is_made(&source.def) {
                    let text = format!("method '{name}.{method}' is never called, so it was not type-checked or compiled");
                    warnings.push((source.pos, text));
                }
            }
        }
        warnings
    }
}

/// The name of the method for an operator, without the underscores.
pub(super) fn operator_name(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "add",
        BinaryOp::Sub => "sub",
        BinaryOp::Mul => "mul",
        BinaryOp::MatMul => "matmul",
        BinaryOp::Div => "truediv",
        BinaryOp::FloorDiv => "floordiv",
        BinaryOp::Mod => "mod",
        BinaryOp::Pow => "pow",
        BinaryOp::BitAnd => "and",
        BinaryOp::BitOr => "or",
        BinaryOp::BitXor => "xor",
        BinaryOp::Shl => "lshift",
        BinaryOp::Shr => "rshift",
    }
}
