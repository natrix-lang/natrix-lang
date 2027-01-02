//! `getattr`, `setattr`, `hasattr` and `delattr` with a name that is not written out.
//!
//! The attributes of a class are known, so a call becomes a chain of comparisons:
//! `getattr(p, name)` is `p.x if name == "x" else p.y if name == "y" else ...`.
//! To keep the types exact, and to know what `setattr` can create, this first works
//! out which names the expression can have: all of them, as in
//! `for name in ["x", "y"]`, or how they start and end, as in `"visit_" + kind`.

use super::mixed::{Arms, Split};
use super::*;
use ast::ParamKind;

/// Before the names of these functions, once it is clear that they are the builtin ones.
pub const ATTRIBUTES: &str = "attributes@";

/// How far to follow variables to what is assigned to them.
const MAX_DEPTH: usize = 8;

/// More names than this are not listed.
const MAX_NAMES: usize = 200;

/// What the methods are called that can add items to a list, set or dict.
const ADDING: &[&str] = &["append", "extend", "insert", "add", "update", "setdefault", "appendleft", "extendleft"];

/// The values that a name can have.
#[derive(Clone, Debug)]
pub(super) enum Names {
    Exact(Vec<String>),
    /// How they start and end.
    Like(String, String),
}

/// Where a variable gets a value from.
enum Origin<'e> {
    Value(&'e ast::Expr),
    /// An item of this, or a part of an item, given by positions in tuples.
    Item(&'e ast::Expr, Vec<usize>),
    Unknown,
}

/// A function with its class, and if it is being typed, its instance. Without a
/// function, this is the module.
#[derive(Clone, Copy)]
struct Place<'a> {
    def: Option<&'a ast::FunctionDef>,
    class: Option<usize>,
    instance: usize,
}

enum Node<'a> {
    Stmt(&'a ast::Stmt),
    Expr(&'a ast::Expr),
}

impl Names {
    fn any() -> Names {
        Names::Like(String::new(), String::new())
    }

    fn is_any(&self) -> bool {
        matches!(self, Names::Like(start, end) if start.is_empty() && end.is_empty())
    }

    fn fits(&self, name: &str) -> bool {
        match self {
            Names::Exact(names) => names.iter().any(|known| known == name),
            Names::Like(start, end) => name.len() >= start.len() + end.len() && name.starts_with(&start[..]) && name.ends_with(&end[..]),
        }
    }

    /// Either of them.
    fn or(self, other: Names) -> Names {
        match (self, other) {
            (Names::Exact(mut a), Names::Exact(b)) => {
                for name in b {
                    if !a.contains(&name) {
                        a.push(name);
                    }
                }
                if a.len() > MAX_NAMES { Names::any() } else { Names::Exact(a) }
            }
            (Names::Exact(none), other) | (other, Names::Exact(none)) if none.is_empty() => other,
            _ => Names::any(),
        }
    }

    /// One after the other.
    fn then(self, other: Names) -> Names {
        match (self, other) {
            (Names::Exact(a), Names::Exact(b)) if a.len() * b.len() <= MAX_NAMES => {
                Names::Exact(a.iter().flat_map(|a| b.iter().map(move |b| format!("{a}{b}"))).collect())
            }
            (a, b) => {
                let start = match &a {
                    Names::Exact(names) if names.len() == 1 => names[0].clone(),
                    Names::Exact(_) => String::new(),
                    Names::Like(start, _) => start.clone(),
                };
                let end = match &b {
                    Names::Exact(names) if names.len() == 1 => names[0].clone(),
                    Names::Exact(_) => String::new(),
                    Names::Like(_, end) => end.clone(),
                };
                Names::Like(start, end)
            }
        }
    }
}

/// Adds the texts and the names of arguments in a program. These are all names that
/// `setattr` can create.
pub(super) fn possible_names(body: &[ast::Stmt], out: &mut HashSet<String>) {
    fn expr(e: &ast::Expr, out: &mut HashSet<String>) {
        match &e.kind {
            ast::ExprKind::Str(text) => {
                out.insert(text.clone());
            }
            ast::ExprKind::Call { keywords, .. } | ast::ExprKind::MethodCall { keywords, .. } | ast::ExprKind::CallValue { keywords, .. } => {
                out.extend(keywords.iter().map(|(name, _)| name.clone()));
            }
            _ => {}
        }
        e.children().into_iter().for_each(|child| expr(child, out));
    }
    let found = std::cell::RefCell::new(HashSet::new());
    exceptions::any_statement(body, &|stmt| {
        stmt.parts().0.into_iter().for_each(|e| expr(e, &mut found.borrow_mut()));
        false
    });
    out.extend(found.into_inner());
}

/// Whether a program calls one of the functions.
pub(super) fn is_used(body: &[ast::Stmt], functions: &[&str]) -> bool {
    fn expr(e: &ast::Expr, functions: &[&str]) -> bool {
        let own = matches!(&e.kind, ast::ExprKind::Call { function, .. } if function.strip_prefix(ATTRIBUTES).is_some_and(|name| functions.contains(&name)));
        own || e.children().into_iter().any(|child| expr(child, functions))
    }
    exceptions::any_statement(body, &|stmt| stmt.parts().0.into_iter().any(|e| expr(e, functions)))
}

/// The functions that delete an attribute whose name is computed.
const COMPUTED_DELETES: &[&str] = &["delattr", "object_del", "dict_del"];

/// Whether a program deletes any attribute.
pub(super) fn deletes(body: &[ast::Stmt]) -> bool {
    let in_targets = |stmt: &ast::Stmt| match &stmt.kind {
        ast::StmtKind::Delete(targets) => targets.iter().any(|target| matches!(target.kind, ast::ExprKind::Attribute { .. })),
        _ => false,
    };
    exceptions::any_statement(body, &in_targets) || is_used(body, COMPUTED_DELETES)
}

/// Where the name is in the target of an assignment or loop.
fn place(target: &ast::Expr, name: &str) -> Option<Option<Vec<usize>>> {
    match &target.kind {
        ast::ExprKind::Name(known) if known == name => Some(Some(Vec::new())),
        ast::ExprKind::Tuple(targets) => targets.iter().enumerate().find_map(|(index, target)| {
            let has_star = targets[..index].iter().any(|target| matches!(target.kind, ast::ExprKind::Starred(_)));
            let inner = place(target, name)?;
            Some(inner.filter(|_| !has_star).map(|rest| [vec![index], rest].concat()))
        }),
        ast::ExprKind::Starred(target) => place(target, name).map(|_| None),
        ast::ExprKind::Chain(targets) => targets.iter().find_map(|target| place(target, name)),
        _ => None,
    }
}

/// What gives a variable its value at one place, if the innermost loop around that
/// place does. Other loops can use the same name for something else.
fn innermost<'e>(body: &'e [ast::Stmt], name: &str, pos: Pos) -> Option<Vec<Origin<'e>>> {
    fn contains(e: &ast::Expr, name: &str, pos: Pos) -> bool {
        e.pos == pos && matches!(&e.kind, ast::ExprKind::Name(known) if known == name) || e.children().into_iter().any(|child| contains(child, name, pos))
    }
    fn of<'e>(target: &ast::Expr, iterable: &'e ast::Expr, name: &str) -> Option<Origin<'e>> {
        place(target, name).map(|path| path.map_or(Origin::Unknown, |path| Origin::Item(iterable, path)))
    }
    fn expr<'e>(e: &'e ast::Expr, name: &str, pos: Pos) -> Option<Vec<Origin<'e>>> {
        if let Some(found) = e.children().into_iter().find_map(|child| expr(child, name, pos)) {
            return Some(found);
        }
        match &e.kind {
            ast::ExprKind::Comprehension { clauses, .. } | ast::ExprKind::Generator { clauses, .. } if contains(e, name, pos) => {
                clauses.iter().rev().find_map(|clause| of(&clause.target, &clause.iterable, name)).map(|origin| vec![origin])
            }
            _ => None,
        }
    }
    body.iter().find_map(|stmt| {
        let (exprs, blocks) = stmt.parts();
        if let Some(found) = blocks.into_iter().find_map(|block| innermost(block, name, pos)) {
            return Some(found);
        }
        if let Some(found) = exprs.into_iter().find_map(|e| expr(e, name, pos)) {
            return Some(found);
        }
        let ast::StmtKind::For { target, iterable, body, .. } = &stmt.kind else { return None };
        let inside = exceptions::any_statement(body, &|stmt| stmt.parts().0.into_iter().any(|e| contains(e, name, pos)));
        let origin = of(target, iterable, name).filter(|_| inside)?;
        let mut found = vec![origin];
        origins(body, name, &mut found);
        Some(found)
    })
}

