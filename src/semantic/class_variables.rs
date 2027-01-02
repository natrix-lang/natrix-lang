//! Variables of classes that are defined in functions.
//!
//! Each call of the function makes another class in Python, with variables of its own. There
//! is only one here, so variables that can differ move to an object that each call makes:
//! `C.count` becomes an attribute of it, and `self.count` a property that reads that.
//! The methods, objects and values of the class keep the object like any other variable of
//! the function around them.

use super::special::*;
use super::*;
use ast::{ClassDef, ExprKind as E, FunctionDef, StmtKind as S};

/// How the name of the variable with the object ends. The first part is the class.
const HOLDER: &str = "9";

/// Whether a function that a class captures something from has such an object.
pub(super) fn is_holder(name: &str) -> bool {
    name.rsplit_once(VERSION_MARK).is_some_and(|(_, number)| number == HOLDER)
}

/// Whether a method only reads a variable that moved.
pub(super) fn is_made(def: &FunctionDef) -> bool {
    let [ast::Stmt { kind: S::Return(Some(value)), .. }] = &def.body[..] else { return false };
    matches!(&value.kind, E::Attribute { object, .. } if matches!(&object.kind, E::Name(name) if is_holder(name)))
}

/// Changes a program that needs it. `None` if it does not. Warns about classes that still
/// share variables between the calls.
pub(super) fn expand(module: &ast::Module, warnings: &mut Vec<(Pos, String)>) -> Option<ast::Module> {
    fn has_local(body: &[ast::Stmt], is_inner: bool) -> bool {
        body.iter().any(|stmt| match &stmt.kind {
            S::FunctionDef(def) => has_local(&def.body, true),
            S::ClassDef(def) => is_inner && def.body.iter().any(|stmt| matches!(stmt.kind, S::Assign { .. })) || has_local(&def.body, is_inner),
            _ => stmt.parts().1.into_iter().any(|block| has_local(block, is_inner)),
        })
    }
    if !has_local(&module.body, false) {
        return None;
    }
    let mut new = module.clone();
    let repeated = Repeated::new(&mut new.body);
    name_own_class(&mut new.body);
    // These can be variables of an object, or are found in ways that this does not change.
    let mut excluded = HashSet::new();
    each_expr(&mut new.body, &mut |e| {
        if let E::Attribute { object, name } = &e.kind {
            let is_class = match &object.kind {
                E::Call { function, .. } => function == "type",
                E::Attribute { name, .. } => name == "__class__",
                E::Name(name) => name == "cls",
                _ => false,
            };
            if is_class {
                excluded.insert(name.clone());
            }
        }
    });
    let mut made = Vec::new();
    functions(&mut new.body, &excluded, &mut made, &mut |function, class, pos| {
        if !repeated.contains(function) {
            return;
        }
        if let Some(variable) = shared_variable(class, pos, function) {
            warnings.push((pos, format!(
                "each call of '{}' makes another class '{}' in Python, but here they all share its variable '{variable}'; keep it in the objects instead",
                function.name, class.name
            )));
        }
    });
    if made.is_empty() {
        return None;
    }
    new.body.splice(0..0, made);
    Some(new)
}

/// The uses of functions in a program: for each name, how many there are, the function around
/// the last one, and whether that is in a loop.
struct Repeated(HashMap<String, (usize, Option<String>, bool)>);

