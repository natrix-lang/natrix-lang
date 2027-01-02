//! `super()` in places where the analysis does not support it itself.
//!
//! - A variable with `super()` is replaced by it: `parent = super()` and `parent.add(1)`.
//! - `super().add` without a call, `super()` in a function inside of a method, and
//!   `super(Class, self)` from elsewhere use a method that this adds to the class:
//!   `def __super_add(self, *args, **kwargs): return super().add(*args, **kwargs)`

use super::special::*;
use super::*;
use ast::{ClassDef, ExprKind as E, FunctionDef, StmtKind as S};

/// How the names of the added methods start.
pub(super) const SUPER: &str = "__super_";

/// Changes a program that needs it. `None` if it does not.
pub(super) fn expand(module: &ast::Module) -> Option<ast::Module> {
    fn inside(e: &ast::Expr) -> bool {
        is_super(e) || e.children().into_iter().any(inside)
    }
    if !exceptions::any_statement(&module.body, &|stmt| stmt.parts().0.into_iter().any(inside)) {
        return None;
    }
    let mut new = module.clone();
    let mut wanted = HashSet::new();
    let mut methods = HashSet::new();
    method_names(&module.body, &mut methods);
    let mut changed = classes(&mut new.body, &methods, &mut wanted);
    // `super(Class, object)` can be anywhere.
    each_expr(&mut new.body, &mut |e| {
        let (object, member, is_call) = match &mut e.kind {
            E::MethodCall { object, method, .. } => (object, method, true),
            E::Attribute { object, name } => (object, name, false),
            _ => return,
        };
        let E::Call { function, args, .. } = &object.kind else { return };
        if let ("super", [ast::Expr { kind: E::Name(class), .. }, this]) = (&function[..], &args[..]) {
            let of_class = matches!(&this.kind, E::Name(name) if name == "cls");
            wanted.insert((class.clone(), member.clone(), of_class, !is_call && !methods.contains(member)));
            let this = this.clone();
            *member = added_name(class, member);
            **object = this;
            changed = true;
        }
    });
    if !changed {
        return None;
    }
    add(&mut new.body, &wanted);
    Some(new)
}

/// The class, the name, whether a class method uses it, and whether it is no method.
type Wanted = HashSet<(String, String, bool, bool)>;

fn added_name(class: &str, member: &str) -> String {
    let short: String = class.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
    format!("{SUPER}{short}_{}", member.trim_end_matches("__"))
}

/// The methods of all classes, without properties.
fn method_names(body: &[ast::Stmt], out: &mut HashSet<String>) {
    for stmt in body {
        match &stmt.kind {
            S::ClassDef(def) => {
                for item in &def.body {
                    if let S::FunctionDef(method) = &item.kind {
                        if !method.decorators.iter().any(|decorator| matches!(&decorator.kind, E::Name(name) if name == "property") || matches!(decorator.kind, E::Attribute { .. })) {
                            out.insert(method.name.clone());
                        }
                    }
                }
                method_names(&def.body, out);
            }
            S::FunctionDef(def) => method_names(&def.body, out),
            _ => stmt.parts().1.into_iter().for_each(|block| method_names(block, out)),
        }
    }
}

fn classes(body: &mut [ast::Stmt], methods: &HashSet<String>, wanted: &mut Wanted) -> bool {
    let mut changed = false;
    for stmt in body {
        if let S::ClassDef(def) = &mut stmt.kind {
            let class = def.name.clone();
            for item in &mut def.body {
                if let S::FunctionDef(method) = &mut item.kind {
                    changed |= in_method(&class, method, methods, wanted);
                }
            }
        }
        for block in blocks(&mut stmt.kind) {
            changed |= classes(block, methods, wanted);
        }
    }
    changed
}

fn blocks(kind: &mut S) -> Vec<&mut Vec<ast::Stmt>> {
    match kind {
        S::FunctionDef(FunctionDef { body, .. }) | S::ClassDef(ClassDef { body, .. }) => vec![body],
        kind => kind.blocks_mut(),
    }
}

