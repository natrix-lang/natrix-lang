//! Metaclasses, which this turns into what the analysis already knows, before it starts.
//!
//! All classes are known when the program is compiled, so nothing has to make them:
//!
//! - A metaclass stays as a class that holds variables and static methods. Its other methods
//!   become class methods of the classes that use it, see [`Expansion::copies`].
//! - Statements after such a class call what was `__new__` and `__init__`, see
//!   [`super::special::MADE`]. By then the class exists, so `super().__new__(...)` is the class.
//! - What was `__call__` decides what `Class(...)` does, as [`MAKE`] does for classes with
//!   `__new__`. There, `super().__call__(...)` is [`PLAIN`].
//! - `len(Class)`, `Class[key]` and the like become calls of class methods.

use super::special::*;
use super::*;
use ast::{ClassDef, ExprKind as E, FunctionDef, StmtKind as S, METACLASS};

/// Before the names of the methods that have a meaning for Python.
pub(super) const META: &str = "__meta_";

/// Those that are supported.
const SPECIAL: &[&str] =
    &["__new__", "__init__", "__call__", "__len__", "__iter__", "__getitem__", "__setitem__", "__contains__", "__repr__", "__str__", "__instancecheck__", "__bool__"];

/// Functions that go through all items of an argument.
const ITERATING: &[&str] = &["list", "tuple", "set", "frozenset", "sorted", "sum", "min", "max", "any", "all", "iter", "enumerate", "zip", "map", "filter", "reversed"];

const ABC_META: &str = "ABCMeta\u{a6}abc";

struct Meta {
    /// Itself and the metaclasses that it derives from.
    order: Vec<String>,
    methods: HashMap<String, FunctionDef>,
    variables: HashMap<String, ast::Expr>,
}

struct Expansion {
    metas: HashMap<String, Meta>,
    /// The metaclass of each class that has one.
    users: HashMap<String, String>,
    /// The names that classes with a metaclass define themselves.
    own: HashMap<String, HashSet<String>>,
    /// Variables of metaclasses that are also assigned through a class.
    assigned: HashSet<String>,
    copies: u32,
}

fn is_meta_base(name: &str) -> bool {
    name == "type" || name == ABC_META
}

fn short(name: &str) -> &str {
    name.trim_start_matches('_').trim_end_matches('_')
}

/// Replaces the metaclasses of a program. `None` if it has none.
pub(super) fn expand(module: &ast::Module) -> Result<Option<ast::Module>> {
    let uses = |stmt: &ast::Stmt| matches!(&stmt.kind, S::ClassDef(def) if def.bases.iter().any(|(base, _)| base == "type" || base.starts_with(METACLASS)));
    if !exceptions::any_statement(&module.body, &uses) {
        return Ok(None);
    }
    let mut module = module.clone();
    let mut expansion = Expansion { metas: HashMap::new(), users: HashMap::new(), own: HashMap::new(), assigned: HashSet::new(), copies: 0 };
    expansion.collect(&module.body)?;
    expansion.operations(&mut module.body, None)?;
    expansion.block(&mut module.body)?;
    Ok(Some(module))
}

impl Expansion {
    fn collect(&mut self, body: &[ast::Stmt]) -> Result<()> {
        for stmt in body {
            if let S::ClassDef(def) = &stmt.kind {
                let parent = def.bases.iter().find(|(base, _)| is_meta_base(base) || self.metas.contains_key(base));
                if let Some((parent, _)) = parent.filter(|_| !def.name.contains(ABC_META) && def.name != "ABCMeta") {
                    self.metaclass(def, parent)?;
                } else {
                    let given = def.bases.iter().find_map(|(base, pos)| Some((base.strip_prefix(METACLASS)?, *pos)));
                    if let Some((name, pos)) = given {
                        if !self.metas.contains_key(name) {
                            return err(pos, format!("the metaclass '{name}' must be a class of the program that derives from 'type'"));
                        }
                    }
                    let inherited = def.bases.iter().find_map(|(base, _)| self.users.get(base).cloned());
                    if let Some(meta) = given.map(|(name, _)| name.to_string()).or(inherited) {
                        self.users.insert(def.name.clone(), meta);
                        let mut names = HashSet::new();
                        assigned_names(&def.body, &mut names);
                        names.extend(def.body.iter().filter_map(|stmt| match &stmt.kind {
                            S::FunctionDef(FunctionDef { name, .. }) | S::ClassDef(ClassDef { name, .. }) => Some(name.clone()),
                            _ => None,
                        }));
                        for (base, _) in &def.bases {
                            names.extend(self.own.get(base).cloned().into_iter().flatten());
                        }
                        self.own.insert(def.name.clone(), names);
                    }
                }
            }
            let inner = if let S::FunctionDef(def) = &stmt.kind { vec![&def.body[..]] } else { stmt.parts().1 };
            inner.into_iter().try_for_each(|block| self.collect(block))?;
        }
        Ok(())
    }

