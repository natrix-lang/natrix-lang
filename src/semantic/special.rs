//! Special methods that decide what reading or assigning an attribute does.
//!
//! This turns them into what the analysis already knows, before it starts:
//!
//! - A class variable `x = D()`, where `D` has `__get__` or `__set__`, becomes the
//!   hidden variable `__descriptor_x` and a property `x` that calls these methods.
//! - For `__setattr__`, there is a copy of the method for each attribute that the
//!   program assigns, such as `__setattr_of_x`, in which the name is known.
//! - `object.__dict__[name]` and `object.__setattr__(...)` become calls that
//!   [`attributes`] handles.
//! - `__set_name__` is called by statements at the end of the class, see [`AFTER`].

use super::attributes::{possible_names, ATTRIBUTES};
use super::*;
use ast::{ClassDef, ExprKind as E, FunctionDef, StmtKind as S};

/// The condition of an `if` at the end of a class, whose statements run once the class
/// exists.
pub(super) const AFTER: &str = "@after";

/// Marks assignments that do not ask `__setattr__`, in place of an annotation.
pub(super) const RAW: &str = "@raw";

/// Before the name of an attribute, for the variable that holds the descriptor, for what
/// the object itself has under that name, and for what `Class.name` gives.
pub(super) const DESCRIPTOR: &str = "__descriptor_";
pub(super) const OWN: &str = "__own_";
pub(super) const CLASS_GET: &str = "__class_get_";
pub(super) const SET: &str = "__setattr_of_";
pub(super) const DELETE: &str = "__delattr_of_";
pub(super) const GET: &str = "__getattribute_of_";

/// Before the name of an attribute that is read without asking `__getattribute__`.
pub(super) const RAW_GET: &str = "__raw_get_";

/// The class method that calls `__new__` and `__init__`.
pub(super) const MAKE: &str = "__make_object";

/// `__get__` for an object, and for a class.
const OBJECT_GET: &str = "__get_object";
const GET_OF_CLASS: &str = "__get_class";

/// The condition of an `if` at the end of a class, whose statements run after `__init_subclass__`.
pub(super) const MADE: &str = "@made";

/// The class method that makes an object in any case, if [`MAKE`] is that of a metaclass.
pub(super) const PLAIN: &str = "__make_plain";

/// The function that makes the dict for `object.__dict__`.
pub(super) const FIELDS: &str = "_fields_of\u{a6}_special";

/// Methods that this module or the analysis gives a meaning.
pub(super) const KNOWN: &[&str] =
    &["__get__", "__set__", "__delete__", "__set_name__", "__init_subclass__", "__new__", "__setattr__", "__delattr__", "__getattribute__"];

/// Those that are class methods without saying so.
pub(super) const OF_CLASSES: &[&str] = &["__init_subclass__", "__new__"];

/// Whether this module adds a method with this name.
pub(super) fn is_added(name: &str) -> bool {
    [SET, DELETE, GET, CLASS_GET, OBJECT_GET, GET_OF_CLASS, MAKE, PLAIN, metaclasses::META, supers::SUPER].iter().any(|start| name.starts_with(start))
}

/// How the names of the copies of a method start.
pub(super) fn copies_of(name: &str) -> &'static [&'static str] {
    match name {
        "__setattr__" => &[SET],
        "__delattr__" => &[DELETE],
        "__getattribute__" => &[GET],
        "__get__" => &[OBJECT_GET, GET_OF_CLASS],
        _ => &[],
    }
}

pub(super) fn expr(kind: E, pos: Pos) -> ast::Expr {
    ast::Expr { kind, pos }
}

pub(super) fn name(name: &str, pos: Pos) -> ast::Expr {
    expr(E::Name(name.into()), pos)
}

pub(super) fn text(text: &str, pos: Pos) -> ast::Expr {
    expr(E::Str(text.into()), pos)
}

pub(super) fn attribute(object: ast::Expr, name: &str, pos: Pos) -> ast::Expr {
    expr(E::Attribute { object: Box::new(object), name: name.into() }, pos)
}

pub(super) fn method_call(object: ast::Expr, method: &str, args: Vec<ast::Expr>, pos: Pos) -> ast::Expr {
    expr(E::MethodCall { object: Box::new(object), method: method.into(), args, keywords: Vec::new() }, pos)
}

pub(super) fn call(function: &str, args: Vec<ast::Expr>, pos: Pos) -> ast::Expr {
    expr(E::Call { function: function.into(), args, keywords: Vec::new() }, pos)
}

fn of_attributes(function: &str, args: Vec<ast::Expr>, pos: Pos) -> ast::Expr {
    call(&format!("{ATTRIBUTES}{function}"), args, pos)
}

pub(super) fn stmt(kind: S, pos: Pos) -> ast::Stmt {
    ast::Stmt { kind, pos }
}

pub(super) fn returns(value: ast::Expr) -> ast::Stmt {
    let pos = value.pos;
    stmt(S::Return(Some(value)), pos)
}

/// A method with these parameters.
pub(super) fn method(name: &str, params: &[&str], decorators: Vec<ast::Expr>, body: Vec<ast::Stmt>, pos: Pos) -> ast::Stmt {
    let param = |name: &&str| ast::Param { name: name.to_string(), kind: ast::ParamKind::Plain, annotation: None, default: None };
    let def = FunctionDef { name: name.into(), params: params.iter().map(param).collect(), body, is_async: false, decorators };
    stmt(S::FunctionDef(def), pos)
}

/// Changes every expression in statements, the inner ones first, also in nested
/// functions and classes.
pub(super) fn each_expr(body: &mut [ast::Stmt], change: &mut dyn FnMut(&mut ast::Expr)) {
    fn inside(e: &mut ast::Expr, change: &mut dyn FnMut(&mut ast::Expr)) {
        if let E::Lambda(def) = &mut e.kind {
            def.params.iter_mut().filter_map(|param| param.default.as_mut()).for_each(|e| inside(e, change));
            each_expr(&mut def.body, change);
        }
        e.children_mut().into_iter().for_each(|child| inside(child, change));
        change(e);
    }
    for stmt in body {
        match &mut stmt.kind {
            S::FunctionDef(def) => {
                let defaults = def.params.iter_mut().filter_map(|param| param.default.as_mut());
                defaults.chain(&mut def.decorators).for_each(|e| inside(e, change));
                each_expr(&mut def.body, change);
            }
            S::ClassDef(def) => {
                def.decorators.iter_mut().chain(def.options.iter_mut().map(|(_, e)| e)).for_each(|e| inside(e, change));
                each_expr(&mut def.body, change);
            }
            kind => {
                kind.exprs_mut().into_iter().for_each(|e| inside(e, change));
                kind.blocks_mut().into_iter().for_each(|block| each_expr(block, change));
            }
        }
    }
}

/// Changes every list of statements, the inner ones first.
pub(super) fn each_block(body: &mut Vec<ast::Stmt>, change: &mut dyn FnMut(&mut Vec<ast::Stmt>)) {
    for stmt in body.iter_mut() {
        match &mut stmt.kind {
            S::FunctionDef(def) => each_block(&mut def.body, change),
            S::ClassDef(def) => each_block(&mut def.body, change),
            kind => kind.blocks_mut().into_iter().for_each(|block| each_block(block, change)),
        }
    }
    change(body);
}

fn each_statement(body: &[ast::Stmt], see: &mut dyn FnMut(&ast::Stmt)) {
    for stmt in body {
        see(stmt);
        match &stmt.kind {
            S::FunctionDef(def) => each_statement(&def.body, see),
            S::ClassDef(def) => each_statement(&def.body, see),
            _ => stmt.parts().1.into_iter().for_each(|block| each_statement(block, see)),
        }
    }
}