impl Repeated {
    fn new(body: &mut [ast::Stmt]) -> Repeated {
        fn see(body: &mut [ast::Stmt], around: Option<&str>, in_loop: bool, out: &mut Repeated) {
            for item in body {
                match &mut item.kind {
                    S::FunctionDef(def) => {
                        let name = def.name.clone();
                        see(&mut def.body, Some(&name), false, out);
                    }
                    S::ClassDef(def) => see(&mut def.body, around, in_loop, out),
                    kind => {
                        let in_loop = in_loop || matches!(kind, S::For { .. } | S::While { .. });
                        for e in kind.exprs_mut() {
                            let mut inside = [stmt(S::Expr(e.clone()), e.pos)];
                            each_expr(&mut inside, &mut |e| {
                                // What a lambda or comprehension does can happen often.
                                let again = matches!(e.kind, E::Lambda(_) | E::Comprehension { .. } | E::Generator { .. });
                                if again {
                                    let mut parts = [stmt(S::Expr(e.clone()), e.pos)];
                                    each_expr(&mut parts, &mut |e| out.add(e, around, true));
                                }
                                out.add(e, around, in_loop);
                            });
                        }
                        kind.blocks_mut().into_iter().for_each(|block| see(block, around, in_loop, out));
                    }
                }
            }
        }
        let mut out = Repeated(HashMap::new());
        see(body, None, false, &mut out);
        out
    }

    fn add(&mut self, e: &ast::Expr, around: Option<&str>, in_loop: bool) {
        let (E::Call { function: name, .. } | E::Name(name) | E::Attribute { name, .. } | E::MethodCall { method: name, .. }) = &e.kind else { return };
        let known = self.0.entry(name.clone()).or_default();
        *known = (known.0 + 1, around.map(str::to_string), known.2 || in_loop);
    }

    /// Whether a function can run more than once, as far as names tell.
    fn contains(&self, function: &FunctionDef) -> bool {
        let mut name = &function.name;
        let mut seen = HashSet::new();
        loop {
            match self.0.get(name) {
                None => return false,
                Some((1, around, false)) => match around {
                    None => return false,
                    Some(around) if seen.insert(name) => name = around,
                    _ => return true,
                },
                _ => return true,
            }
        }
    }
}

/// A variable of a class that differs between the calls of the function around it in Python.
fn shared_variable(class: &ClassDef, pos: Pos, function: &FunctionDef) -> Option<String> {
    let mut of_function: HashSet<String> = function.params.iter().map(|param| param.name.clone()).collect();
    assigned_names(&function.body, &mut of_function);
    let differs = |value: &ast::Expr| {
        let mut found = matches!(value.kind, E::List(_) | E::Dict(_) | E::Set(_) | E::SetOf(_) | E::Comprehension { .. });
        found |= matches!(&value.kind, E::Call { function, .. } if ["list", "dict", "set", "defaultdict", "deque", "Counter"].contains(&function.as_str()));
        each_expr(&mut [stmt(S::Expr(value.clone()), value.pos)], &mut |e| {
            found |= matches!(&e.kind, E::Name(name) | E::Call { function: name, .. } if of_function.contains(name));
        });
        found
    };
    let mut names = HashSet::new();
    for item in &class.body {
        if let S::Assign { name, value, .. } = &item.kind {
            if !name.starts_with("__") && differs(value) {
                return Some(shown(name));
            }
            names.insert(name.clone());
        }
        // Loops and the like.
        if let Some(S::Assign { name, .. }) = item.parts().1.into_iter().flatten().map(|stmt| &stmt.kind).find(|kind| matches!(kind, S::Assign { value, .. } if differs(value))) {
            return Some(shown(name));
        }
        // The defaults of a dataclass.
        if let (S::FunctionDef(def), true) = (&item.kind, item.pos == pos) {
            if let Some(param) = def.params.iter().find(|param| param.default.as_ref().is_some_and(&differs)) {
                return Some(shown(&param.name));
            }
        }
    }
    let mut names: Vec<&String> = names.iter().collect();
    names.sort();
    names.into_iter().find(|name| assigned_to_class(&function.body, &class.name, name)).cloned()
}

/// The name of a variable, also of one that the compiler made for the default of a field.
fn shown(name: &str) -> String {
    let Some(rest) = name.strip_prefix(made_classes::DEFAULT) else { return name.to_string() };
    // The class and a number come first.
    let number = rest.split('_').position(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()));
    rest.split('_').skip(number.map_or(0, |at| at + 1)).collect::<Vec<_>>().join("_")
}