    fn metaclass(&mut self, def: &ClassDef, parent: &str) -> Result<()> {
        let (mut methods, mut variables) = (HashMap::new(), HashMap::new());
        for item in &def.body {
            match &item.kind {
                S::FunctionDef(method) => {
                    let name = &method.name;
                    if name.starts_with("__") && name.ends_with("__") && !SPECIAL.contains(&&name[..]) {
                        return err(item.pos, format!("the special method '{name}' of a metaclass is not supported"));
                    }
                    if is_instance_method(method) {
                        methods.insert(name.clone(), method.clone());
                    }
                }
                S::Assign { name, value, .. } => {
                    variables.insert(name.clone(), value.clone());
                }
                _ => {}
            }
        }
        let mut order = vec![def.name.clone()];
        if let Some(parent) = self.metas.get(parent) {
            order.extend(parent.order.iter().cloned());
        }
        for method in methods.values() {
            let Some(first) = method.params.first() else { continue };
            let is_class = |name: &str| name == first.name;
            let body = [stmt(S::FunctionDef(method.clone()), Pos::default())];
            classes_assigned(&body, &is_class, &mut self.assigned);
        }
        self.metas.insert(def.name.clone(), Meta { order, methods, variables });
        Ok(())
    }

    /// The method of a metaclass or of one that it derives from, with its place among these.
    fn method(&self, meta: &str, name: &str, from: usize) -> Option<(usize, &FunctionDef)> {
        let order = &self.metas[meta].order;
        (from..order.len()).find_map(|at| Some((at, self.metas[&order[at]].methods.get(name)?)))
    }

    fn has(&self, meta: &str, name: &str) -> bool {
        self.method(meta, name, 0).is_some()
    }

    /// The metaclass with a variable that `class.name` finds.
    fn variable(&self, meta: &str, name: &str) -> Option<&String> {
        if self.assigned.contains(name) {
            return None;
        }
        self.metas[meta].order.iter().find(|meta| self.metas[*meta].variables.contains_key(name))
    }

    fn block(&mut self, body: &mut Vec<ast::Stmt>) -> Result<()> {
        for stmt in body {
            let pos = stmt.pos;
            match &mut stmt.kind {
                S::ClassDef(def) if self.metas.contains_key(&def.name) => {
                    def.bases.retain(|(base, _)| !is_meta_base(base));
                    def.body.retain(|stmt| !matches!(&stmt.kind, S::FunctionDef(method) if is_instance_method(method)));
                    if def.body.is_empty() {
                        def.body.push(ast::Stmt { kind: S::Pass, pos });
                    }
                }
                S::ClassDef(def) => {
                    self.block(&mut def.body)?;
                    if let Some(meta) = self.users.get(&def.name).cloned() {
                        self.class(def, &meta, pos)?;
                    }
                }
                S::FunctionDef(def) => self.block(&mut def.body)?,
                kind => kind.blocks_mut().into_iter().try_for_each(|block| self.block(block))?,
            }
        }
        Ok(())
    }