pub(super) fn mentions(body: &[ast::Stmt], name: &str) -> bool {
    fn inside(e: &ast::Expr, name: &str) -> bool {
        let own = match &e.kind {
            E::Name(known) | E::Call { function: known, .. } => known == name,
            _ => false,
        };
        own || e.children().into_iter().any(|child| inside(child, name))
    }
    exceptions::any_statement(body, &|stmt| {
        let target = match &stmt.kind {
            S::Unpack { target, .. } | S::For { target, .. } | S::With { target: Some(target), .. } => inside(target, name),
            _ => false,
        };
        target || stmt.parts().0.into_iter().any(|e| inside(e, name))
    })
}

/// Gives the functions inside a copy of a method places of their own, because that is how
/// the analysis tells functions apart.
pub(super) fn move_functions(body: &mut [ast::Stmt], number: u32) {
    let moved = |pos: Pos| Pos { col: pos.col % COPY_COLUMNS + number * COPY_COLUMNS, ..pos };
    each_expr(body, &mut |e| {
        if let E::Lambda(_) = e.kind {
            e.pos = moved(e.pos);
        }
    });
    fn blocks(body: &mut [ast::Stmt], moved: &dyn Fn(Pos) -> Pos) {
        for stmt in body {
            match &mut stmt.kind {
                S::FunctionDef(def) => {
                    stmt.pos = moved(stmt.pos);
                    blocks(&mut def.body, moved);
                }
                kind => kind.blocks_mut().into_iter().for_each(|block| blocks(block, moved)),
            }
        }
    }
    blocks(body, &moved);
}

/// Uses what is known about conditions to leave out code that cannot run.
struct Folding<'f> {
    known: &'f dyn Fn(&ast::Expr) -> Option<bool>,
}