/// Finds everything that gives a variable of these statements a value.
fn origins<'e>(body: &'e [ast::Stmt], name: &str, out: &mut Vec<Origin<'e>>) {
    fn item<'e>(target: &ast::Expr, iterable: &'e ast::Expr, name: &str, out: &mut Vec<Origin<'e>>) {
        match place(target, name) {
            Some(Some(path)) => out.push(Origin::Item(iterable, path)),
            Some(None) => out.push(Origin::Unknown),
            None => {}
        }
    }
    fn expr<'e>(e: &'e ast::Expr, name: &str, out: &mut Vec<Origin<'e>>) {
        match &e.kind {
            ast::ExprKind::Named { name: known, value } if known == name => out.push(Origin::Value(value)),
            ast::ExprKind::Comprehension { clauses, .. } | ast::ExprKind::Generator { clauses, .. } => {
                clauses.iter().for_each(|clause| item(&clause.target, &clause.iterable, name, out));
            }
            _ => {}
        }
        e.children().into_iter().for_each(|child| expr(child, name, out));
    }
    /// Whether functions inside assign the variable.
    fn is_shared(body: &[ast::Stmt], name: &str) -> bool {
        exceptions::any_statement(body, &|stmt| {
            matches!(&stmt.kind, ast::StmtKind::Global(names) | ast::StmtKind::Nonlocal(names) if names.iter().any(|known| known == name))
        })
    }
    for stmt in body {
        match &stmt.kind {
            ast::StmtKind::Assign { name: known, value, .. } if known == name => out.push(Origin::Value(value)),
            ast::StmtKind::AugAssign { name: known, .. } if known == name => out.push(Origin::Unknown),
            ast::StmtKind::For { target, iterable, .. } => item(target, iterable, name, out),
            ast::StmtKind::Unpack { target, value } => match place(target, name) {
                Some(Some(path)) if path.is_empty() => out.push(Origin::Value(value)),
                Some(_) => out.push(Origin::Unknown),
                None => {}
            },
            ast::StmtKind::With { target: Some(target), .. } if place(target, name).is_some() => out.push(Origin::Unknown),
            ast::StmtKind::FunctionDef(def) if def.name == name || is_shared(&def.body, name) => out.push(Origin::Unknown),
            ast::StmtKind::ClassDef(def) if def.name == name || is_shared(&def.body, name) => out.push(Origin::Unknown),
            _ => {}
        }
        let (exprs, blocks) = stmt.parts();
        exprs.into_iter().for_each(|e| expr(e, name, out));
        blocks.into_iter().for_each(|block| origins(block, name, out));
    }
}

/// Whether statements can add something to a list, set or dict.
fn is_extended(body: &[ast::Stmt], is: &dyn Fn(&ast::Expr) -> bool) -> bool {
    fn expr(e: &ast::Expr, is: &dyn Fn(&ast::Expr) -> bool) -> bool {
        let own = matches!(&e.kind, ast::ExprKind::MethodCall { object, method, .. } if is(object) && ADDING.contains(&&method[..]));
        own || e.children().into_iter().any(|child| expr(child, is))
    }
    exceptions::any_statement(body, &|stmt| {
        let own = match &stmt.kind {
            ast::StmtKind::AssignIndex { base, .. } | ast::StmtKind::AugAssignIndex { base, .. } => is(base),
            _ => false,
        };
        own || stmt.parts().0.into_iter().any(|e| expr(e, is))
    })
}

/// A part of an item that is written out as a tuple.
fn part<'e>(item: &'e ast::Expr, path: &[usize]) -> Option<&'e ast::Expr> {
    let Some((first, rest)) = path.split_first() else { return Some(item) };
    match &item.kind {
        ast::ExprKind::Tuple(items) | ast::ExprKind::List(items) => part(items.get(*first)?, rest),
        _ => None,
    }
}

impl<'a> Analyzer<'a> {
    // ---- Which names there can be ----