    fn class(&mut self, def: &mut ClassDef, meta: &str, pos: Pos) -> Result<()> {
        let inherits = def.bases.iter().any(|(base, _)| self.users.get(base).is_some_and(|known| known == meta));
        def.bases.retain(|(base, _)| !base.starts_with(METACLASS));
        let space = self.namespace(def, meta, pos);
        if !inherits {
            self.copies(def, meta, pos)?;
        }
        let bases = def.bases.iter().filter(|(base, _)| base != "object" && !base.starts_with(ast::OPTION)).map(|(base, at)| self::name(base, *at)).collect();
        let args = vec![text(semantic_name(&def.name), pos), ast::Expr { kind: E::Tuple(bases), pos }, space];
        let mut after = Vec::new();
        let mut takes = false;
        for method in ["__new__", "__init__"] {
            let Some((_, known)) = self.method(meta, method, 0) else { continue };
            let more = known.params.len() > 4;
            takes |= more;
            let keywords = if more { def.options.clone() } else { Vec::new() };
            let object = Box::new(self::name(&def.name, pos));
            let call = E::MethodCall { object, method: format!("{META}{}", short(method)), args: args.clone(), keywords };
            after.push(stmt(S::Expr(ast::Expr { kind: call, pos }), pos));
        }
        if takes {
            def.options.clear();
        }
        if !after.is_empty() {
            def.body.push(stmt(S::If { condition: text(MADE, pos), body: after, else_body: Vec::new() }, pos));
        }
        Ok(())
    }

    /// The dict that Python gives to the metaclass, as far as it is used.
    fn namespace(&self, def: &ClassDef, meta: &str, pos: Pos) -> ast::Expr {
        let mut items = Vec::new();
        let (mut used, mut values) = (false, false);
        for method in ["__new__", "__init__"] {
            for known in self.metas[meta].order.iter().filter_map(|meta| self.metas[meta].methods.get(method)) {
                let Some(param) = known.params.get(3) else { continue };
                let (own, full) = uses_of(&known.body, &param.name);
                used |= own;
                values |= full;
            }
        }
        if used {
            items.push((text("__module__", pos), text("__main__", pos)));
            items.push((text("__qualname__", pos), text(semantic_name(&def.name), pos)));
            for item in &def.body {
                let name = match &item.kind {
                    S::Assign { name, .. } => name,
                    S::FunctionDef(def) => &def.name,
                    S::ClassDef(def) => &def.name,
                    _ => continue,
                };
                if items.iter().any(|(known, _)| known.kind == E::Str(name.clone())) {
                    continue;
                }
                let value = attribute(self::name(&def.name, pos), name, pos);
                items.push((text(name, pos), value));
            }
            if !values {
                items.iter_mut().for_each(|(_, value)| value.kind = E::Bool(true));
            }
        }
        ast::Expr { kind: E::Dict(items), pos }
    }

    /// Gives a class the methods of its metaclass.
    fn copies(&mut self, def: &mut ClassDef, meta: &str, pos: Pos) -> Result<()> {
        // The methods to copy, with the place of their metaclass and the new name.
        let mut waiting: Vec<(usize, String, String)> = Vec::new();
        let mut names: Vec<String> = self.metas[meta].order.iter().flat_map(|meta| self.metas[meta].methods.keys().cloned()).collect();
        names.sort();
        names.dedup();
        for name in names {
            let (at, method) = self.method(meta, &name, 0).expect("collected above");
            let is_property = method.decorators.iter().any(|decorator| decorator.dotted().as_deref() == Some("property"));
            let new = match &name[..] {
                "__call__" => MAKE.to_string(),
                special if SPECIAL.contains(&special) => format!("{META}{}", short(special)),
                _ if self.own.get(&def.name).is_some_and(|own| own.contains(&name)) => continue,
                _ if is_property => format!("{CLASS_GET}{name}"),
                _ => name.clone(),
            };
            waiting.push((at, name, new));
        }
        let mut done = HashSet::new();
        while let Some((at, name, new)) = waiting.pop() {
            if !done.insert(new.clone()) {
                continue;
            }
            self.copies += 1;
            let mut copy = self.metas[&self.metas[meta].order[at]].methods[&name].clone();
            let more = self.adapt(&mut copy, meta, at, &name)?;
            move_functions(&mut copy.body, 2000 + self.copies % 2000);
            copy.name = new;
            copy.decorators.retain(|decorator| decorator.dotted().as_deref() != Some("property"));
            copy.decorators.insert(0, self::name("classmethod", pos));
            def.body.push(stmt(S::FunctionDef(copy), pos));
            waiting.extend(more);
        }
        for (name, value) in self.metas[meta].order.iter().rev().flat_map(|meta| &self.metas[meta].variables) {
            if self.assigned.contains(name) && !self.own[&def.name].contains(name) {
                let assign = S::Assign { name: name.clone(), annotation: None, value: value.clone() };
                def.body.retain(|stmt| !matches!(&stmt.kind, S::Assign { name: known, .. } if known == name));
                def.body.insert(0, stmt(assign, pos));
            }
        }
        Ok(())
    }