impl Folding<'_> {
    /// The value of a condition, after making it simpler.
    fn decide(&self, e: &mut ast::Expr) -> Option<bool> {
        if let Some(result) = (self.known)(e) {
            return Some(result);
        }
        match &mut e.kind {
            E::Unary { op: UnaryOp::Not, operand } => self.decide(operand).map(|result| !result),
            E::Logical { left, op, right } => {
                let stops = *op == ast::LogicalOp::Or;
                let result = self.decide(left);
                if result == Some(stops) {
                    return Some(stops);
                }
                let other = self.decide(right);
                match (result, other) {
                    (Some(_), other) => {
                        *e = (**right).clone();
                        other
                    }
                    (None, Some(other)) if other != stops => {
                        *e = (**left).clone();
                        None
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn block(&self, body: &mut Vec<ast::Stmt>) {
        let mut out = Vec::new();
        for mut stmt in std::mem::take(body) {
            stmt.kind.blocks_mut().into_iter().for_each(|block| self.block(block));
            if let S::If { condition, body, else_body } = &mut stmt.kind {
                if let Some(result) = self.decide(condition) {
                    out.append(if result { body } else { else_body });
                    if matches!(out.last().map(|stmt| &stmt.kind), Some(S::Return(_) | S::Raise { .. })) {
                        break;
                    }
                    continue;
                }
            }
            let mut change = |e: &mut ast::Expr| {
                if let E::Conditional { condition, then_value, else_value } = &mut e.kind {
                    if let Some(result) = self.decide(condition) {
                        *e = (**if result { then_value } else { else_value }).clone();
                    }
                }
            };
            each_expr(std::slice::from_mut(&mut stmt), &mut change);
            out.push(stmt);
        }
        if out.is_empty() {
            out.push(stmt(S::Pass, Pos::default()));
        }
        *body = out;
    }
}

/// What a condition says about a variable that is, or is not, None.
fn about_none(e: &ast::Expr, variable: &str, is_none: bool) -> Option<bool> {
    let is = |e: &ast::Expr| matches!(&e.kind, E::Name(name) if name == variable);
    let none = |e: &ast::Expr| e.kind == E::None;
    match &e.kind {
        E::Is { left, right, negated } if is(left) && none(right) || none(left) && is(right) => Some(is_none != *negated),
        E::Compare { first, rest } => match &rest[..] {
            [(ast::CompareOp::Eq, right)] if is(first) && none(right) => Some(is_none),
            [(ast::CompareOp::Ne, right)] if is(first) && none(right) => Some(!is_none),
            _ => None,
        },
        _ => None,
    }
}

/// What a condition about texts that are written out gives.
fn about_texts(e: &ast::Expr) -> Option<bool> {
    let of = |e: &ast::Expr| match &e.kind {
        E::Str(text) => Some(text.clone()),
        _ => None,
    };
    match &e.kind {
        E::Compare { first, rest } => match &rest[..] {
            [(ast::CompareOp::Eq, right)] => Some(of(first)? == of(right)?),
            [(ast::CompareOp::Ne, right)] => Some(of(first)? != of(right)?),
            _ => None,
        },
        E::Contains { item, container, negated } => {
            let (E::Tuple(items) | E::List(items) | E::Set(items)) = &container.kind else { return None };
            let items: Option<Vec<String>> = items.iter().map(of).collect();
            Some(items?.contains(&of(item)?) != *negated)
        }
        E::MethodCall { object, method, args, keywords } if keywords.is_empty() => {
            let (object, [arg]) = (of(object)?, &args[..]) else { return None };
            let options = match &arg.kind {
                E::Tuple(items) => items.iter().map(of).collect::<Option<Vec<String>>>()?,
                _ => vec![of(arg)?],
            };
            match &method[..] {
                "startswith" => Some(options.iter().any(|part| object.starts_with(&part[..]))),
                "endswith" => Some(options.iter().any(|part| object.ends_with(&part[..]))),
                _ => None,
            }
        }
        _ => None,
    }
}

/// What matters about a class of the program.
struct Known {
    bases: Vec<String>,
    methods: HashMap<String, FunctionDef>,
}

#[derive(Default)]
struct Classes(HashMap<String, Known>);

impl Classes {
    fn collect(&mut self, body: &[ast::Stmt]) {
        for stmt in body {
            match &stmt.kind {
                S::ClassDef(def) => {
                    let mut methods = HashMap::new();
                    for item in &def.body {
                        if let S::FunctionDef(method) = &item.kind {
                            methods.insert(method.name.clone(), method.clone());
                        }
                    }
                    let bases = def.bases.iter().map(|(base, _)| self.find(&def.name, base).unwrap_or_else(|| base.clone())).collect();
                    self.0.insert(def.name.clone(), Known { bases, methods });
                    self.collect(&def.body);
                }
                S::FunctionDef(def) => self.collect(&def.body),
                _ => stmt.parts().1.into_iter().for_each(|block| self.collect(block)),
            }
        }
    }

    /// The full name of a class that the body of another one mentions.
    fn find(&self, inside: &str, name: &str) -> Option<String> {
        let mut outer = Some(inside);
        while let Some(class) = outer {
            let full = format!("{class}.{name}");
            if self.0.contains_key(&full) {
                return Some(full);
            }
            outer = class.rsplit_once('.').map(|(outer, _)| outer);
        }
        self.0.contains_key(name).then(|| name.to_string())
    }

    /// A class and all that it derives from, nearly in the order of a search.
    fn ancestors(&self, class: &str) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        let mut waiting = vec![class];
        while let Some(class) = waiting.pop() {
            let Some((name, known)) = self.0.get_key_value(class) else { continue };
            if !out.contains(&&name[..]) {
                out.push(name);
                waiting.extend(known.bases.iter().rev().map(|base| &base[..]));
            }
        }
        out
    }

    fn method(&self, class: &str, name: &str) -> Option<&FunctionDef> {
        self.ancestors(class).into_iter().find_map(|class| self.0[class].methods.get(name))
    }

    fn is_descriptor(&self, class: &str) -> bool {
        ["__get__", "__set__", "__delete__"].iter().any(|name| self.method(class, name).is_some())
    }

    /// Whether any version of a method uses one of its parameters.
    fn uses(&self, method: &str, param: usize) -> bool {
        self.0.values().filter_map(|class| class.methods.get(method)).any(|def| match def.params.get(param) {
            Some(param) if param.kind == ast::ParamKind::Plain || param.kind == ast::ParamKind::PositionalOnly => mentions(&def.body, &param.name),
            _ => true,
        })
    }

    /// The class of a value that a class body creates.
    fn created(&self, class: &str, value: &ast::Expr) -> Option<String> {
        match &value.kind {
            E::Call { function, .. } => self.find(class, function),
            E::MethodCall { object, method, .. } => self.find(class, &format!("{}.{method}", object.dotted()?)),
            _ => None,
        }
    }
}

/// Before the name of a function in [`Extra`], with a variable of it that methods of a
/// class inside need to share.
pub(super) const SHARED: &str = "%";

/// Changes every expression in statements that are not in nested functions or classes.
/// Gives up where the variable cannot be replaced, as in `except E as x`.
struct Sharing<'s> {
    variable: &'s str,
    /// The variable with the object that holds the value.
    holder: &'s str,
}

impl Sharing<'_> {
    fn value(&self, pos: Pos) -> ast::Expr {
        attribute(name(self.holder, pos), "value", pos)
    }

    fn expr(&self, e: &mut ast::Expr) -> bool {
        let pos = e.pos;
        match &mut e.kind {
            E::Name(known) if known == self.variable => {
                *e = self.value(pos);
                return true;
            }
            E::Named { name, .. } if name == self.variable => return false,
            E::Comprehension { clauses, .. } | E::Generator { clauses, .. } => {
                let mut names = HashSet::new();
                clauses.iter().for_each(|clause| target_names(&clause.target, &mut names));
                if names.contains(self.variable) {
                    // The comprehension has its own. Only what it loops over first is outside.
                    return clauses.first_mut().is_none_or(|clause| self.expr(&mut clause.iterable));
                }
            }
            E::Lambda(def) => {
                if !def.params.iter_mut().filter_map(|param| param.default.as_mut()).all(|e| self.expr(e)) {
                    return false;
                }
                return def.params.iter().any(|param| param.name == self.variable) || self.block(&mut def.body);
            }
            _ => {}
        }
        if !e.children_mut().into_iter().all(|child| self.expr(child)) {
            return false;
        }
        if let E::Call { function, args, keywords } = &mut e.kind {
            if function == self.variable {
                e.kind = E::CallValue { callee: Box::new(self.value(pos)), args: std::mem::take(args), keywords: std::mem::take(keywords) };
            }
        }
        true
    }

    fn block(&self, body: &mut Vec<ast::Stmt>) -> bool {
        body.iter_mut().all(|stmt| self.statement(stmt))
    }

    fn statement(&self, stmt: &mut ast::Stmt) -> bool {
        let pos = stmt.pos;
        match &mut stmt.kind {
            S::FunctionDef(def) => {
                let defaults = def.params.iter_mut().filter_map(|param| param.default.as_mut());
                if def.name == self.variable || !defaults.chain(&mut def.decorators).all(|e| self.expr(e)) {
                    return false;
                }
                let mut shared = HashSet::new();
                scopes::nonlocal_names(&def.body, false, &mut shared);
                let mut own = HashSet::new();
                assigned_names(&def.body, &mut own);
                global_names(&def.body, &mut own);
                own.extend(def.params.iter().map(|param| param.name.clone()));
                if own.contains(self.variable) && !shared.contains(self.variable) {
                    return true;
                }
                return self.block(&mut def.body);
            }
            S::ClassDef(def) => {
                let mut own = HashSet::new();
                assigned_names(&def.body, &mut own);
                return !own.contains(self.variable) && def.decorators.iter_mut().all(|e| self.expr(e)) && self.block(&mut def.body);
            }
            S::Nonlocal(names) => {
                names.retain(|name| name != self.variable);
                if names.is_empty() {
                    stmt.kind = S::Pass;
                }
                return true;
            }
            S::Try { handlers, .. } if handlers.iter().any(|handler| handler.name.as_deref() == Some(self.variable)) => return false,
            _ => {}
        }
        if !stmt.kind.exprs_mut().into_iter().all(|e| self.expr(e)) || !stmt.kind.blocks_mut().into_iter().all(|block| self.block(block)) {
            return false;
        }
        let holder = name(self.holder, pos);
        match &mut stmt.kind {
            S::Assign { name, annotation, value } if name == self.variable => {
                stmt.kind = S::AssignAttribute { object: holder, name: "value".into(), annotation: annotation.take(), value: value.clone() };
            }
            S::AugAssign { name, op, value } if name == self.variable => {
                stmt.kind = S::AugAssignAttribute { object: holder, name: "value".into(), op: *op, value: value.clone() };
            }
            _ => {}
        }
        true
    }
}

/// Keeps some variables of functions in objects, so that methods of classes in these
/// functions see every change. Each call of the function makes a new object.
fn share_variables(module: &mut ast::Module, extra: &Extra) {
    fn find<'m>(body: &'m mut [ast::Stmt], class: Option<&str>, at_top: bool, wanted: &str) -> Option<(&'m mut FunctionDef, Pos)> {
        for stmt in body {
            let pos = stmt.pos;
            match &mut stmt.kind {
                S::FunctionDef(def) => {
                    let key = match class {
                        Some(class) => format!("{class}.{}", def.name),
                        None if at_top => def.name.clone(),
                        None => scopes::nested_key(&def.name, pos),
                    };
                    if key == wanted {
                        return Some((def, pos));
                    }
                    if let Some(found) = find(&mut def.body, None, false, wanted) {
                        return Some(found);
                    }
                }
                S::ClassDef(def) => {
                    let name = def.name.clone();
                    if let Some(found) = find(&mut def.body, Some(&name), false, wanted) {
                        return Some(found);
                    }
                }
                kind => {
                    for block in kind.blocks_mut() {
                        if let Some(found) = find(block, class, at_top, wanted) {
                            return Some(found);
                        }
                    }
                }
            }
        }
        None
    }
    let mut made = Vec::new();
    for (i, (key, variable)) in extra.iter().filter_map(|(key, variable)| Some((key.strip_prefix(SHARED)?, variable))).enumerate() {
        let Some((def, pos)) = find(&mut module.body, None, true, key) else { continue };
        let holder = format!("{variable}{VERSION_MARK}0");
        let class = format!("_Shared{i}{MODULE_MARK}_special");
        let mut body = def.body.clone();
        if !(Sharing { variable, holder: &holder }).block(&mut body) {
            continue;
        }
        let mut start = vec![stmt(S::Assign { name: holder.clone(), annotation: None, value: call(&class, Vec::new(), pos) }, pos)];
        if def.params.iter().any(|param| param.name == *variable) {
            start.push(stmt(S::AssignAttribute { object: name(&holder, pos), name: "value".into(), annotation: None, value: name(variable, pos) }, pos));
        }
        start.append(&mut body);
        def.body = start;
        let class = ClassDef { name: class, bases: Vec::new(), made_base: None, options: Vec::new(), has_more: false, body: vec![stmt(S::Pass, pos)], decorators: Vec::new() };
        made.push(stmt(S::ClassDef(class), pos));
    }
    module.body.splice(0..0, made);
}