    /// The code that the function of an instance is, for looking up names.
    fn place_of(&self, instance: usize) -> Place<'a> {
        if instance == 0 {
            return Place { def: None, class: None, instance: 0 };
        }
        let source = &self.functions[&self.instances[instance].name];
        Place { def: Some(source.def), class: source.class, instance }
    }

    fn names_in(&self, cx: &Context, e: &ast::Expr) -> Names {
        self.names_of(self.place_of(cx.instance), e, 0)
    }

    /// Unites what several sources of a value can give.
    fn unite<T>(&self, found: Vec<T>, of: impl Fn(T) -> Names) -> Names {
        if found.is_empty() {
            return Names::any();
        }
        found.into_iter().fold(Names::Exact(Vec::new()), |all, origin| all.or(of(origin)))
    }

    /// What gives a variable its value, and the function that it belongs to. The
    /// parameter of a function has a number instead.
    fn variable_origins(&self, mut at: Place<'a>, name: &str, pos: Pos) -> (Place<'a>, std::result::Result<Vec<Origin<'a>>, usize>) {
        loop {
            let body = at.def.map_or(&self.module.body[..], |def| &def.body[..]);
            let found = innermost(body, name, pos).unwrap_or_else(|| {
                let mut found = Vec::new();
                origins(body, name, &mut found);
                found
            });
            let param = at.def.and_then(|def| def.params.iter().position(|param| param.name == name));
            if let (Some(param), true) = (param, found.is_empty()) {
                return (at, Err(param));
            }
            if !found.is_empty() || at.def.is_none() {
                // A parameter that also gets other values can have both.
                return (at, if param.is_some() { Ok(vec![Origin::Unknown]) } else { Ok(found) });
            }
            let parent = if at.instance == 0 { None } else { self.instances[at.instance].parent };
            at = self.place_of(parent.unwrap_or(0));
        }
    }

    fn names_of(&self, at: Place<'a>, e: &ast::Expr, depth: usize) -> Names {
        if depth > MAX_DEPTH {
            return Names::any();
        }
        match &e.kind {
            ast::ExprKind::Str(text) => Names::Exact(vec![text.clone()]),
            ast::ExprKind::Conditional { then_value, else_value, .. } => {
                self.names_of(at, then_value, depth + 1).or(self.names_of(at, else_value, depth + 1))
            }
            ast::ExprKind::Named { value, .. } => self.names_of(at, value, depth + 1),
            ast::ExprKind::Binary { left, op: BinaryOp::Add, right } => {
                self.names_of(at, left, depth + 1).then(self.names_of(at, right, depth + 1))
            }
            ast::ExprKind::FString(parts) => parts.iter().fold(Names::Exact(vec![String::new()]), |all, part| {
                all.then(match part {
                    ast::FStringPart::Text(text) => Names::Exact(vec![text.clone()]),
                    ast::FStringPart::Value { value, conversion: None, spec } if spec.is_empty() => self.names_of(at, value, depth + 1),
                    ast::FStringPart::Value { .. } => Names::any(),
                })
            }),
            ast::ExprKind::Name(name) => match self.variable_origins(at, name, e.pos) {
                (at, Ok(found)) => self.unite(found, |origin| match origin {
                    Origin::Value(value) => self.names_of(at, value, depth + 1),
                    Origin::Item(iterable, path) => self.items_of(at, iterable, &path, depth + 1),
                    Origin::Unknown => Names::any(),
                }),
                (at, Err(param)) => self.names_of_param(at, param, depth),
            },
            // The function that a descriptor decorates.
            ast::ExprKind::Attribute { name, .. } if name == "__name__" => match self.described_by(at) {
                names if names.is_empty() => Names::any(),
                names => Names::Exact(names),
            },
            ast::ExprKind::Attribute { object, name } => self.names_in_field(Self::receiver_class(at, object), name, depth),
            _ => Names::any(),
        }
    }

    /// The class variables that are descriptors of the class whose method this is.
    fn described_by(&self, at: Place) -> Vec<String> {
        let Some(class) = at.class.map(|class| self.classes[class].info) else { return Vec::new() };
        let related = |name: &str| self.classes.iter().any(|other| other.info.0.name == name && (other.info.is_a(class) || class.is_a(other.info)));
        self.descriptors.iter().filter(|(made, _)| related(made)).map(|(_, name)| name.clone()).collect()
    }

    /// The class whose method this is, if the expression is the `self` of the method.
    fn receiver_class(at: Place, object: &ast::Expr) -> Option<usize> {
        let first = at.def?.params.first()?;
        let is_static = at.def?.decorators.iter().any(|e| matches!(&e.kind, ast::ExprKind::Name(name) if name == "staticmethod" || name == "classmethod"));
        let is_self = matches!(&object.kind, ast::ExprKind::Name(name) if *name == first.name);
        let mut names = HashSet::new();
        assigned_names(&at.def?.body, &mut names);
        at.class.filter(|_| is_self && !is_static && !names.contains(&first.name))
    }

    /// The names that an attribute of an object can hold. If the class of the object is
    /// known, what the methods of other classes assign to their own objects does not count.
    fn names_in_field(&self, class: Option<usize>, name: &str, depth: usize) -> Names {
        let is_other = |at: Place, object: &ast::Expr| {
            let (Some(a), Some(b)) = (class, Self::receiver_class(at, object)) else { return false };
            // A class that derives from both would have both attributes in one object.
            let (a, b) = (self.classes[a].info, self.classes[b].info);
            !self.classes.iter().any(|class| class.info.is_a(a) && class.info.is_a(b))
        };
        let mut found: Vec<(Place<'a>, Option<&'a ast::Expr>)> = Vec::new();
        self.visit(&mut |at, node| {
            let Node::Stmt(stmt) = node else { return };
            let in_target = |target: &ast::Expr| {
                fn inside(e: &ast::Expr, name: &str) -> bool {
                    matches!(&e.kind, ast::ExprKind::Attribute { name: known, .. } if known == name) || e.children().into_iter().any(|e| inside(e, name))
                }
                inside(target, name)
            };
            match &stmt.kind {
                ast::StmtKind::AssignAttribute { object, name: known, value, .. } if known == name && !is_other(at, object) => found.push((at, Some(value))),
                ast::StmtKind::AugAssignAttribute { object, name: known, .. } if known == name && !is_other(at, object) => found.push((at, None)),
                ast::StmtKind::Unpack { target, .. } | ast::StmtKind::For { target, .. } | ast::StmtKind::With { target: Some(target), .. } if in_target(target) => {
                    found.push((at, None));
                }
                _ => {}
            }
        });
        self.unite(found, |(at, value)| value.map_or_else(Names::any, |value| self.names_of(at, value, depth + 1)))
    }

    /// The names that calls pass for a parameter.
    fn names_of_param(&self, at: Place<'a>, param: usize, depth: usize) -> Names {
        let Some(def) = at.def else { return Names::any() };
        let known = (def as *const ast::FunctionDef as usize, param);
        if let Some(names) = self.param_names.borrow().get(&known) {
            return names.clone();
        }
        if def.name == "<lambda>" || !matches!(def.params[param].kind, ParamKind::Plain | ParamKind::PositionalOnly | ParamKind::KeywordOnly) {
            return Names::any();
        }
        // While this is being worked out, calls of the function in itself say nothing new.
        self.param_names.borrow_mut().insert(known, Names::Exact(Vec::new()));
        let names = self.passed_names(at, def, param, depth);
        self.param_names.borrow_mut().remove(&known);
        if depth == 0 {
            self.param_names.borrow_mut().insert(known, names.clone());
        }
        names
    }

    fn passed_names(&self, at: Place<'a>, def: &'a ast::FunctionDef, param: usize, depth: usize) -> Names {
        let name = &def.params[param].name;
        let is_method = at.class.is_some();
        if is_method && def.name == "__set_name__" {
            return if param == 2 { Names::Exact(self.described_by(at)) } else { Names::any() };
        }
        let is_static = def.decorators.iter().any(|e| matches!(&e.kind, ast::ExprKind::Name(name) if name == "staticmethod"));
        let skipped = (is_method && !is_static) as usize;
        let makes = |function: &str| {
            let class = self.classes.iter().find(|class| class.def.name == function || class.lookup == function);
            class.is_some_and(|class| {
                let found = self.find_member(class.info, &def.name);
                found.is_some_and(|(_, member)| std::ptr::eq(self.functions[&member.key].def, def))
            })
        };
        let mut found: Vec<(Place<'a>, Option<&'a ast::Expr>)> = Vec::new();
        self.visit(&mut |at, node| {
            let Node::Expr(e) = node else { return };
            let (args, keywords) = match &e.kind {
                ast::ExprKind::Call { function, args, keywords } if !is_method && *function == def.name => (args, keywords),
                ast::ExprKind::Call { function, args, keywords } if is_method && def.name == "__init__" && makes(function) => (args, keywords),
                ast::ExprKind::MethodCall { method, args, keywords, .. } if is_method && *method == def.name => (args, keywords),
                // Used as a value, it can be called from anywhere.
                ast::ExprKind::Name(known) if !is_method && *known == def.name => return found.push((at, None)),
                ast::ExprKind::Attribute { name: known, .. } if is_method && *known == def.name => return found.push((at, None)),
                _ => return,
            };
            let unpacks = args.iter().any(|arg| matches!(arg.kind, ast::ExprKind::Starred(_))) || keywords.iter().any(|(name, _)| name == "**");
            let given = args.get(param.wrapping_sub(skipped)).or_else(|| keywords.iter().find(|(known, _)| known == name).map(|(_, value)| value));
            found.push((at, if unpacks { None } else { given.or(def.params[param].default.as_ref()) }));
        });
        self.unite(found, |(at, value)| value.map_or_else(Names::any, |value| self.names_of(at, value, depth + 1)))
    }

    /// Goes through the whole program, with the function that everything is in.
    fn visit(&self, see: &mut dyn FnMut(Place<'a>, Node<'a>)) {
        struct Visit<'v, 'a> {
            classes: &'v [classes::ClassData<'a>],
            see: &'v mut dyn FnMut(Place<'a>, Node<'a>),
        }
        impl<'a> Visit<'_, 'a> {
            fn expr(&mut self, e: &'a ast::Expr, at: Place<'a>) {
                (self.see)(at, Node::Expr(e));
                e.children().into_iter().for_each(|child| self.expr(child, at));
            }

            fn block(&mut self, body: &'a [ast::Stmt], at: Place<'a>, class: Option<usize>) {
                for stmt in body {
                    (self.see)(at, Node::Stmt(stmt));
                    match &stmt.kind {
                        ast::StmtKind::FunctionDef(def) => {
                            def.decorators.iter().for_each(|e| self.expr(e, at));
                            self.block(&def.body, Place { def: Some(def), class, instance: 0 }, None);
                        }
                        ast::StmtKind::ClassDef(def) => {
                            let class = self.classes.iter().position(|class| class.def.name == def.name);
                            self.block(&def.body, at, class);
                        }
                        _ => {
                            let (exprs, blocks) = stmt.parts();
                            exprs.into_iter().for_each(|e| self.expr(e, at));
                            blocks.into_iter().for_each(|block| self.block(block, at, class));
                        }
                    }
                }
            }
        }
        Visit { classes: &self.classes, see }.block(&self.module.body, Place { def: None, class: None, instance: 0 }, None);
    }

    /// What the items of something can be, or the part of them that `path` leads to.
    fn items_of(&self, at: Place<'a>, e: &ast::Expr, path: &[usize], depth: usize) -> Names {
        if depth > MAX_DEPTH {
            return Names::any();
        }
        let all = |items: &mut dyn Iterator<Item = &ast::Expr>| {
            items.fold(Names::Exact(Vec::new()), |all, item| {
                all.or(part(item, path).map_or_else(Names::any, |item| self.names_of(at, item, depth + 1)))
            })
        };
        match &e.kind {
            ast::ExprKind::List(items) | ast::ExprKind::Tuple(items) | ast::ExprKind::Set(items) => all(&mut items.iter()),
            ast::ExprKind::Dict(items) => all(&mut items.iter().map(|(key, _)| key)),
            ast::ExprKind::MethodCall { object, method, args, .. } if args.is_empty() => match (&method[..], path) {
                ("keys" | "copy", _) | ("items", [0]) => {
                    self.items_of(at, object, if method == "items" { &[] } else { path }, depth + 1)
                }
                _ => Names::any(),
            },
            ast::ExprKind::Call { function, args, .. } if !self.functions.contains_key(function) => match (&function[..], path) {
                ("zip", [index, rest @ ..]) => args.get(*index).map_or_else(Names::any, |arg| self.items_of(at, arg, rest, depth + 1)),
                ("enumerate", [1, rest @ ..]) if !args.is_empty() => self.items_of(at, &args[0], rest, depth + 1),
                ("sorted" | "list" | "tuple" | "set" | "frozenset" | "reversed", _) if args.len() == 1 => {
                    self.items_of(at, &args[0], path, depth + 1)
                }
                _ => Names::any(),
            },
            ast::ExprKind::Name(name) => {
                if let (true, []) = (at.instance != 0, path) {
                    let cx = Context { instance: at.instance, ..Context::default() };
                    if let Some(names) = self.keyword_names(&cx, e) {
                        return Names::Exact(names);
                    }
                }
                let (at, Ok(found)) = self.variable_origins(at, name, e.pos) else { return Names::any() };
                let body = at.def.map_or(&self.module.body[..], |def| &def.body[..]);
                let is = |e: &ast::Expr| matches!(&e.kind, ast::ExprKind::Name(known) if known == name);
                if is_extended(body, &is) {
                    return Names::any();
                }
                self.unite(found, |origin| match origin {
                    Origin::Value(value) => self.items_of(at, value, path, depth + 1),
                    _ => Names::any(),
                })
            }
            // A class variable, as in `for name in self.fields`.
            ast::ExprKind::Attribute { name, .. } if !self.assigned_attributes.contains(name) => {
                let is = |e: &ast::Expr| matches!(&e.kind, ast::ExprKind::Attribute { name: known, .. } if known == name);
                if is_extended(&self.module.body, &is) {
                    return Names::any();
                }
                let mut found = Vec::new();
                self.classes.iter().for_each(|class| origins(&class.def.body, name, &mut found));
                let at = self.place_of(0);
                self.unite(found, |origin| match origin {
                    Origin::Value(value) => self.items_of(at, value, path, depth + 1),
                    _ => Names::any(),
                })
            }
            _ => Names::any(),
        }
    }

    // ---- Which attributes there are ----

    /// The attributes that objects of a class and its subclasses can have, and apart
    /// from them, the methods.
    fn members(&self, class: Class) -> (Vec<String>, Vec<String>) {
        let (mut values, mut methods) = (BTreeSet::new(), BTreeSet::new());
        for class in self.family(class) {
            values.extend(class.0.fields.iter().map(|(name, _)| name.clone()));
            for class in class.ancestors() {
                let data = &self.classes[class.0.id];
                values.extend(data.variables.iter().cloned());
                methods.extend(data.methods.keys().cloned());
            }
        }
        let is_name = |name: &String| {
            !name.is_empty() && !name.starts_with("__") && name.chars().all(|c| c.is_alphanumeric() && c != VERSION_MARK || c == '_')
        };
        let (properties, methods): (Vec<String>, Vec<String>) = methods.into_iter().filter(is_name).partition(|name| self.has_attribute(class, name));
        values.extend(properties);
        (values.into_iter().filter(is_name).collect(), methods)
    }

    /// The same for any type.
    fn members_of(&self, ty: Type) -> (Vec<String>, Vec<String>) {
        let (mut values, mut methods) = (Vec::new(), Vec::new());
        for ty in if ty.is_mixed() { ty.members() } else { vec![ty] } {
            let (more_values, more_methods) = match ty {
                Type::Class(class) => self.members(class),
                ty => (self.function_names(ty), Vec::new()),
            };
            for (all, more) in [(&mut values, more_values), (&mut methods, more_methods)] {
                for name in more {
                    if !all.contains(&name) {
                        all.push(name);
                    }
                }
            }
        }
        (values, methods)
    }

    // ---- Typing the calls ----

    /// Types an operand that the chain reads several times.
    fn operand(&mut self, cx: &mut Context, what: &str, value: &ast::Expr, pos: Pos, out: &mut Vec<(VarRef, Expr)>) -> Result<(ast::Expr, Type)> {
        let name = format!("{what}@{}:{}", pos.line, pos.col);
        let mut typed = self.expr(cx, value)?;
        let ty = typed.ty;
        let var = self.assign_value(cx, &name, &mut typed, pos)?;
        out.push((var, typed));
        Ok((ast::Expr { kind: ast::ExprKind::Name(name), pos }, ty))
    }

    /// `name == "x"`
    fn is_named(&mut self, cx: &mut Context, name: &ast::Expr, text: &str, pos: Pos) -> Result<Expr> {
        let right = ast::Expr { kind: ast::ExprKind::Str(text.into()), pos };
        let kind = ast::ExprKind::Compare { first: Box::new(name.clone()), rest: vec![(ast::CompareOp::Eq, right)] };
        self.expr(cx, &ast::Expr { kind, pos })
    }

    /// Raises the error for a name that no attribute has. It is typed as a condition.
    fn no_attribute(&mut self, cx: &mut Context, object: &ast::Expr, name: &ast::Expr, left_out: &[String], pos: Pos) -> Result<Expr> {
        let flow = cx.flow.clone();
        let call = ast::Expr { kind: ast::ExprKind::Call { function: "type".into(), args: vec![object.clone()], keywords: Vec::new() }, pos };
        let kind = match self.class_ref(cx, object) {
            Some(class) => Err(format!("type object '{}'", plain(&class.0.name))),
            None => self.expr(cx, &ast::Expr { kind: ast::ExprKind::Attribute { object: Box::new(call), name: "__name__".into() }, pos }).map_err(|_| "object".to_string()),
        };
        cx.flow = flow;
        let text = |text: String| Expr { kind: ExprKind::Str(text), ty: Type::Str, pos };
        let (kind, is_class) = match kind {
            Ok(kind) if kind.ty == Type::Str => (kind, false),
            Ok(_) => (text("object".into()), false),
            Err(kind) => { let is_class = kind != "object"; (text(kind), is_class) }
        };
        let name = self.expr(cx, name)?;
        let given = vec![kind, name, text(left_out.join(" ")), Expr { kind: ExprKind::Bool(is_class), ty: Type::Bool, pos }];
        self.call_directly(cx, &format!("_no_attribute{MODULE_MARK}_builtins"), None, Some(Given::plain(given)), pos)
    }

    /// Types a call of one of the functions. `called` are the arguments if what
    /// `getattr` gives is called right away.
    pub(super) fn computed_attribute(
        &mut self,
        cx: &mut Context,
        function: &str,
        args: &[ast::Expr],
        called: Option<(&[ast::Expr], &[(String, ast::Expr)])>,
        pos: Pos,
    ) -> Result<Expr> {
        if !matches!(function, "getattr" | "hasattr" | "dict_get" | "dict_has") {
            let what = match function {
                "object_set" | "object_del" | "dict_set" | "dict_del" => "changing the attributes of an object like this",
                other => other,
            };
            return err(pos, format!("{what} is only supported as a statement of its own"));
        }
        let in_dict = function.starts_with("dict");
        let names = self.names_in(cx, &args[1]);
        let mut operands = Vec::new();
        let (object, ty) = match self.class_ref(cx, &args[0]) {
            Some(class) => (args[0].clone(), Type::Class(class)),
            None => self.operand(cx, "object", &args[0], pos, &mut operands)?,
        };
        let is_class = operands.is_empty();
        let (name, name_type) = self.operand(cx, "name", &args[1], pos, &mut operands)?;
        let default = match args.get(2) {
            Some(default) => Some(self.operand(cx, "default", default, pos, &mut operands)?),
            None => None,
        };
        let unknown = Expr { kind: ExprKind::None, ty: Type::Unknown, pos };
        if ty == Type::Unknown || name_type == Type::Unknown {
            return Ok(unknown);
        }
        if name_type != Type::Str {
            return err(args[1].pos, format!("TypeError: attribute name must be string, not '{}'", name_type.python_name()));
        }
        if !matches!(ty.some(), Type::Class(_) | Type::Function(_)) && !ty.is_mixed() {
            return err(args[0].pos, format!("{function}() with a name that is not written out only supports objects, not {ty}"));
        }
        let asks = matches!(function, "hasattr" | "dict_has");
        let (values, methods) = if in_dict { (self.own_names(ty.some()), Vec::new()) } else { self.members_of(ty.some()) };
        let mut left_out = Vec::new();
        let (mut wanted, mut waits) = (Vec::new(), false);
        match &names {
            Names::Exact(all) => {
                for name in all {
                    let has = |ty: &Type| match ty {
                        Type::Class(class) => self.family(*class).into_iter().any(|class| self.has_own(class, name)),
                        Type::Function(_) => values.contains(name),
                        ty => mixed::has_member(*ty, name),
                    };
                    let types = if ty.is_mixed() { ty.members() } else { vec![ty.some()] };
                    let found = match ty {
                        Type::Class(class) if is_class => self.find_variable(class, name).is_some() || self.find_method(class, name).is_some(),
                        _ if in_dict => values.contains(name),
                        _ => types.iter().any(has),
                    };
                    if found {
                        wanted.push(name.clone());
                    } else if !is_class && !self.strict && (in_dict || self.assigned_attributes.contains(name)) {
                        waits = true;
                    }
                }
            }
            like => {
                wanted.extend(values.into_iter().filter(|name| like.fits(name)));
                // Any method could be meant, with any parameters. That is only useful for a call.
                let methods = methods.into_iter().filter(|name| like.fits(name));
                if like.is_any() && called.is_none() && !asks {
                    left_out.extend(methods);
                } else {
                    wanted.extend(methods);
                }
            }
        }
        // With several names, each can be for other arguments.
        let is_exact = matches!(&names, Names::Exact(all) if called.is_none() || all.len() == 1);
        let flow = cx.flow.clone();
        let (mut arms, mut first) = (Vec::new(), None);
        for wanted in wanted {
            cx.flow = flow.clone();
            let condition = self.is_named(cx, &name, &wanted, pos)?;
            let result = match (asks, in_dict) {
                (true, true) => self.owns_itself(cx, &object, ty.some(), &wanted, pos),
                (true, false) => self.owns(cx, &object, is_class, &wanted, pos),
                (false, true) => self.read_itself(cx, &object, ty.some(), &wanted, pos).and_then(|value| {
                    Ok(if default.is_some() || !Self::can_lack(&value) { value } else {
                        let class = self.builtin_class("AttributeError").0.id;
                        let missing = Expr { kind: ExprKind::Fail(format!("KeyError: '{wanted}'")), ty: value.ty, pos };
                        let ty = value.ty;
                        Expr { kind: ExprKind::Catch { value: Box::new(value), class, otherwise: Box::new(missing) }, ty, pos }
                    })
                }),
                (false, false) => self.read(cx, &object, &wanted, called, pos),
            };
            match result {
                Ok(value) => arms.push((condition, value)),
                Err(error) if is_exact => return Err(error),
                Err(error) => {
                    first.get_or_insert(error);
                    left_out.push(wanted);
                }
            }
        }
        cx.flow = flow;
        if arms.is_empty() && default.is_none() && !asks {
            if waits || !self.strict {
                return Ok(unknown);
            }
            // Calling a method with other parameters is an error when it happens.
            if let Some(error) = first.filter(|error| !error.message.contains("argument")) {
                return Err(error);
            }
        }
        let fail = || Box::new(Arms::Fail("AttributeError: no such attribute".into(), pos));
        let mut result = if asks {
            Arms::Value(Expr { kind: ExprKind::Bool(false), ty: Type::Bool, pos })
        } else {
            let missing = if in_dict { self.no_key(cx, &name, pos)? } else { self.no_attribute(cx, &object, &name, &left_out, pos)? };
            let missing = Arms::Branch(missing, fail(), fail());
            match &default {
                None => missing,
                Some((default, _)) => {
                    let value = match called {
                        Some((args, keywords)) => {
                            let kind = ast::ExprKind::CallValue { callee: Box::new(default.clone()), args: args.to_vec(), keywords: keywords.to_vec() };
                            self.expr(cx, &ast::Expr { kind, pos })?
                        }
                        None => self.expr(cx, default)?,
                    };
                    // What cannot be looked up must not silently become the default.
                    let mut result = Arms::Value(value);
                    for name_out in &left_out {
                        let condition = self.is_named(cx, &name, name_out, pos)?;
                        let missing = self.no_attribute(cx, &object, &name, &left_out, pos)?;
                        result = Arms::Branch(condition, Box::new(Arms::Branch(missing, fail(), fail())), Box::new(result));
                    }
                    result
                }
            }
        };
        for (condition, value) in arms.into_iter().rev() {
            // For a name that is written out, nothing needs to be compared.
            let is_certain = matches!(&args[1].kind, ast::ExprKind::Str(_));
            let value = match (&default, called) {
                (Some((default, _)), None) if Self::can_lack(&value) => {
                    let (mut value, mut otherwise) = (value, self.expr(cx, default)?);
                    let ty = self.same_type(cx, &mut value, &mut otherwise, pos)?;
                    let class = self.builtin_class("AttributeError").0.id;
                    Expr { kind: ExprKind::Catch { value: Box::new(value), class, otherwise: Box::new(otherwise) }, ty, pos }
                }
                _ => value,
            };
            result = if is_certain { Arms::Value(value) } else { Arms::Branch(condition, Box::new(Arms::Value(value)), Box::new(result)) };
        }
        if let (Arms::Value(Expr { kind: ExprKind::Bool(_), .. }), true) = (&result, operands.iter().all(|(_, value)| calls::is_loaded(value) || matches!(value.kind, ExprKind::Str(_)))) {
            // So that the analysis can leave out code.
            operands.clear();
        }
        self.unsplit(cx, Split { operands, arms: result })
    }

    /// Raises the error for a name that is not in `object.__dict__`.
    fn no_key(&mut self, cx: &mut Context, name: &ast::Expr, pos: Pos) -> Result<Expr> {
        let name = self.expr(cx, name)?;
        self.call_directly(cx, &format!("_no_key{MODULE_MARK}_builtins"), None, Some(Given::plain(vec![name])), pos)
    }

    /// The names of what objects have themselves, as `__dict__` shows them.
    fn own_names(&self, ty: Type) -> Vec<String> {
        if let Type::Function(_) = ty {
            return self.function_names(ty);
        }
        let mut names: Vec<(usize, String)> = Vec::new();
        for ty in if ty.is_mixed() { ty.members() } else { vec![ty] } {
            let Type::Class(class) = ty else { continue };
            for (name, id) in self.family(class).into_iter().flat_map(|class| class.0.fields.iter()) {
                let name = name.strip_prefix(special::OWN).unwrap_or(name);
                let is_shown = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') && !made_classes::is_hidden(name);
                if is_shown && !names.iter().any(|(_, known)| known == name) {
                    names.push((*id, name.to_string()));
                }
            }
        }
        names.sort();
        names.into_iter().map(|(_, name)| name).collect()
    }

    /// Where an object keeps what `__dict__` has under a name. A property can have the
    /// same one.
    fn own_name(&self, ty: Type, name: &str) -> String {
        let hides = |ty: &Type| matches!(ty, Type::Class(_)) && self.is_property_of(&Expr { kind: ExprKind::None, ty: *ty, pos: Pos::default() }, name);
        let types = if ty.is_mixed() { ty.members() } else { vec![ty] };
        if types.iter().any(hides) { format!("{}{name}", special::OWN) } else { name.to_string() }
    }

    /// `object.__dict__[name]`. An object without it raises `AttributeError`.
    fn read_itself(&mut self, cx: &mut Context, object: &ast::Expr, ty: Type, name: &str, pos: Pos) -> Result<Expr> {
        let mut value = self.read(cx, object, &self.own_name(ty, name), None, pos)?;
        if let ExprKind::Attribute { field: Some(_), defaults, .. } = &mut value.kind {
            defaults.clear();
        }
        Ok(value)
    }

    /// `name in object.__dict__`
    fn owns_itself(&mut self, cx: &mut Context, object: &ast::Expr, ty: Type, name: &str, pos: Pos) -> Result<Expr> {
        let own = self.own_name(ty, name);
        if let Type::Class(class) = ty {
            let family = self.family(class);
            let field = family.iter().find_map(|class| class.field(&own));
            let unused = field.map_or(true, |field| self.fields[field.id].ty == Type::Unknown);
            if unused {
                let kind = if self.strict { ExprKind::Bool(false) } else { ExprKind::None };
                return Ok(Expr { kind, ty: if self.strict { Type::Bool } else { Type::Unknown }, pos });
            }
            if family.iter().all(|class| class.field(&own).is_some_and(|field| !self.fields[field.id].checked)) {
                return Ok(Expr { kind: ExprKind::Bool(true), ty: Type::Bool, pos });
            }
        }
        let value = self.read_itself(cx, object, ty, name, pos)?;
        self.is_there(cx, value, name, pos)
    }

    /// Whether reading an attribute works.
    fn is_there(&mut self, cx: &mut Context, mut value: Expr, name: &str, pos: Pos) -> Result<Expr> {
        let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
        if value.ty == Type::Unknown {
            return Ok(value);
        }
        let var = self.hidden(cx.instance, format!("found@{}:{}:{name}", pos.line, pos.col), value.ty);
        let ty = self.variable(cx, var).ty;
        self.refine(cx, &mut value, ty);
        let value = Box::new(Self::with_operands(vec![(var, value)], boolean(ExprKind::Bool(true))));
        let class = self.builtin_class("AttributeError").0.id;
        Ok(boolean(ExprKind::Catch { value, class, otherwise: Box::new(boolean(ExprKind::Bool(false))) }))
    }

    /// Fills a dict with the attributes of an object, for `object.__dict__`.
    fn fill(&mut self, cx: &mut Context, object: &ast::Expr, result: &ast::Expr, pos: Pos) -> Result<Stmt> {
        let ty = self.type_of(cx, object)?.some();
        let text = |name: &str| ast::Expr { kind: ast::ExprKind::Str(name.into()), pos };
        let call = |function: &str, name: &str| special::call(&format!("{ATTRIBUTES}{function}"), vec![object.clone(), text(name)], pos);
        let mut names = self.own_names(ty);
        if let Type::Function(_) = ty {
            names = self.function_order(ty, names, pos)?;
        }
        let several = names.len() > 1;
        let mut steps = Vec::new();
        for name in names {
            let value = call("dict_get", &name);
            let assign = ast::Stmt { kind: ast::StmtKind::AssignIndex { base: result.clone(), index: text(&name), value }, pos };
            steps.push(ast::Stmt { kind: ast::StmtKind::If { condition: call("dict_has", &name), body: vec![assign], else_body: Vec::new() }, pos });
        }
        let mut body = self.block(cx, &steps)?;
        if several && !matches!(ty, Type::Function(_)) {
            body.extend(self.arrange(cx, object, result, ty, pos)?);
        }
        // A change would not reach the object, so it is an error.
        self.locks_dicts = true;
        let copy = Box::new(self.expr(cx, result)?);
        body.push(Stmt::Expr(Expr { kind: ExprKind::Method { method: Method::DictLock, object: copy, args: Vec::new() }, ty: Type::None, pos }));
        Ok(Stmt::If { condition: Expr { kind: ExprKind::Bool(true), ty: Type::Bool, pos }, body, else_body: Vec::new() })
    }

    /// Lets the objects of some classes remember the order in which they got their attributes.
    pub(super) fn remember_order(&mut self, classes: &[Class]) {
        let related = |data: &&classes::ClassData| data.pos.line != 0 && classes.iter().any(|class| class.0.group == data.info.0.group);
        let names: Vec<String> = self.classes.iter().filter(related).map(|data| data.def.name.clone()).collect();
        self.extra.extend(names.into_iter().map(|name| (name, ORDER.to_string())));
    }

    /// Puts the items of a copy of `__dict__` in the order in which the object got them. Only
    /// the program itself knows that, so from now on its objects remember it.
    fn arrange(&mut self, cx: &mut Context, object: &ast::Expr, result: &ast::Expr, ty: Type, pos: Pos) -> Result<Option<Stmt>> {
        let classes: Vec<Class> = if ty.is_mixed() { ty.members() } else { vec![ty] }.into_iter()
            .filter_map(|ty| if let Type::Class(class) = ty { Some(class) } else { None }).collect();
        if classes.iter().any(|class| class.field(ORDER).is_none()) {
            // The analysis starts again.
            self.remember_order(&classes);
            return Ok(None);
        }
        let text = |text: String| ast::Expr { kind: ast::ExprKind::Str(text), pos };
        let mut marks: Vec<(String, String)> = Vec::new();
        for (name, id) in classes.iter().flat_map(|class| self.family(*class)).flat_map(|class| class.0.fields.iter()) {
            let mark = (order_mark(*id).to_string(), name.strip_prefix(special::OWN).unwrap_or(name).to_string());
            if !name.is_empty() && !name.contains('@') && !marks.contains(&mark) {
                marks.push(mark);
            }
        }
        let marks = marks.into_iter().map(|(mark, name)| (text(mark), text(name))).collect();
        let order = ast::Expr { kind: ast::ExprKind::Attribute { object: Box::new(object.clone()), name: ORDER.into() }, pos };
        let marks = ast::Expr { kind: ast::ExprKind::Dict(marks), pos };
        let call = special::call(&format!("_arrange{MODULE_MARK}_builtins"), vec![result.clone(), order, marks], pos);
        Ok(Some(Stmt::Expr(self.expr(cx, &call)?)))
    }

    /// The attributes of a function in the order in which it gets them. They are variables,
    /// so this must be certain from the source.
    pub(super) fn function_order(&self, ty: Type, names: Vec<String>, pos: Pos) -> Result<Vec<String>> {
        /// Finds the assignments among the statements of each block.
        fn find(body: &[ast::Stmt], block: &mut usize, wanted: &HashSet<Pos>, out: &mut HashMap<Pos, (usize, usize)>) {
            *block += 1;
            let own = *block;
            for (i, stmt) in body.iter().enumerate() {
                if let ast::StmtKind::AugAssignAttribute { .. } = stmt.kind {
                    continue; // It has the attribute already.
                }
                if wanted.contains(&stmt.pos) {
                    out.insert(stmt.pos, (own, i));
                }
                match &stmt.kind {
                    ast::StmtKind::FunctionDef(def) => find(&def.body, block, wanted, out),
                    ast::StmtKind::ClassDef(def) => find(&def.body, block, wanted, out),
                    _ => stmt.parts().1.into_iter().for_each(|inner| find(inner, block, wanted, out)),
                }
            }
        }
        if names.len() < 2 || !self.strict {
            return Ok(names);
        }
        let Type::Function(functions) = ty else { return Ok(names) };
        let keys: Vec<&String> = functions.0.iter().filter_map(|info| match &self.callables[info.id].key {
            functions::CallableKey::Source { key, .. } => Some(key),
            _ => None,
        }).collect();
        let stores: Vec<&(String, String, Pos)> = self.function_stores.iter().filter(|(key, ..)| keys.contains(&key)).collect();
        let mut places = HashMap::new();
        find(&self.module.body, &mut 0, &stores.iter().map(|(_, _, pos)| *pos).collect(), &mut places);
        let mut found: Vec<(usize, usize, String)> = Vec::new();
        for (_, name, pos) in stores {
            if let Some((block, place)) = places.get(pos) {
                found.push((*block, *place, name.clone()));
            }
        }
        found.sort();
        // If it is deleted in between, the second assignment puts it at the end.
        let moves = found.iter().enumerate().any(|(i, (.., name))| {
            let is_it = |target: &ast::Expr| matches!(&target.kind, ast::ExprKind::Attribute { name: known, .. } if known == name);
            let deletes_it = |stmt: &ast::Stmt| matches!(&stmt.kind, ast::StmtKind::Delete(targets) if targets.iter().any(is_it));
            found[..i].iter().any(|(.., known)| known == name)
                && (exceptions::any_statement(&self.module.body, &deletes_it) || is_used(&self.module.body, COMPUTED_DELETES))
        });
        let is_certain = functions.0.len() == 1
            && found.iter().all(|(block, ..)| *block == found[0].0)
            && names.iter().all(|name| found.iter().any(|(.., known)| known == name))
            && !moves;
        if !is_certain {
            let name = &functions.0[0].name;
            return err(pos, format!("the order of the attributes in __dict__ of '{name}' depends on how the program runs; assign them one after the other, next to the function"));
        }
        let mut order: Vec<String> = Vec::new();
        for (.., name) in found {
            if !order.contains(&name) {
                order.push(name);
            }
        }
        Ok(order)
    }

    /// Whether reading the attribute can raise `AttributeError`.
    fn can_lack(value: &Expr) -> bool {
        !matches!(value.kind, ExprKind::Function { .. } | ExprKind::Load { .. })
    }

    /// `object.name`, or a call of it.
    fn read(&mut self, cx: &mut Context, object: &ast::Expr, name: &str, called: Option<(&[ast::Expr], &[(String, ast::Expr)])>, pos: Pos) -> Result<Expr> {
        let object = Box::new(object.clone());
        let kind = match called {
            Some((args, keywords)) => ast::ExprKind::MethodCall { object, method: name.into(), args: args.to_vec(), keywords: keywords.to_vec() },
            None => ast::ExprKind::Attribute { object, name: name.into() },
        };
        self.expr(cx, &ast::Expr { kind, pos })
    }

    /// Whether an object has an attribute that its class allows.
    fn owns(&mut self, cx: &mut Context, object: &ast::Expr, is_class: bool, name: &str, pos: Pos) -> Result<Expr> {
        if is_class {
            let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
            let found = self.class_ref(cx, object).is_some_and(|class| self.find_variable(class, name).is_some() || self.find_method(class, name).is_some());
            return Ok(boolean(ExprKind::Bool(found)));
        }
        let typed = self.expr(cx, object)?;
        let is_value = self.members_of(typed.ty.some()).0.iter().any(|known| known == name);
        // `__getattr__` decides when it is asked.
        let is_asked = matches!(typed.ty.some(), Type::Class(class) if !self.has_method(class, name) && self.has_method(class, "__getattr__") || self.asks_reading(class, name));
        if !is_value && !is_asked {
            return self.class_has_attribute(typed, name, pos);
        }
        if let Type::Function(_) = typed.ty {
            return self.owns_itself(cx, object, typed.ty, name, pos);
        }
        // Reading it shows whether it is assigned.
        let value = self.read(cx, object, name, None, pos)?;
        self.is_there(cx, value, name, pos)
    }

    /// Types `setattr(...)` or `delattr(...)` as a statement. `None` if it is
    /// something else.
    pub(super) fn attribute_statement(&mut self, cx: &mut Context, expr: &ast::Expr) -> Result<Option<Stmt>> {
        let ast::ExprKind::Call { function, args, .. } = &expr.kind else { return Ok(None) };
        let pos = expr.pos;
        // Whether it assigns, leaves out `__setattr__`, and also leaves out properties.
        let (sets, is_raw, in_dict) = match function.strip_prefix(ATTRIBUTES) {
            Some("setattr") => (true, false, false),
            Some("delattr") => (false, false, false),
            Some("object_set") => (true, true, false),
            Some("object_del") => (false, true, false),
            Some("dict_set") => (true, true, true),
            Some("dict_del") => (false, true, true),
            Some("fill") => return self.fill(cx, &args[0], &args[1], pos).map(Some),
            _ => return Ok(None),
        };
        let names = self.names_in(cx, &args[1]);
        let hidden = |what: &str| format!("{what}@{}:{}", pos.line, pos.col);
        let variable = |what: &str| ast::Expr { kind: ast::ExprKind::Name(hidden(what)), pos };
        let assign = |what: &str, value: &ast::Expr| {
            ast::Stmt { kind: ast::StmtKind::Assign { name: hidden(what), annotation: None, value: value.clone() }, pos }
        };
        let class = self.class_ref(cx, &args[0]);
        let mut steps = Vec::new();
        if class.is_none() {
            steps.push(assign("object", &args[0]));
        }
        steps.push(assign("name", &args[1]));
        if sets {
            steps.push(assign("given", &args[2]));
        }
        let mut body = self.block(cx, &steps)?;
        let object = if class.is_some() { args[0].clone() } else { variable("object") };
        let ty = match class {
            Some(class) => Type::Class(class),
            None => self.type_of(cx, &object)?,
        };
        let condition = |result| Expr { kind: ExprKind::Bool(result), ty: Type::Bool, pos };
        if ty == Type::Unknown {
            return Ok(Some(Stmt::If { condition: condition(true), body, else_body: Vec::new() }));
        }
        if !matches!(ty.some(), Type::Class(_) | Type::Function(_)) && !ty.is_mixed() {
            return err(args[0].pos, format!("{}() with a name that is not written out only supports objects, not {ty}", if sets { "setattr" } else { "delattr" }));
        }
        let is_exact = matches!(names, Names::Exact(_));
        let wanted = match names {
            Names::Exact(names) if sets => names,
            like if in_dict => self.own_names(ty.some()).into_iter().filter(|name| like.fits(name)).collect(),
            like => self.members_of(ty.some()).0.into_iter().filter(|name| like.fits(name)).collect(),
        };
        let is_name = |name: &str| !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()) && name.chars().all(|c| c.is_alphanumeric() || c == '_');
        let before = cx.flow.clone();
        let (mut arms, mut left_out, mut first, mut after) = (Vec::new(), Vec::new(), None, None);
        for wanted in wanted {
            if !is_name(&wanted) || wanted.starts_with("__") && wanted.ends_with("__") {
                left_out.push(wanted);
                continue;
            }
            cx.flow = before.clone();
            if let (true, false, Type::Class(class)) = (sets, is_exact, ty.some()) {
                // The objects only get an attribute of their own if that changes no type.
                if !self.has_field(class, &wanted) && !self.is_property_of(&Expr { kind: ExprKind::None, ty: ty.some(), pos }, &wanted) {
                    let read = ast::ExprKind::Attribute { object: Box::new(object.clone()), name: wanted.clone() };
                    let now = self.type_of(cx, &ast::Expr { kind: read, pos })?;
                    let given = self.type_of(cx, &variable("given"))?;
                    if now != given && given.some() != Type::Json && !given.members().contains(&now) {
                        left_out.push(wanted);
                        continue;
                    }
                }
            }
            let condition = self.is_named(cx, &variable("name"), &wanted, pos)?;
            let target = if in_dict { self.own_name(ty.some(), &wanted) } else { wanted.clone() };
            let kind = if sets {
                let annotation = is_raw.then(special::raw);
                ast::StmtKind::AssignAttribute { object: object.clone(), name: target, annotation, value: variable("given") }
            } else {
                let attribute = ast::Expr { kind: ast::ExprKind::Attribute { object: Box::new(object.clone()), name: target }, pos };
                ast::StmtKind::Delete(vec![if is_raw { special::call(special::RAW, vec![attribute], pos) } else { attribute }])
            };
            self.trying += 1;
            let result = self.block(cx, &[ast::Stmt { kind, pos }]);
            self.trying -= 1;
            match result {
                Ok(done) if matches!(&args[1].kind, ast::ExprKind::Str(_)) => {
                    body.extend(done);
                    return Ok(Some(Stmt::If { condition: Expr { kind: ExprKind::Bool(true), ty: Type::Bool, pos }, body, else_body: Vec::new() }));
                }
                Ok(done) => {
                    after = join(after, cx.flow.take());
                    arms.push((condition, done));
                }
                Err(error) if is_exact => return Err(error),
                Err(error) => {
                    first.get_or_insert(error);
                    left_out.push(wanted);
                }
            }
        }
        cx.flow = if after.is_some() { after } else { before };
        if let (true, Some(error)) = (arms.is_empty() && self.strict, first) {
            return Err(error);
        }
        // Python would create the attribute, which is only possible for names that are known.
        let missing = if sets {
            let flow = cx.flow.clone();
            let name = self.expr(cx, &variable("name"))?;
            cx.flow = flow;
            self.call_directly(cx, &format!("_no_new_attribute{MODULE_MARK}_builtins"), None, Some(Given::plain(vec![name])), pos)?
        } else {
            self.no_attribute(cx, &object, &variable("name"), &left_out, pos)?
        };
        let mut chain = vec![Stmt::Expr(missing)];
        for (condition, done) in arms.into_iter().rev() {
            chain = vec![Stmt::If { condition, body: done, else_body: chain }];
        }
        body.extend(chain);
        Ok(Some(Stmt::If { condition: condition(true), body, else_body: Vec::new() }))
    }
}