    /// Changes the method `which` of the metaclass at `at` to one that gets the class.
    /// Gives the methods of base classes that it needs.
    fn adapt(&self, def: &mut FunctionDef, meta: &str, at: usize, which: &str) -> Result<Vec<(usize, String, String)>> {
        let Some(receiver) = def.params.first().map(|param| param.name.clone()) else { return Ok(Vec::new()) };
        let is_new = which == "__new__";
        let space = def.params.get(3).map(|param| param.name.clone()).unwrap_or_default();
        let (mut more, mut failed) = (Vec::new(), None);
        let place = self.metas[meta].order[at].clone();
        each_expr(&mut def.body, &mut |e| {
            let pos = e.pos;
            let E::MethodCall { object, method, args, keywords } = &mut e.kind else { return };
            let of_type = matches!(&object.kind, E::Name(name) if name == "type") && method.starts_with("__");
            if !is_super(object) && !of_type {
                return;
            }
            if method == "__new__" {
                let given = |at: usize, wanted: usize| match (args.get(at), def.params.get(wanted)) {
                    (Some(ast::Expr { kind: E::Name(name), .. }), Some(param)) => *name == param.name,
                    (Some(ast::Expr { kind: E::Call { function, args, .. }, .. }), Some(param)) if function == "dict" && wanted == 3 => {
                        matches!(&args[..], [ast::Expr { kind: E::Name(name), .. }] if *name == param.name)
                    }
                    _ => false,
                };
                if !(1..4).all(|at| given(at, at)) {
                    failed.get_or_insert((pos, "here, '__new__' can only pass on the name, base classes and namespace that it got"));
                }
            }
            if (of_type || method == "__new__") && !args.is_empty() {
                args.remove(0);
            }
            let wanted = method.clone();
            if let Some((found, _)) = self.method(meta, &wanted, at + 1).filter(|_| !of_type) {
                let new = format!("{META}{}_{found}", short(&wanted));
                more.push((found, wanted.clone(), new.clone()));
                let call = E::MethodCall { object: Box::new(name(&receiver, pos)), method: new, args: std::mem::take(args), keywords: std::mem::take(keywords) };
                e.kind = call;
                if wanted == "__new__" {
                    // It gives the class.
                    e.kind = E::Binary { left: Box::new(name(MADE, pos)), op: BinaryOp::MatMul, right: Box::new(ast::Expr { kind: std::mem::replace(&mut e.kind, E::None), pos }) };
                }
                return;
            }
            e.kind = match &wanted[..] {
                "__new__" => E::Name(MADE.into()),
                "__init__" => E::None,
                "__call__" => E::MethodCall { object: Box::new(name(&receiver, pos)), method: PLAIN.into(), args: std::mem::take(args), keywords: std::mem::take(keywords) },
                "__repr__" | "__str__" => E::FString(vec![
                    ast::FStringPart::Text("<class '".into()),
                    ast::FStringPart::Value { value: attribute(name(&receiver, pos), "__qualname__", pos), conversion: None, spec: Vec::new() },
                    ast::FStringPart::Text("'>".into()),
                ]),
                _ => {
                    failed.get_or_insert((pos, "'super()' has no such method here"));
                    return;
                }
            };
        });
        if let Some((pos, message)) = failed {
            return err(pos, message);
        }
        if is_new {
            self.without_making(def, &receiver, &place, &space)?;
        } else if which == "__init__" {
            namespace_changes(&def.body, &space)?;
        }
        if !is_new {
            rename(&mut def.body, &receiver, "cls");
        }
        def.params[0].name = "cls".into();
        self.operations(&mut def.body, Some(meta))?;
        Ok(more)
    }