fn assigned_to_class(body: &[ast::Stmt], class: &str, name: &str) -> bool {
    exceptions::any_statement(body, &|stmt| match &stmt.kind {
        S::AssignAttribute { object, name: known, .. } | S::AugAssignAttribute { object, name: known, .. } => {
            known == name && (is_class_of(object, None) || matches!(&object.kind, E::Name(name) if name == "cls" || name == class))
        }
        _ => false,
    })
}

/// Whether an expression is `type(object)` or `object.__class__`.
fn is_class_of(e: &ast::Expr, object: Option<&str>) -> bool {
    let fits = |e: &ast::Expr| object.is_none_or(|object| matches!(&e.kind, E::Name(name) if name == object));
    match &e.kind {
        E::Call { function, args, keywords } => function == "type" && keywords.is_empty() && matches!(&args[..], [only] if fits(only)),
        E::Attribute { object, name } => name == "__class__" && fits(object),
        _ => false,
    }
}

/// In the methods of a class in a function that no other class has as its base, `type(self)`
/// is the class itself.
fn name_own_class(body: &mut [ast::Stmt]) {
    let mut bases = HashSet::new();
    fn collect(body: &[ast::Stmt], bases: &mut HashSet<String>) {
        for stmt in body {
            match &stmt.kind {
                S::ClassDef(def) => {
                    bases.extend(def.bases.iter().map(|(name, _)| name.clone()));
                    collect(&def.body, bases);
                }
                S::FunctionDef(def) => collect(&def.body, bases),
                _ => stmt.parts().1.into_iter().for_each(|block| collect(block, bases)),
            }
        }
    }
    collect(body, &mut bases);
    fn targets(body: &mut [ast::Stmt], variables: &HashSet<String>, this: &str, class: &str) {
        for stmt in body {
            match &mut stmt.kind {
                S::AssignAttribute { object, name, .. } | S::AugAssignAttribute { object, name, .. } if variables.contains(name) && is_class_of(object, Some(this)) => {
                    object.kind = E::Name(class.into());
                }
                S::FunctionDef(FunctionDef { body, .. }) => targets(body, variables, this, class),
                kind => kind.blocks_mut().into_iter().for_each(|block| targets(block, variables, this, class)),
            }
        }
    }
    fn change(body: &mut [ast::Stmt], is_inner: bool, bases: &HashSet<String>) {
        for stmt in body {
            match &mut stmt.kind {
                S::FunctionDef(def) => change(&mut def.body, true, bases),
                S::ClassDef(def) => {
                    change(&mut def.body, is_inner, bases);
                    if !is_inner || bases.contains(&def.name) {
                        continue;
                    }
                    let variables = def.body.iter().filter_map(|item| match &item.kind {
                        S::Assign { name, .. } => Some(name.clone()),
                        _ => None,
                    });
                    let variables: HashSet<String> = variables.collect();
                    for item in &mut def.body {
                        let S::FunctionDef(method) = &mut item.kind else { continue };
                        let is_plain = method.decorators.iter().all(|e| matches!(&e.kind, E::Name(name) if name == "property"));
                        let Some(this) = method.params.first().map(|param| param.name.clone()).filter(|_| is_plain) else { continue };
                        let mut known: HashSet<String> = method.params.iter().skip(1).map(|param| param.name.clone()).collect();
                        assigned_names(&method.body, &mut known);
                        if known.contains(&this) || known.contains(&def.name) || known.contains("type") {
                            continue;
                        }
                        each_expr(&mut method.body, &mut |e| {
                            if let E::Attribute { object, name } = &mut e.kind {
                                if variables.contains(name) && is_class_of(object, Some(&this)) {
                                    object.kind = E::Name(def.name.clone());
                                }
                            }
                        });
                        targets(&mut method.body, &variables, &this, &def.name);
                    }
                }
                kind => kind.blocks_mut().into_iter().for_each(|block| change(block, is_inner, bases)),
            }
        }
    }
    change(body, false, &bases);
}