/// Gives a variable that gets a new value after `del` another name from there on, so that
/// it can have another type. Only where that is certain to be the same.
fn split_deleted(body: &mut Vec<ast::Stmt>, params: &HashSet<String>) {
    fn touches(stmt: &ast::Stmt, name: &str) -> bool {
        let one = std::slice::from_ref(stmt);
        let mut names = HashSet::new();
        assigned_names(one, &mut names);
        names.contains(name) || mentions(one, name)
    }
    /// Whether functions, classes or `global` have to do with the variable.
    fn is_shared(body: &[ast::Stmt], name: &str) -> bool {
        fn in_lambda(e: &ast::Expr, name: &str) -> bool {
            matches!(&e.kind, E::Lambda(def) if mentions(&def.body, name)) || e.children().into_iter().any(|child| in_lambda(child, name))
        }
        exceptions::any_statement(body, &|stmt| match &stmt.kind {
            S::FunctionDef(def) => def.name == name || mentions(&def.body, name) || def.body.iter().any(|stmt| touches(stmt, name)),
            S::ClassDef(def) => def.name == name || def.body.iter().any(|stmt| touches(stmt, name)),
            S::Global(names) | S::Nonlocal(names) => names.iter().any(|known| known == name),
            S::Try { handlers, .. } => handlers.iter().any(|handler| handler.name.as_deref() == Some(name)),
            _ => stmt.parts().0.into_iter().any(|e| in_lambda(e, name)),
        })
    }
    fn rename(body: &mut [ast::Stmt], old: &str, new: &str) {
        for stmt in body.iter_mut() {
            if let S::Assign { name, .. } | S::AugAssign { name, .. } = &mut stmt.kind {
                if name == old {
                    *name = new.into();
                }
            }
            stmt.kind.blocks_mut().into_iter().for_each(|block| rename(block, old, new));
        }
        each_expr(body, &mut |e| match &mut e.kind {
            E::Name(name) | E::Call { function: name, .. } | E::Named { name, .. } if name == old => *name = new.into(),
            _ => {}
        });
    }
    let mut count = 0;
    for at in 0..body.len() {
        let S::Delete(targets) = &body[at].kind else { continue };
        let names: Vec<String> = targets.iter().filter_map(|target| if let E::Name(name) = &target.kind { Some(name.clone()) } else { None }).collect();
        for name in names {
            let next = body[at + 1..].iter().find(|stmt| touches(stmt, &name));
            // What comes next must certainly assign it.
            let is_new = matches!(next, Some(ast::Stmt { kind: S::Assign { name: known, value, .. }, .. }) if *known == name
                && !mentions(&[returns(value.clone())], &name));
            if !is_new || is_shared(body, &name) || params.contains(&name) && name.contains(VERSION_MARK) {
                continue;
            }
            count += 1;
            let new = format!("{}{VERSION_MARK}{}", unversioned(&name), 1000 + count);
            rename(&mut body[at + 1..], &name, &new);
        }
    }
    for stmt in body {
        match &mut stmt.kind {
            S::FunctionDef(def) => {
                let params = def.params.iter().map(|param| param.name.clone()).collect();
                split_deleted(&mut def.body, &params);
            }
            S::ClassDef(def) => {
                for stmt in &mut def.body {
                    if let S::FunctionDef(def) = &mut stmt.kind {
                        let params = def.params.iter().map(|param| param.name.clone()).collect();
                        split_deleted(&mut def.body, &params);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Gives the class of a dataclass the defaults of fields, where the program could see that
/// the class has them: after `del object.name`, or as `Class.name`.
fn keep_defaults(module: &mut ast::Module) {
    let mut wanted = HashSet::new();
    let mut names = HashSet::new();
    fn classes<'m>(body: &'m mut [ast::Stmt], out: &mut Vec<(&'m mut ClassDef, Pos)>) {
        for stmt in body {
            match &mut stmt.kind {
                S::ClassDef(def) => out.push((def, stmt.pos)),
                S::FunctionDef(def) => classes(&mut def.body, out),
                kind => kind.blocks_mut().into_iter().for_each(|block| classes(block, out)),
            }
        }
    }
    let mut found = Vec::new();
    classes(&mut module.body, &mut found);
    for (def, _) in &found {
        if def.body.iter().any(|stmt| matches!(&stmt.kind, S::FunctionDef(def) if def.name == made_classes::ARGUMENTS)) {
            names.insert(def.name.clone());
        }
    }
    if names.is_empty() {
        return;
    }
    each_expr(&mut module.body, &mut |e| {
        if let E::Attribute { object, name } = &e.kind {
            if object.dotted().is_some_and(|object| names.contains(&object)) {
                wanted.insert(name.clone());
            }
        }
    });
    let deleted = std::cell::RefCell::new(HashSet::new());
    exceptions::any_statement(&module.body, &|stmt| {
        if let S::Delete(targets) = &stmt.kind {
            deleted.borrow_mut().extend(targets.iter().filter_map(|target| if let E::Attribute { name, .. } = &target.kind { Some(name.clone()) } else { None }));
        }
        false
    });
    wanted.extend(deleted.into_inner());
    let mut found = Vec::new();
    classes(&mut module.body, &mut found);
    for (def, pos) in found.iter_mut().filter(|(def, _)| names.contains(&def.name)) {
        let mut added = Vec::new();
        for stmt in &def.body {
            let S::FunctionDef(init) = &stmt.kind else { continue };
            if init.name != "__init__" {
                continue;
            }
            let assign = |name: &String, value: &ast::Expr| ast::Stmt { kind: S::Assign { name: name.clone(), annotation: None, value: value.clone() }, pos: stmt.pos };
            for param in init.params.iter().filter(|param| wanted.contains(&param.name)) {
                if let Some(default) = param.default.as_ref().filter(|default| calls::is_constant(default)) {
                    added.push(assign(&param.name, default));
                }
            }
            // Those that are no parameters.
            for stmt in init.body.iter().filter(|_| stmt.pos == *pos) {
                if let S::AssignAttribute { name, value, .. } = &stmt.kind {
                    if wanted.contains(name) && calls::is_constant(value) && !init.params.iter().any(|param| param.name == *name) {
                        added.push(assign(name, value));
                    }
                }
            }
        }
        // Others are evaluated once, for a variable that the class has already.
        let title = unversioned(def.name.rsplit('.').next().unwrap().split(MODULE_MARK).next().unwrap());
        let mut at = 0;
        while at < def.body.len() {
            let field = match &def.body[at].kind {
                S::Assign { name, .. } => name.strip_prefix(made_classes::DEFAULT).and_then(|rest| {
                    let (_, field) = rest.strip_prefix(&title[..])?.strip_prefix('_')?.split_once('_')?;
                    Some((field.to_string(), name.clone()))
                }),
                _ => None,
            };
            at += 1;
            if let Some((field, hidden)) = field.filter(|(field, _)| wanted.contains(field)) {
                let at_pos = def.body[at - 1].pos;
                let assign = S::Assign { name: field, annotation: None, value: name(&hidden, at_pos) };
                def.body.insert(at, ast::Stmt { kind: assign, pos: at_pos });
                at += 1;
            }
        }
        added.retain(|new| !def.body.iter().any(|stmt| matches!((&stmt.kind, &new.kind), (S::Assign { name: a, .. }, S::Assign { name: b, .. }) if a == b)));
        def.body.splice(0..0, added);
    }
}

/// The class variables that are descriptors, with the class of each.
pub(super) type Descriptors = Vec<(String, String)>;

struct Pass {
    classes: Classes,
    descriptors: Descriptors,
    /// All attributes that the program can assign.
    /// The attributes that the program reads, if a class has `__getattribute__`.
    read: HashSet<String>,
    assigned: HashSet<String>,
    /// Whether names for that are also computed.
    is_dynamic: bool,
}

/// Replaces the special methods of a program. `None` if it has none.
pub(super) fn expand(module: &ast::Module, extra: &Extra) -> Result<Option<(ast::Module, Descriptors)>> {
    let defines = |stmt: &ast::Stmt| match &stmt.kind {
        S::FunctionDef(def) => KNOWN.contains(&&def.name[..]) || def.name == MAKE,
        S::ClassDef(def) if def.body.iter().any(|stmt| matches!(&stmt.kind, S::FunctionDef(def) if def.decorators.iter().skip(1).any(is_accessor))) => true,
        S::ClassDef(def) => !def.options.is_empty() || def.body.iter().any(|stmt| matches!(&stmt.kind, S::FunctionDef(def) if def.name == made_classes::ARGUMENTS)),
        S::Delete(_) => true,
        _ => false,
    };
    fn special(e: &ast::Expr) -> bool {
        let own = match &e.kind {
            E::Attribute { name, .. } => name == "__dict__",
            E::MethodCall { method, .. } => KNOWN.contains(&&method[..]),
            _ => false,
        };
        own || e.children().into_iter().any(special)
    }
    let identities = identities(&module.body);
    let shares = extra.iter().any(|(key, _)| key.starts_with(SHARED));
    if !shares && !exceptions::any_statement(&module.body, &|stmt| defines(stmt) || stmt.parts().0.into_iter().any(special)) {
        return Ok(None);
    }
    let mut module = module.clone();
    check_copies(&module.body)?;
    accessors_first(&mut module.body, &identities);
    share_variables(&mut module, extra);
    split_deleted(&mut module.body, &HashSet::new());
    keep_defaults(&mut module);
    let mut pass = Pass { classes: Classes::default(), descriptors: Vec::new(), assigned: HashSet::new(), read: HashSet::new(), is_dynamic: false };
    pass.classes.collect(&module.body);
    let uses_dict = dict_access(&mut module.body);
    classes::attribute_targets(&module.body, &|_| false, &mut pass.assigned);
    pass.is_dynamic = attributes::is_used(&module.body, &["setattr", "dict_set"]);
    if pass.is_dynamic {
        let mut names = HashSet::new();
        possible_names(&module.body, &mut names);
        let is_name = |name: &String| !name.starts_with(|c: char| c.is_ascii_digit()) && !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
        pass.assigned.extend(names.into_iter().filter(is_name));
    }
    if pass.classes.0.values().any(|class| class.methods.contains_key("__getattribute__")) {
        let read = &mut pass.read;
        each_expr(&mut module.body, &mut |e| match &e.kind {
            E::Attribute { name, .. } | E::MethodCall { method: name, .. } => {
                read.insert(name.clone());
            }
            _ => {}
        });
        // These are read on objects, and not only assigned.
        each_statement(&module.body, &mut |stmt| {
            if let S::AugAssignAttribute { name, .. } = &stmt.kind {
                read.insert(name.clone());
            }
        });
        let mut names = HashSet::new();
        possible_names(&module.body, &mut names);
        let is_name = |name: &String| !name.starts_with(|c: char| c.is_ascii_digit()) && !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
        if attributes::is_used(&module.body, &["getattr", "hasattr"]) {
            pass.read.extend(names.into_iter().filter(is_name));
        }
    }
    pass.block(&mut module.body)?;
    if uses_dict {
        module.body.insert(0, fields_function());
    }
    Ok(Some((module, pass.descriptors)))
}

/// `def _fields_of(object)`, which copies the attributes of an object to a dict.
fn fields_function() -> ast::Stmt {
    let pos = Pos::default();
    let fill = stmt(S::Expr(of_attributes("fill", vec![name("object", pos), name("result", pos)], pos)), pos);
    let start = stmt(S::Assign { name: "result".into(), annotation: None, value: expr(E::Dict(Vec::new()), pos) }, pos);
    method(FIELDS, &["object"], Vec::new(), vec![start, fill, returns(name("result", pos))], pos)
}

/// Rejects changes of a variable that holds `object.__dict__`. It is a copy, so the object
/// would silently stay the same.
fn check_copies(body: &[ast::Stmt]) -> Result<()> {
    const CHANGES: &[&str] = &["update", "pop", "popitem", "clear", "setdefault"];
    fn collect(body: &[ast::Stmt], copies: &mut HashSet<String>) {
        for stmt in body {
            if let S::Assign { name, value, .. } = &stmt.kind {
                if matches!(&value.kind, E::Attribute { name, .. } if name == "__dict__") {
                    copies.insert(name.clone());
                }
            }
            stmt.parts().1.into_iter().for_each(|block| collect(block, copies));
        }
    }
    fn changed(e: &ast::Expr, copies: &HashSet<String>) -> Option<Pos> {
        if let E::MethodCall { object, method, .. } = &e.kind {
            if CHANGES.contains(&method.as_str()) && matches!(&object.kind, E::Name(name) if copies.contains(name)) {
                return Some(e.pos);
            }
        }
        e.children().into_iter().find_map(|child| changed(child, copies))
    }
    fn check(body: &[ast::Stmt], copies: &HashSet<String>) -> Result<()> {
        for stmt in body {
            let base = match &stmt.kind {
                S::AssignIndex { base, .. } | S::AugAssignIndex { base, .. } => Some(base),
                S::Delete(targets) => targets.iter().find_map(|target| if let E::Index { base, .. } = &target.kind { Some(&**base) } else { None }),
                _ => None,
            };
            let at = base.filter(|base| matches!(&base.kind, E::Name(name) if copies.contains(name))).map(|base| base.pos);
            if let Some(pos) = at.or_else(|| stmt.parts().0.into_iter().find_map(|e| changed(e, copies))) {
                return err(pos, "this variable holds a copy of '__dict__', so changing it would not change the object; write object.__dict__[name] = value, or copy it with dict(object.__dict__)");
            }
            stmt.parts().1.into_iter().try_for_each(|block| check(block, copies))?;
        }
        Ok(())
    }
    let mut copies = HashSet::new();
    collect(body, &mut copies);
    if !copies.is_empty() {
        check(body, &copies)?;
    }
    for stmt in body {
        match &stmt.kind {
            S::FunctionDef(def) => check_copies(&def.body)?,
            S::ClassDef(def) => check_copies(&def.body)?,
            _ => {
                for block in stmt.parts().1 {
                    for stmt in block {
                        if let S::FunctionDef(FunctionDef { body, .. }) | S::ClassDef(ClassDef { body, .. }) = &stmt.kind {
                            check_copies(body)?;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// The object of `object.__dict__`.
fn dict_of(e: &ast::Expr) -> Option<ast::Expr> {
    match &e.kind {
        E::Attribute { object, name } if name == "__dict__" => Some((**object).clone()),
        _ => None,
    }
}

/// Replaces what programs do with `object.__dict__`, and `object.__setattr__(...)`.
/// Tells whether the whole dict is used.
fn dict_access(body: &mut Vec<ast::Stmt>) -> bool {
    each_block(body, &mut |block| {
        let mut out = Vec::new();
        for mut item in std::mem::take(block) {
            let pos = item.pos;
            match &mut item.kind {
                S::AssignIndex { base, index, value } => {
                    if let Some(object) = dict_of(base) {
                        item.kind = S::Expr(of_attributes("dict_set", vec![object, index.clone(), value.clone()], pos));
                    }
                }
                S::AugAssignIndex { base, index, op, value } => {
                    if let Some(object) = dict_of(base) {
                        let old = of_attributes("dict_get", vec![object.clone(), index.clone()], pos);
                        let value = expr(E::Binary { left: Box::new(old), op: *op, right: Box::new(value.clone()) }, pos);
                        item.kind = S::Expr(of_attributes("dict_set", vec![object, index.clone(), value], pos));
                    }
                }
                S::Delete(targets) if targets.len() == 1 => {
                    if let E::Index { base, index } = &targets[0].kind {
                        if let Some(object) = dict_of(base) {
                            item.kind = S::Expr(of_attributes("dict_del", vec![object, (**index).clone()], pos));
                        }
                    }
                }
                S::Expr(ast::Expr { kind: E::MethodCall { object, method, args, keywords }, .. }) if method == "update" && dict_of(object).is_some() => {
                    let object = dict_of(object).expect("just checked");
                    let mut loops: Vec<ast::Expr> = args.clone();
                    for (key, value) in keywords.iter() {
                        if key == "**" {
                            loops.push(value.clone());
                        } else {
                            out.push(stmt(S::Expr(of_attributes("dict_set", vec![object.clone(), text(key, pos), value.clone()], pos)), pos));
                        }
                    }
                    for (i, values) in loops.into_iter().enumerate() {
                        let (key, value) = (format!("key{i}@{}:{}", pos.line, pos.col), format!("value{i}@{}:{}", pos.line, pos.col));
                        let set = of_attributes("dict_set", vec![object.clone(), name(&key, pos), name(&value, pos)], pos);
                        let items = match &values.kind {
                            E::List(_) | E::Call { .. } => values,
                            _ => method_call(values, "items", Vec::new(), pos),
                        };
                        let target = expr(E::Tuple(vec![name(&key, pos), name(&value, pos)]), pos);
                        out.push(stmt(S::For { target, iterable: items, body: vec![stmt(S::Expr(set), pos)], else_body: Vec::new() }, pos));
                    }
                    continue;
                }
                _ => {}
            }
            out.push(item);
        }
        *block = out;
    });
    let mut whole = false;
    each_expr(body, &mut |e| {
        let pos = e.pos;
        let new = match &e.kind {
            // The name was replaced below, because the inner expressions come first.
            E::Index { base, index } => fields_call(base).map(|object| of_attributes("dict_get", vec![object, (**index).clone()], pos)),
            E::Contains { item, container, negated } => fields_call(container).map(|object| {
                let has = of_attributes("dict_has", vec![object, (**item).clone()], pos);
                if *negated { expr(E::Unary { op: UnaryOp::Not, operand: Box::new(has) }, pos) } else { has }
            }),
            E::MethodCall { object, method, args, keywords } if method == "get" && keywords.is_empty() && !args.is_empty() => {
                fields_call(object).map(|object| {
                    let default = args.get(1).cloned().unwrap_or(expr(E::None, pos));
                    of_attributes("dict_get", vec![object, args[0].clone(), default], pos)
                })
            }
            E::MethodCall { object, method, args, keywords } if method == "__setattr__" && keywords.is_empty() => match (&object.kind, &args[..]) {
                (E::Name(name), [object, rest @ ..]) if name == "object" && rest.len() == 2 => {
                    Some(of_attributes("object_set", vec![object.clone(), rest[0].clone(), rest[1].clone()], pos))
                }
                _ => None,
            },
            E::MethodCall { object, method, args, keywords } if method == "__delattr__" && keywords.is_empty() => match (&object.kind, &args[..]) {
                (E::Name(name), [object, attribute]) if name == "object" => Some(of_attributes("object_del", vec![object.clone(), attribute.clone()], pos)),
                _ => None,
            },
            E::Attribute { object, name } if name == "__dict__" => Some(call(FIELDS, vec![(**object).clone()], pos)),
            _ => None,
        };
        if let Some(new) = new {
            *e = new;
        }
    });
    let found = std::cell::Cell::new(false);
    each_expr(body, &mut |e| {
        if matches!(&e.kind, E::Call { function, .. } if function == FIELDS) {
            found.set(true);
        }
    });
    whole |= found.get();
    whole
}

/// The object whose attributes a call of [`FIELDS`] copies.
fn fields_call(e: &ast::Expr) -> Option<ast::Expr> {
    match &e.kind {
        E::Call { function, args, .. } if function == FIELDS => args.first().cloned(),
        _ => None,
    }
}

impl Pass {
    fn block(&mut self, body: &mut [ast::Stmt]) -> Result<()> {
        for stmt in body {
            match &mut stmt.kind {
                S::ClassDef(def) => {
                    self.block(&mut def.body)?;
                    self.class(def, stmt.pos)?;
                }
                S::FunctionDef(def) => self.block(&mut def.body)?,
                kind => kind.blocks_mut().into_iter().try_for_each(|block| self.block(block))?,
            }
        }
        Ok(())
    }

    fn class(&mut self, def: &mut ClassDef, pos: Pos) -> Result<()> {
        let class = def.name.clone();
        let (mut body, mut added, mut after) = (Vec::new(), Vec::new(), Vec::new());
        for mut item in std::mem::take(&mut def.body) {
            let at = item.pos;
            match &mut item.kind {
                // A descriptor as the decorator of a method.
                S::FunctionDef(method) if !method.decorators.is_empty() => {
                    let made = method.decorators[0].dotted().and_then(|name| self.classes.find(&class, &name));
                    if let Some(made) = made.filter(|made| self.classes.is_descriptor(made)) {
                        let variable = method.name.clone();
                        // `__name__` leaves out what follows the mark.
                        method.name = format!("{variable}{VERSION_MARK}0");
                        let value = call(&made, vec![name(&method.name, at)], at);
                        method.decorators.remove(0);
                        if !method.decorators.is_empty() {
                            return err(at, "a descriptor must be the only decorator of a method");
                        }
                        body.push(item);
                        self.descriptor(&class, &variable, &made, None, value, at, &mut body, &mut added, &mut after);
                        continue;
                    }
                }
                S::FunctionDef(method) if KNOWN.contains(&&method.name[..]) => {
                    if OF_CLASSES.contains(&&method.name[..]) {
                        method.decorators = vec![name("classmethod", at)];
                    }
                    self.copies(&class, method, at, &mut added)?;
                }
                S::FunctionDef(method) if !method.params.is_empty() => {
                    for which in ["__setattr__", "__delattr__"] {
                        let inherits = self.classes.ancestors(&class).into_iter().skip(1).any(|base| self.classes.0[base].methods.contains_key(which));
                        if !inherits {
                            self.parent_calls(method, which, None);
                        }
                    }
                }
                S::Assign { name: variable, annotation, value } => {
                    if let Some(made) = self.classes.created(&class, value) {
                        if self.classes.is_descriptor(&made) {
                            let (variable, annotation, value) = (variable.clone(), annotation.take(), value.clone());
                            self.descriptor(&class, &variable, &made, annotation, value, at, &mut body, &mut added, &mut after);
                            continue;
                        }
                        if self.classes.method(&made, "__set_name__").is_some() {
                            after.push(self.set_name(&class, variable, variable, at));
                        }
                    }
                }
                _ => {}
            }
            body.push(item);
        }
        if self.classes.method(&class, MAKE).is_some() {
            added.push(self.maker(PLAIN, &class, pos));
        } else if self.classes.method(&class, "__new__").is_some() {
            added.push(self.maker(MAKE, &class, pos));
        }
        body.append(&mut added);
        if !after.is_empty() {
            let condition = text(AFTER, pos);
            body.push(stmt(S::If { condition, body: after, else_body: Vec::new() }, pos));
        }
        def.body = body;
        Ok(())
    }

    /// What `Class(...)` does if there is a `__new__`.
    fn maker(&self, called: &str, class: &str, pos: Pos) -> ast::Stmt {
        let given = |object: Option<ast::Expr>| {
            let mut args: Vec<ast::Expr> = object.into_iter().collect();
            args.push(expr(E::Starred(Box::new(name("args", pos))), pos));
            (args, vec![("**".to_string(), name("kwargs", pos))])
        };
        let call = |object: ast::Expr, method: &str, first: Option<ast::Expr>| {
            let (args, keywords) = given(first);
            expr(E::MethodCall { object: Box::new(object), method: method.into(), args, keywords }, pos)
        };
        let value = if self.classes.method(class, "__new__").is_some() {
            call(name("cls", pos), "__new__", Some(name("cls", pos)))
        } else {
            method_call(name("object", pos), "__new__", vec![name("cls", pos)], pos)
        };
        let mut body = vec![stmt(S::Assign { name: "result".into(), annotation: None, value }, pos)];
        if self.classes.method(class, "__init__").is_some() {
            let condition = expr(E::Call { function: "isinstance".into(), args: vec![name("result", pos), name("cls", pos)], keywords: Vec::new() }, pos);
            let init = stmt(S::Expr(call(name("result", pos), "__init__", None)), pos);
            body.push(stmt(S::If { condition, body: vec![init], else_body: Vec::new() }, pos));
        }
        body.push(returns(name("result", pos)));
        let mut made = method(called, &["cls", "args", "kwargs"], vec![name("classmethod", pos)], body, pos);
        if let S::FunctionDef(def) = &mut made.kind {
            def.params[1].kind = ast::ParamKind::Rest;
            def.params[2].kind = ast::ParamKind::KeywordRest;
        }
        made
    }

    /// `Class.variable.__set_name__(Class, "attribute")`
    fn set_name(&self, class: &str, variable: &str, attribute_name: &str, pos: Pos) -> ast::Stmt {
        let owner = if self.classes.uses("__set_name__", 1) { name(class, pos) } else { expr(E::None, pos) };
        let object = attribute(name(class, pos), variable, pos);
        stmt(S::Expr(method_call(object, "__set_name__", vec![owner, text(attribute_name, pos)], pos)), pos)
    }

    #[allow(clippy::too_many_arguments)]
    fn descriptor(
        &mut self,
        class: &str,
        variable: &str,
        made: &str,
        annotation: Option<ast::Annotation>,
        value: ast::Expr,
        pos: Pos,
        body: &mut Vec<ast::Stmt>,
        added: &mut Vec<ast::Stmt>,
        after: &mut Vec<ast::Stmt>,
    ) {
        let _ = annotation;
        let hidden = format!("{DESCRIPTOR}{variable}");
        body.push(stmt(S::Assign { name: hidden.clone(), annotation: None, value }, pos));
        let has = |method: &str| self.classes.method(made, method).is_some();
        if has("__set_name__") {
            after.push(self.set_name(class, &hidden, variable, pos));
        }
        let object = || attribute(name(class, pos), &hidden, pos);
        let this = || name("self", pos);
        let own = format!("{OWN}{variable}");
        let owner = |class: ast::Expr| if self.classes.uses("__get__", 2) { class } else { expr(E::None, pos) };
        let mut read = Vec::new();
        let overrides = has("__set__") || has("__delete__");
        if has("__get__") {
            // Without `__set__`, what the object has under the name comes first.
            if !overrides && (self.is_dynamic || self.assigned.contains(variable)) {
                let condition = of_attributes("dict_has", vec![this(), text(variable, pos)], pos);
                read.push(stmt(S::If { condition, body: vec![returns(attribute(this(), &own, pos))], else_body: Vec::new() }, pos));
            }
            let ty = call("type", vec![this()], pos);
            read.push(returns(method_call(object(), OBJECT_GET, vec![this(), owner(ty)], pos)));
            let of_class = method_call(object(), GET_OF_CLASS, vec![expr(E::None, pos), owner(name("cls", pos))], pos);
            added.push(method(&format!("{CLASS_GET}{variable}"), &["cls"], vec![name("classmethod", pos)], vec![returns(of_class)], pos));
        } else {
            read.push(returns(attribute(this(), &own, pos)));
        }
        let accessor = |what: &str| vec![attribute(name(variable, pos), what, pos)];
        body.push(method(variable, &["self"], vec![name("property", pos)], read, pos));
        if has("__set__") {
            let set = method_call(object(), "__set__", vec![this(), name("value", pos)], pos);
            body.push(method(variable, &["self", "value"], accessor("setter"), vec![stmt(S::Expr(set), pos)], pos));
        } else if !overrides {
            let set = S::AssignAttribute { object: this(), name: own, annotation: Some(raw()), value: name("value", pos) };
            body.push(method(variable, &["self", "value"], accessor("setter"), vec![stmt(set, pos)], pos));
        }
        if has("__delete__") {
            let delete = method_call(object(), "__delete__", vec![this()], pos);
            body.push(method(variable, &["self"], accessor("deleter"), vec![stmt(S::Expr(delete), pos)], pos));
        } else if !overrides {
            let delete = of_attributes("dict_del", vec![this(), text(variable, pos)], pos);
            body.push(method(variable, &["self"], accessor("deleter"), vec![stmt(S::Expr(delete), pos)], pos));
        }
        self.descriptors.push((made.to_string(), variable.to_string()));
    }

    /// Adds the versions of a special method for what is known where it is called.
    fn copies(&mut self, class: &str, method: &mut FunctionDef, pos: Pos, added: &mut Vec<ast::Stmt>) -> Result<()> {
        let plain = |def: &FunctionDef, count: usize| {
            def.params.len() == count && def.params.iter().all(|param| matches!(param.kind, ast::ParamKind::Plain | ast::ParamKind::PositionalOnly))
        };
        match &method.name.clone()[..] {
            "__get__" => {
                let Some(object) = method.params.get(1).map(|param| param.name.clone()) else { return Ok(()) };
                let mut assigned = HashSet::new();
                assigned_names(&method.body, &mut assigned);
                for (number, (name, is_none)) in [(1, (OBJECT_GET, false)), (2, (GET_OF_CLASS, true))] {
                    let mut copy = FunctionDef { name: name.into(), ..method.clone() };
                    move_functions(&mut copy.body, number);
                    if !assigned.contains(&object) {
                        Folding { known: &|e| about_none(e, &object, is_none) }.block(&mut copy.body);
                    }
                    each_expr(&mut copy.body, &mut |e| {
                        if let E::MethodCall { object, method, .. } = &mut e.kind {
                            if method == "__get__" && is_super(object) {
                                *method = name.into();
                            }
                        }
                    });
                    added.push(stmt(S::FunctionDef(copy), pos));
                }
            }
            which @ ("__setattr__" | "__delattr__") => {
                let (sets, count) = if which == "__setattr__" { (true, 3) } else { (false, 2) };
                if !plain(method, count) || !method.decorators.is_empty() {
                    return err(pos, format!("'{which}' needs exactly {count} parameters here"));
                }
                let prefix = if sets { SET } else { DELETE };
                let inherits = self.classes.ancestors(class).into_iter().skip(1).any(|base| self.classes.0[base].methods.contains_key(which));
                let param = method.params[1].name.clone();
                let mut assigned = HashSet::new();
                assigned_names(&method.body, &mut assigned);
                let mut names: Vec<String> = if sets { self.assigned.iter().cloned().collect() } else { deleted(&self.assigned) };
                names.sort();
                for (number, wanted) in (1..).zip(names.into_iter().filter(|name| !name.starts_with("__") && !name.ends_with("__") && name != "_")) {
                    let mut copy = FunctionDef { name: format!("{prefix}{wanted}"), ..method.clone() };
                    copy.params.remove(1);
                    move_functions(&mut copy.body, number % 4000);
                    if assigned.contains(&param) {
                        let value = text(&wanted, pos);
                        copy.body.insert(0, stmt(S::Assign { name: param.clone(), annotation: None, value }, pos));
                    } else {
                        each_expr(&mut copy.body, &mut |e| {
                            if matches!(&e.kind, E::Name(name) if *name == param) {
                                e.kind = E::Str(wanted.clone());
                            }
                        });
                        Folding { known: &about_texts }.block(&mut copy.body);
                    }
                    self.parent_calls(&mut copy, which, inherits.then(|| format!("{prefix}{wanted}")));
                    added.push(stmt(S::FunctionDef(copy), pos));
                }
                if !inherits {
                    self.parent_calls(method, which, None);
                }
            }
            "__getattribute__" => {
                if !plain(method, 2) || !method.decorators.is_empty() {
                    return err(pos, "'__getattribute__' needs exactly 2 parameters here");
                }
                let (receiver, param) = (method.params[0].name.clone(), method.params[1].name.clone());
                let inherits = self.classes.ancestors(class).into_iter().skip(1).any(|base| self.classes.0[base].methods.contains_key("__getattribute__"));
                let mut assigned = HashSet::new();
                assigned_names(&method.body, &mut assigned);
                if assigned.contains(&param) {
                    return err(pos, format!("'__getattribute__' cannot change its parameter '{param}' here"));
                }
                let mut names: Vec<&String> = self.read.iter().filter(|name| !name.starts_with("__") || !name.ends_with("__")).collect();
                names.sort();
                for (number, wanted) in (1..).zip(names) {
                    let mut copy = FunctionDef { name: format!("{GET}{wanted}"), ..method.clone() };
                    copy.params.remove(1);
                    move_functions(&mut copy.body, number % 4000);
                    each_expr(&mut copy.body, &mut |e| {
                        let pos = e.pos;
                        match &mut e.kind {
                            E::Name(name) if *name == param => e.kind = E::Str(wanted.clone()),
                            E::MethodCall { object, method, args, .. } if method == "__getattribute__" => {
                                let Some(ast::Expr { kind: E::Str(name), .. }) = args.last() else { return };
                                if *name != *wanted {
                                    return;
                                }
                                let of_object = matches!(&object.kind, E::Name(name) if name == "object");
                                if of_object || is_super(object) && !inherits {
                                    *e = attribute(super::special::name(&receiver, pos), &format!("{RAW_GET}{wanted}"), pos);
                                } else {
                                    *method = format!("{GET}{wanted}");
                                    args.pop();
                                }
                            }
                            _ => {}
                        }
                    });
                    Folding { known: &about_texts }.block(&mut copy.body);
                    if self.classes.method(class, "__getattr__").is_some() {
                        // Python asks it if the other one raises an AttributeError.
                        let other = method_call(name(&receiver, pos), "__getattr__", vec![text(wanted, pos)], pos);
                        let classes = Some(vec![name("AttributeError", pos)]);
                        let handlers = vec![ast::Handler { classes, name: None, body: vec![returns(other)], pos }];
                        let body = std::mem::take(&mut copy.body);
                        copy.body = vec![stmt(S::Try { body, handlers, else_body: Vec::new(), finally_body: Vec::new() }, pos)];
                    }
                    added.push(stmt(S::FunctionDef(copy), pos));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Replaces `super().__setattr__(name, value)`. That is the same method of the base
    /// class if it has one, and otherwise the plain assignment.
    fn parent_calls(&self, def: &mut FunctionDef, which: &str, copy: Option<String>) {
        let receiver = def.params[0].name.clone();
        each_expr(&mut def.body, &mut |e| {
            let pos = e.pos;
            let E::MethodCall { object, method, args, .. } = &mut e.kind else { return };
            if method != which || !is_super(object) || args.is_empty() {
                return;
            }
            if let Some(copy) = &copy {
                *method = copy.clone();
                args.remove(0);
                return;
            }
            let mut given = vec![name(&receiver, pos)];
            given.append(args);
            *e = of_attributes(if which == "__setattr__" { "object_set" } else { "object_del" }, given, pos);
        });
    }
}

/// Whether a decorator makes a property, static method or class method.
fn is_accessor(decorator: &ast::Expr) -> bool {
    match &decorator.kind {
        E::Name(name) => matches!(&name[..], "property" | "staticmethod" | "classmethod"),
        E::Attribute { name, .. } => matches!(&name[..], "setter" | "getter" | "deleter"),
        _ => false,
    }
}

/// The functions that return their only argument, and those that return such a function.
/// As decorators, they change nothing.
fn identities(body: &[ast::Stmt]) -> HashSet<String> {
    fn results<'a>(body: &'a [ast::Stmt], out: &mut Vec<Option<&'a ast::Expr>>) {
        for stmt in body {
            match &stmt.kind {
                S::Return(value) => out.push(value.as_ref()),
                S::FunctionDef(_) | S::ClassDef(_) => {}
                _ => stmt.parts().1.into_iter().for_each(|block| results(block, out)),
            }
        }
    }
    fn returns_only(body: &[ast::Stmt], wanted: &str) -> bool {
        let mut found = Vec::new();
        results(body, &mut found);
        let mut assigned = HashSet::new();
        assigned_names(body, &mut assigned);
        matches!(body.last(), Some(ast::Stmt { kind: S::Return(_), .. }))
            && !assigned.contains(wanted)
            && found.iter().all(|value| matches!(value, Some(ast::Expr { kind: E::Name(name), .. }) if name == wanted))
    }
    let is_identity = |def: &FunctionDef| def.decorators.is_empty() && !def.is_async && def.params.len() == 1 && returns_only(&def.body, &def.params[0].name);
    let mut out = HashSet::new();
    for stmt in body {
        let S::FunctionDef(def) = &stmt.kind else { continue };
        if is_identity(def) {
            out.insert(def.name.clone());
        }
        for inner in &def.body {
            if let S::FunctionDef(inner) = &inner.kind {
                let result = |stmt: Option<&ast::Stmt>| matches!(stmt, Some(ast::Stmt { kind: S::Return(Some(ast::Expr { kind: E::Name(name), .. })), .. }) if *name == inner.name);
                if def.decorators.is_empty() && is_identity(inner) && result(def.body.last()) {
                    out.insert(format!("{}()", def.name));
                }
            }
        }
    }
    out
}

/// Puts `@property` and the like before the other decorators of a method, where that
/// changes nothing. What decorates a static method gets a function in both cases.
fn accessors_first(body: &mut [ast::Stmt], identities: &HashSet<String>) {
    for stmt in body {
        if let S::ClassDef(def) = &mut stmt.kind {
            for item in &mut def.body {
                let S::FunctionDef(method) = &mut item.kind else { continue };
                let Some(at) = method.decorators.iter().position(is_accessor) else { continue };
                let is_static = matches!(&method.decorators[at].kind, E::Name(name) if name == "staticmethod");
                let changes_nothing = |decorator: &ast::Expr| match &decorator.kind {
                    E::Name(name) => identities.contains(name),
                    E::Call { function, .. } => identities.contains(&format!("{function}()")),
                    _ => false,
                };
                if is_static || method.decorators[..at].iter().all(changes_nothing) {
                    method.decorators[..=at].rotate_right(1);
                }
            }
        }
        stmt.kind.blocks_mut().into_iter().for_each(|block| accessors_first(block, identities));
    }
}

/// The attributes that `del` could name are not collected, so these are all of them.
fn deleted(assigned: &HashSet<String>) -> Vec<String> {
    assigned.iter().cloned().collect()
}

pub(super) fn raw() -> ast::Annotation {
    ast::Annotation { name: RAW.into(), args: Vec::new() }
}

pub(super) fn is_super(e: &ast::Expr) -> bool {
    matches!(&e.kind, E::Call { function, .. } if function == "super")
}