    /// Changes a `__new__` to a method that runs when the class exists already.
    fn without_making(&self, def: &mut FunctionDef, receiver: &str, place: &str, space: &str) -> Result<()> {
        let is_made = |e: &ast::Expr| match &e.kind {
            E::Name(name) => name == MADE,
            E::Binary { left, .. } => matches!(&left.kind, E::Name(name) if name == MADE),
            _ => false,
        };
        // The call of the same method of the base class still has to happen.
        let call = |e: &mut ast::Expr| match std::mem::replace(&mut e.kind, E::None) {
            E::Binary { right, .. } => *right,
            kind => ast::Expr { kind: if matches!(&kind, E::Name(name) if name == MADE) { E::None } else { kind }, pos: e.pos },
        };
        let mut made = HashSet::new();
        each_block(&mut def.body, &mut |body| {
            for stmt in body.iter_mut() {
                let pos = stmt.pos;
                match &mut stmt.kind {
                    S::Assign { name, value, .. } if is_made(value) => {
                        made.insert(name.clone());
                        stmt.kind = S::Expr(call(value));
                    }
                    S::Return(Some(value)) if is_made(value) => stmt.kind = S::Expr(call(value)),
                    // Before or after, this gives the class a variable.
                    S::AssignIndex { base, index, value } if matches!(&base.kind, E::Name(name) if name == space) => {
                        if let E::Str(key) = &index.kind {
                            let object = ast::Expr { kind: E::Name(MADE.into()), pos };
                            stmt.kind = S::AssignAttribute { object, name: key.clone(), annotation: None, value: value.clone() };
                        }
                    }
                    _ => {}
                }
            }
        });
        namespace_changes(&def.body, space)?;
        // `mcs` is the metaclass. In `cls = super().__new__(cls, ...)`, it is soon the class,
        // which finds the variables of the metaclass too.
        if !made.contains(receiver) {
            rename(&mut def.body, receiver, place);
        }
        for name in made.iter().map(|name| &name[..]).chain([MADE]) {
            rename(&mut def.body, name, "cls");
        }
        let mut wrong = None;
        each_block(&mut def.body, &mut |body| {
            for stmt in body.iter_mut() {
                match &stmt.kind {
                    S::Return(Some(ast::Expr { kind: E::Name(name), .. })) if name == "cls" => stmt.kind = S::Return(None),
                    S::Return(_) => wrong = Some(stmt.pos),
                    _ => {}
                }
            }
        });
        match wrong {
            Some(pos) => err(pos, "'__new__' of a metaclass must return the class that it made"),
            None => Ok(()),
        }
    }