/// Gets a function, and a class in it that keeps its variables, with its place.
type Kept<'a> = &'a mut dyn FnMut(&FunctionDef, &ClassDef, Pos);

fn functions(body: &mut [ast::Stmt], excluded: &HashSet<String>, made: &mut Vec<ast::Stmt>, kept: Kept) {
    for stmt in body {
        match &mut stmt.kind {
            S::FunctionDef(def) => {
                // Inner functions first: their classes belong to them.
                functions(&mut def.body, excluded, made, kept);
                in_function(def, excluded, made, kept);
            }
            S::ClassDef(def) => functions(&mut def.body, excluded, made, kept),
            kind => kind.blocks_mut().into_iter().for_each(|block| functions(block, excluded, made, kept)),
        }
    }
}

fn in_function(def: &mut FunctionDef, excluded: &HashSet<String>, made: &mut Vec<ast::Stmt>, kept: Kept) {
    let mut found: Vec<(ClassDef, Pos)> = Vec::new();
    fn find(body: &[ast::Stmt], out: &mut Vec<(ClassDef, Pos)>) {
        for stmt in body {
            match &stmt.kind {
                S::ClassDef(def) => out.push((def.clone(), stmt.pos)),
                S::FunctionDef(_) => {}
                _ => stmt.parts().1.into_iter().for_each(|block| find(block, out)),
            }
        }
    }
    find(&def.body, &mut found);
    for (class, pos) in found {
        let Some(moved) = variables(&class, pos, &def.body, excluded) else {
            kept(def, &class, pos);
            continue;
        };
        let holder = format!("{}{VERSION_MARK}{HOLDER}", class.name);
        let holder_class = format!("_Variables{}{MODULE_MARK}_special", made.len());
        let empty = ClassDef {
            name: holder_class.clone(),
            bases: Vec::new(),
            made_base: None,
            options: Vec::new(),
            has_more: false,
            body: vec![stmt(S::Pass, pos)],
            decorators: Vec::new(),
        };
        made.push(stmt(S::ClassDef(empty), pos));
        move_out(&mut def.body, &class.name, &moved, &holder, &holder_class);
    }
}

/// The variables of a class to move. `None` if there are none, or if it is not possible.
fn variables(class: &ClassDef, pos: Pos, function: &[ast::Stmt], excluded: &HashSet<String>) -> Option<Vec<String>> {
    if !class.decorators.is_empty() || !class.options.is_empty() || class.made_base.is_some() {
        return None;
    }
    let is_plain = |base: &str| base == "object" || !base.contains([MODULE_MARK, '=']) && base.starts_with(|c: char| c.is_alphabetic() || c == '_');
    if !class.bases.iter().all(|(base, _)| is_plain(base)) || class.bases.iter().any(|(base, _)| base == "type") {
        return None;
    }
    let (mut names, mut values) = (Vec::new(), Vec::new());
    for item in &class.body {
        match &item.kind {
            S::Assign { name, value, .. } => {
                if name.starts_with("__") || name.contains(['@', VERSION_MARK, ' ']) || names.contains(name) {
                    return None;
                }
                names.push(name.clone());
                values.push(value);
            }
            // The compiler added it, so this is a dataclass, an enum or the like.
            S::FunctionDef(_) if item.pos == pos => return None,
            S::FunctionDef(def) if names.contains(&def.name) => return None,
            S::FunctionDef(_) | S::Pass | S::Expr(ast::Expr { kind: E::Str(_), .. }) => {}
            _ => return None,
        }
    }
    let is_class = |name: &str| name == class.name;
    let (mut all, mut others) = (HashSet::new(), HashSet::new());
    classes::attribute_targets(function, &|_| false, &mut all);
    classes::attribute_targets(function, &is_class, &mut others);
    let changed = |name: &String| all.contains(name) && !others.contains(name) || others.contains(name) && assigned_through(function, &class.name, name);
    if names.iter().all(|name| !changed(name)) && values.iter().all(|value| calls::is_constant(value)) {
        return None;
    }
    // An object with a variable of its own hides that of the class.
    if names.iter().any(|name| others.contains(name) || excluded.contains(name)) {
        return None;
    }
    Some(names)
}