fn in_method(class: &str, method: &mut FunctionDef, methods: &HashSet<String>, wanted: &mut Wanted) -> bool {
    let has = |name: &str| method.decorators.iter().any(|decorator| matches!(&decorator.kind, E::Name(known) if known == name));
    if has("staticmethod") {
        return false;
    }
    let of_class = has("classmethod") || matches!(&method.name[..], "__new__" | "__init_subclass__");
    let Some(receiver) = method.params.first().map(|param| param.name.clone()) else { return false };
    let mut changed = false;
    // `super(Class, self)` in its own class is `super()`.
    each_expr(&mut method.body, &mut |e| {
        if let E::Call { function, args, .. } = &mut e.kind {
            if let ("super", [ast::Expr { kind: E::Name(first), .. }, ast::Expr { kind: E::Name(second), .. }]) = (&function[..], &args[..]) {
                if (first == class || first == "__class__") && *second == receiver {
                    args.clear();
                    changed = true;
                }
            }
        }
    });
    let is_plain = |e: &ast::Expr| matches!(&e.kind, E::Call { function, args, .. } if function == "super" && args.is_empty());
    // Variables that are only assigned once, with `super()`.
    let mut names: Vec<String> = Vec::new();
    for stmt in &method.body {
        if let S::Assign { name, value, .. } = &stmt.kind {
            if is_plain(value) && count(&method.body, name) == 1 {
                names.push(name.clone());
            }
        }
    }
    if !names.is_empty() {
        changed = true;
        method.body.retain(|stmt| !matches!(&stmt.kind, S::Assign { name, value, .. } if is_plain(value) && names.contains(name)));
        if method.body.is_empty() {
            method.body.push(ast::Stmt { kind: S::Pass, pos: Pos::default() });
        }
        each_expr(&mut method.body, &mut |e| match &mut e.kind {
            E::Attribute { object, .. } | E::MethodCall { object, .. } => {
                if matches!(&object.kind, E::Name(name) if names.contains(name)) {
                    object.kind = E::Call { function: "super".into(), args: Vec::new(), keywords: Vec::new() };
                }
            }
            _ => {}
        });
    }
    let mut replace = |e: &mut ast::Expr, is_inner: bool| {
        let (object, member, is_call) = match &mut e.kind {
            E::MethodCall { object, method, .. } => (object, method, true),
            E::Attribute { object, name } => (object, name, false),
            _ => return,
        };
        // Others of these have a meaning of their own.
        let special = member.starts_with("__") && !(is_inner && matches!(&member[..], "__init__" | "__str__" | "__repr__" | "__eq__" | "__hash__" | "__len__" | "__call__"));
        if !is_plain(object) || special || !is_inner && is_call {
            return;
        }
        let is_value = !is_call && !methods.contains(member);
        if is_value && !is_inner {
            return;
        }
        wanted.insert((class.to_string(), member.clone(), of_class, is_value));
        *member = added_name(class, member);
        object.kind = E::Name(receiver.clone());
        changed = true;
    };
    in_functions(&mut method.body, false, &mut replace);
    changed
}

/// How often statements assign a variable, also in functions inside.
fn count(body: &[ast::Stmt], wanted: &str) -> usize {
    let mut all = 0;
    for stmt in body {
        let mut names = HashSet::new();
        match &stmt.kind {
            S::FunctionDef(def) => all += count(&def.body, wanted) + (def.name == wanted) as usize,
            S::ClassDef(def) => all += count(&def.body, wanted),
            _ if stmt.parts().1.is_empty() => {
                assigned_names(std::slice::from_ref(stmt), &mut names);
                all += names.contains(wanted) as usize;
            }
            _ => {
                let inner: usize = stmt.parts().1.into_iter().map(|block| count(block, wanted)).sum();
                assigned_names(std::slice::from_ref(stmt), &mut names);
                all += inner.max(names.contains(wanted) as usize);
            }
        }
    }
    all
}

/// Shows every expression, with whether it is in a function inside.
fn in_functions(body: &mut [ast::Stmt], is_inner: bool, change: &mut dyn FnMut(&mut ast::Expr, bool)) {
    fn inside(e: &mut ast::Expr, is_inner: bool, change: &mut dyn FnMut(&mut ast::Expr, bool)) {
        if let E::Lambda(def) = &mut e.kind {
            in_functions(&mut def.body, true, change);
        }
        e.children_mut().into_iter().for_each(|child| inside(child, is_inner, change));
        change(e, is_inner);
    }
    for stmt in body {
        match &mut stmt.kind {
            S::FunctionDef(def) => in_functions(&mut def.body, true, change),
            S::ClassDef(_) => {}
            kind => {
                kind.exprs_mut().into_iter().for_each(|e| inside(e, is_inner, change));
                kind.blocks_mut().into_iter().for_each(|block| in_functions(block, is_inner, change));
            }
        }
    }
}

/// Adds the methods.
fn add(body: &mut [ast::Stmt], wanted: &Wanted) {
    for stmt in body {
        let pos = stmt.pos;
        if let S::ClassDef(def) = &mut stmt.kind {
            let mut own: Vec<_> = wanted.iter().filter(|(class, ..)| *class == def.name).collect();
            own.sort();
            for (class, member, of_class, is_value) in own {
                let first = if *of_class { "cls" } else { "self" };
                let new = |kind| ast::Expr { kind, pos };
                let object = Box::new(call("super", Vec::new(), pos));
                if *is_value {
                    let result = new(E::Attribute { object, name: member.clone() });
                    let params = vec![ast::Param { name: first.into(), kind: ast::ParamKind::Plain, annotation: None, default: None }];
                    let decorators = vec![name("property", pos)];
                    let method = FunctionDef { name: added_name(class, member), params, body: vec![stmt_of(S::Return(Some(result)), pos)], is_async: false, decorators };
                    def.body.push(stmt_of(S::FunctionDef(method), pos));
                    continue;
                }
                let args = vec![new(E::Starred(Box::new(name("args", pos))))];
                let result = new(E::MethodCall { object, method: member.clone(), args, keywords: vec![("**".into(), name("kwargs", pos))] });
                let param = |name: &str, kind| ast::Param { name: name.into(), kind, annotation: None, default: None };
                let params = vec![param(first, ast::ParamKind::Plain), param("args", ast::ParamKind::Rest), param("kwargs", ast::ParamKind::KeywordRest)];
                let decorators = if *of_class { vec![name("classmethod", pos)] } else { Vec::new() };
                let method = FunctionDef { name: added_name(class, member), params, body: vec![stmt_of(S::Return(Some(result)), pos)], is_async: false, decorators };
                def.body.push(stmt_of(S::FunctionDef(method), pos));
            }
        }
        blocks(&mut stmt.kind).into_iter().for_each(|block| add(block, wanted));
    }
}

fn stmt_of(kind: S, pos: Pos) -> ast::Stmt {
    ast::Stmt { kind, pos }
}