    /// Replaces what Python asks the metaclass for. `inside` is the metaclass whose methods
    /// these statements belong to.
    fn operations(&self, body: &mut [ast::Stmt], inside: Option<&str>) -> Result<()> {
        let meta = |e: &ast::Expr| -> Option<&str> {
            let name = e.dotted()?;
            match inside {
                Some(meta) if name == "cls" => Some(&self.metas.get_key_value(meta)?.0[..]),
                _ => Some(&self.users.get(&name)?[..]),
            }
        };
        let call = |e: &ast::Expr, method: &str, args: Vec<ast::Expr>| method_call(e.clone(), &format!("{META}{}", short(method)), args, e.pos);
        let has = |e: &ast::Expr, method: &str| meta(e).is_some_and(|meta| self.has(meta, method));
        let items = |e: &mut ast::Expr| {
            if has(e, "__iter__") {
                *e = call(e, "__iter__", Vec::new());
            }
        };
        let shown = |e: &ast::Expr, is_repr: bool| {
            ["__str__", "__repr__"].into_iter().skip(is_repr as usize).find(|method| has(e, method)).map(|method| call(e, method, Vec::new()))
        };
        let mut failed = None;
        each_expr(body, &mut |e| {
            let pos = e.pos;
            let new = match &mut e.kind {
                E::Call { function, args, keywords } => {
                    if self.metas.contains_key(function) {
                        failed.get_or_insert((pos, "calling a metaclass to make a class is not supported; use a 'class' statement"));
                    }
                    match (&function[..], &mut args[..]) {
                        ("len", [object]) if has(object, "__len__") => Some(call(object, "__len__", Vec::new())),
                        ("bool", [object]) if has(object, "__bool__") => Some(call(object, "__bool__", Vec::new())),
                        ("str" | "repr", [object]) => shown(object, function == "repr"),
                        ("type", [object]) if meta(object).is_some() && keywords.is_empty() => meta(object).map(|meta| name(meta, pos)),
                        ("isinstance", [object, class]) if has(class, "__instancecheck__") => Some(call(class, "__instancecheck__", vec![object.clone()])),
                        ("isinstance", [object, class]) if meta(object).is_some() => {
                            let order = &self.metas[meta(object).unwrap()].order;
                            class.dotted().filter(|class| class == "type" || self.metas.contains_key(class)).map(|class| ast::Expr { kind: E::Bool(class == "type" || order.contains(&class)), pos })
                        }
                        ("print", args) => {
                            for arg in args {
                                if let Some(text) = shown(arg, false) {
                                    *arg = text;
                                }
                            }
                            None
                        }
                        (function, args) if ITERATING.contains(&function) => {
                            args.iter_mut().for_each(items);
                            None
                        }
                        _ => None,
                    }
                }
                E::FString(parts) => {
                    for part in parts {
                        if let ast::FStringPart::Value { value, conversion, .. } = part {
                            if let Some(text) = shown(value, *conversion == Some('r')) {
                                *value = text;
                                *conversion = None;
                            }
                        }
                    }
                    None
                }
                E::Index { base, index } if has(base, "__getitem__") => Some(call(base, "__getitem__", vec![(**index).clone()])),
                E::Contains { item, container, negated } if has(container, "__contains__") => {
                    let found = call(container, "__contains__", vec![(**item).clone()]);
                    Some(if *negated { ast::Expr { kind: E::Unary { op: UnaryOp::Not, operand: Box::new(found) }, pos } } else { found })
                }
                E::Contains { container: items_of, .. } | E::YieldFrom(items_of) | E::Starred(items_of) => {
                    items(items_of);
                    None
                }
                E::Comprehension { clauses, .. } | E::Generator { clauses, .. } => {
                    clauses.iter_mut().for_each(|clause| items(&mut clause.iterable));
                    None
                }
                E::Attribute { object, name: wanted } => match meta(object) {
                    Some(known) if !object.dotted().and_then(|name| self.own.get(&name)).is_some_and(|own| own.contains(wanted)) => {
                        self.variable(known, wanted).map(|owner| attribute(name(owner, pos), wanted, pos))
                    }
                    _ => None,
                },
                _ => None,
            };
            if let Some(new) = new {
                *e = new;
            }
        });
        if let Some((pos, message)) = failed {
            return err(pos, message);
        }
        fn statements(body: &mut [ast::Stmt], change: &dyn Fn(&mut ast::Stmt)) {
            for stmt in body {
                change(stmt);
                match &mut stmt.kind {
                    S::FunctionDef(def) => statements(&mut def.body, change),
                    S::ClassDef(def) => statements(&mut def.body, change),
                    kind => kind.blocks_mut().into_iter().for_each(|block| statements(block, change)),
                }
            }
        }
        statements(body, &|stmt| match &mut stmt.kind {
            S::For { iterable, .. } => items(iterable),
            S::AssignIndex { base, index, value } if has(base, "__setitem__") => {
                stmt.kind = S::Expr(call(base, "__setitem__", vec![index.clone(), value.clone()]));
            }
            _ => {}
        });
        Ok(())
    }
}