fn assigned_through(body: &[ast::Stmt], class: &str, name: &str) -> bool {
    exceptions::any_statement(body, &|stmt| match &stmt.kind {
        S::AssignAttribute { object, name: known, .. } | S::AugAssignAttribute { object, name: known, .. } => {
            known == name && matches!(&object.kind, E::Name(name) if name == class)
        }
        _ => false,
    })
}

fn move_out(body: &mut Vec<ast::Stmt>, class: &str, names: &[String], holder: &str, holder_class: &str) {
    let replace = |body: &mut [ast::Stmt]| {
        each_expr(body, &mut |e| {
            if let E::Attribute { object, name } = &mut e.kind {
                if names.contains(name) && matches!(&object.kind, E::Name(name) if name == class) {
                    object.kind = E::Name(holder.into());
                }
            }
        });
    };
    fn targets(body: &mut [ast::Stmt], change: &dyn Fn(&mut ast::Expr, &str)) {
        for stmt in body {
            match &mut stmt.kind {
                S::AssignAttribute { object, name, .. } | S::AugAssignAttribute { object, name, .. } => change(object, name),
                S::FunctionDef(FunctionDef { body, .. }) | S::ClassDef(ClassDef { body, .. }) => targets(body, change),
                kind => kind.blocks_mut().into_iter().for_each(|block| targets(block, change)),
            }
        }
    }
    replace(body);
    targets(body, &|object, name| {
        if names.iter().any(|known| known == name) && matches!(&object.kind, E::Name(name) if name == class) {
            object.kind = E::Name(holder.into());
        }
    });
    fn split(body: &mut Vec<ast::Stmt>, class: &str, names: &[String], holder: &str, holder_class: &str) -> bool {
        for at in 0..body.len() {
            let pos = body[at].pos;
            match &mut body[at].kind {
                S::ClassDef(def) if def.name == class => {
                    let (mut before, mut rest) = (Vec::new(), Vec::new());
                    before.push(stmt(S::Assign { name: holder.into(), annotation: None, value: call(holder_class, Vec::new(), pos) }, pos));
                    for item in std::mem::take(&mut def.body) {
                        let at = item.pos;
                        let S::Assign { name: variable, annotation, mut value } = item.kind else {
                            rest.push(item);
                            continue;
                        };
                        // Names in the body of a class are its variables first.
                        let mut inside = [stmt(S::Expr(value), at)];
                        each_expr(&mut inside, &mut |e| {
                            if let E::Name(known) = &e.kind {
                                if names.contains(known) && known != &variable {
                                    *e = attribute(name(holder, at), &known.clone(), at);
                                }
                            }
                        });
                        let [ast::Stmt { kind: S::Expr(new), .. }] = inside else { unreachable!("made above") };
                        value = new;
                        before.push(stmt(S::AssignAttribute { object: name(holder, at), name: variable.clone(), annotation, value }, at));
                        let reads = vec![returns(attribute(name(holder, at), &variable, at))];
                        rest.push(method(&variable, &["self"], vec![name("property", at)], reads, at));
                    }
                    def.body = rest;
                    body.splice(at..at, before);
                    return true;
                }
                S::FunctionDef(_) | S::ClassDef(_) => {}
                kind => {
                    if kind.blocks_mut().into_iter().any(|block| split(block, class, names, holder, holder_class)) {
                        return true;
                    }
                }
            }
        }
        false
    }
    split(body, class, names, holder, holder_class);
}