/// The name that Python shows.
fn semantic_name(name: &str) -> &str {
    let name = name.rsplit('.').next().unwrap();
    name.split([MODULE_MARK, VERSION_MARK]).next().unwrap()
}

/// Whether a method gets the class as its first argument.
fn is_instance_method(def: &FunctionDef) -> bool {
    !def.decorators.iter().any(|decorator| matches!(decorator.dotted().as_deref(), Some("staticmethod" | "classmethod")))
}

/// The attributes that statements assign to a class.
fn classes_assigned(body: &[ast::Stmt], is_class: &impl Fn(&str) -> bool, out: &mut HashSet<String>) {
    let (mut all, mut others) = (HashSet::new(), HashSet::new());
    classes::attribute_targets(body, &|_| false, &mut all);
    classes::attribute_targets(body, is_class, &mut others);
    out.extend(all.difference(&others).cloned());
}

/// Gives a variable another name.
fn rename(body: &mut [ast::Stmt], from: &str, to: &str) {
    each_expr(body, &mut |e| match &mut e.kind {
        E::Name(name) | E::Call { function: name, .. } if name == from => *name = to.into(),
        _ => {}
    });
}

/// Whether a parameter is used other than to pass it on, and whether more than the keys of
/// the dict matter.
fn uses_of(body: &[ast::Stmt], param: &str) -> (bool, bool) {
    let mut body = body.to_vec();
    // `super().__new__(mcs, name, bases, namespace)`
    each_expr(&mut body, &mut |e| {
        if let E::MethodCall { object, method, args, .. } = &mut e.kind {
            if (is_super(object) || matches!(&object.kind, E::Name(name) if name == "type")) && matches!(&method[..], "__new__" | "__init__") {
                args.clear();
            }
        }
    });
    let used = mentions(&body, param);
    let is_it = |e: &ast::Expr| matches!(&e.kind, E::Name(name) if name == param);
    each_expr(&mut body, &mut |e| {
        let only_keys = match &e.kind {
            E::Contains { container, .. } => is_it(container),
            E::MethodCall { object, method, .. } => method == "keys" && is_it(object),
            E::Call { function, args, .. } => matches!(&function[..], "list" | "sorted" | "len" | "set" | "tuple") && args.first().is_some_and(is_it),
            _ => false,
        };
        if only_keys {
            e.kind = E::None;
        }
        if let E::Comprehension { clauses, .. } | E::Generator { clauses, .. } = &mut e.kind {
            clauses.iter_mut().filter(|clause| is_it(&clause.iterable)).for_each(|clause| clause.iterable.kind = E::None);
        }
    });
    (used, mentions(&body, param))
}

/// Rejects changes of the namespace. The class exists already, so they would do nothing.
fn namespace_changes(body: &[ast::Stmt], space: &str) -> Result<()> {
    let is_it = |e: &ast::Expr| matches!(&e.kind, E::Name(name) if name == space);
    let message = "a metaclass can only change the namespace of a class with 'namespace[\"name\"] = value' in '__new__'";
    fn inside(e: &ast::Expr, is_it: &dyn Fn(&ast::Expr) -> bool) -> Option<Pos> {
        let changes = matches!(&e.kind, E::MethodCall { object, method, .. } if is_it(object) && matches!(&method[..], "update" | "pop" | "setdefault" | "clear" | "popitem"));
        if changes {
            return Some(e.pos);
        }
        e.children().into_iter().find_map(|child| inside(child, is_it))
    }
    for stmt in body {
        let item = |e: &ast::Expr| matches!(&e.kind, E::Index { base, .. } if is_it(base));
        let changes = match &stmt.kind {
            S::AssignIndex { base, .. } | S::AugAssignIndex { base, .. } => is_it(base),
            S::Delete(targets) => targets.iter().any(item),
            _ => false,
        };
        let (exprs, blocks) = stmt.parts();
        if changes {
            return err(stmt.pos, message);
        }
        if let Some(pos) = exprs.into_iter().find_map(|e| inside(e, &is_it)) {
            return err(pos, message);
        }
        blocks.into_iter().try_for_each(|block| namespace_changes(block, space))?;
    }
    Ok(())
}
