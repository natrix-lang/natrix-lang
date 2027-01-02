//! Operators and loops for rare numbers: `base ** exponent` for integers where the exponent is
//! negative, and `range(...)` with bounds that need more than 64 bits.
//!
//! Such a power is a float, and otherwise an int. If every power of integers could be both,
//! they all would be slower, and so would loops if they could count that far. So this looks
//! for numbers of which the program itself shows that they can be like that, such as `k = -2`
//! or the `k` of `range(-3, 4)`, also through the parameters of functions. Only where these
//! are used, a function of `src/library/_builtins.py` does the work. For others, the program
//! stops with an error.

use crate::error::MODULE_MARK;
use crate::parser::ast::*;
use std::collections::{HashMap, HashSet};

/// What is special about some numbers.
#[derive(Clone, Copy, PartialEq)]
enum Rare {
    Negative,
    /// More than 64 bits.
    Large,
}

/// The names of such numbers, or of what holds them, each with the outermost function that
/// has it.
struct Found {
    what: Rare,
    names: HashSet<(String, String)>,
}

/// The parameters of functions with a name.
type Functions = HashMap<String, Vec<(String, Vec<String>)>>;

pub fn expand(body: &mut [Stmt]) {
    let mut functions = Functions::new();
    collect(body, "", &mut functions);
    for what in [Rare::Negative, Rare::Large] {
        let matters: &dyn Fn(&Expr) -> bool = match what {
            Rare::Negative => &|e| match &e.kind {
                // There is an exponent in a variable.
                ExprKind::Binary { op: BinaryOp::Pow, right, .. } => !matches!(right.kind, ExprKind::Integer(_) | ExprKind::Float(_)),
                ExprKind::Call { function, .. } => function == "pow",
                _ => false,
            },
            Rare::Large => &|e| constant(e).is_some_and(|n| i64::try_from(n).is_err()) || matches!(e.kind, ExprKind::BigInteger(_)),
        };
        if !has(body, matters) {
            continue;
        }
        let mut found = Found { what, names: HashSet::new() };
        loop {
            let before = found.names.len();
            look(body, "", &functions, &mut found);
            if found.names.len() == before {
                break;
            }
        }
        // A function of the program can have the name.
        let is_own = functions.contains_key(if what == Rare::Negative { "pow" } else { "range" });
        replace(body, "", &found, is_own);
    }
}

/// The value of an expression of a few numbers.
fn constant(expr: &Expr) -> Option<i128> {
    match &expr.kind {
        ExprKind::Integer(n) => Some(*n as i128),
        ExprKind::Binary { left, op, right } => {
            let (a, b) = (constant(left)?, constant(right)?);
            match op {
                BinaryOp::Add => a.checked_add(b),
                BinaryOp::Sub => a.checked_sub(b),
                BinaryOp::Mul => a.checked_mul(b),
                // Any number that is too large will do.
                BinaryOp::Pow if b >= 0 => Some(a.saturating_pow(u32::try_from(b).unwrap_or(u32::MAX))),
                BinaryOp::Shl if (0..127).contains(&b) => a.checked_mul(1 << b),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The name of a method without that of its class.
fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

fn each_block<'s>(stmt: &'s Stmt, scope: &str, visit: &mut dyn FnMut(&'s [Stmt], &str)) {
    match &stmt.kind {
        StmtKind::FunctionDef(def) => visit(&def.body, if scope.is_empty() { &def.name } else { scope }),
        StmtKind::ClassDef(def) => visit(&def.body, scope),
        _ => stmt.parts().1.into_iter().for_each(|block| visit(block, scope)),
    }
}

fn any_expr(expr: &Expr, test: &dyn Fn(&Expr) -> bool) -> bool {
    test(expr) || expr.children().into_iter().any(|child| any_expr(child, test))
}

/// Whether there is an expression like that outside of the library.
fn has(body: &[Stmt], test: &dyn Fn(&Expr) -> bool) -> bool {
    body.iter().filter(|stmt| !stmt.pos.in_library()).any(|stmt| {
        let mut found = stmt.parts().0.into_iter().any(|e| any_expr(e, test));
        each_block(stmt, "", &mut |block, _| found = found || has(block, test));
        found
    })
}

fn collect(body: &[Stmt], scope: &str, functions: &mut Functions) {
    for stmt in body {
        if let StmtKind::FunctionDef(def) = &stmt.kind {
            if !stmt.pos.in_library() {
                let scope = if scope.is_empty() { &def.name } else { scope };
                let params = def.params.iter().map(|param| param.name.clone()).collect();
                functions.entry(last(&def.name).into()).or_default().push((scope.into(), params));
            }
        }
        each_block(stmt, scope, &mut |block, scope| collect(block, scope, functions));
    }
}

/// Whether a value can be such a number, or a container can hold one.
fn is_rare(expr: &Expr, scope: &str, found: &Found) -> bool {
    let is = |e: &Expr| is_rare(e, scope, found);
    let known = |scope: &str, name: &str| found.names.contains(&(scope.to_string(), name.to_string()));
    match &expr.kind {
        ExprKind::Name(name) => known(scope, name) || known("", name),
        ExprKind::Conditional { then_value, else_value, .. } => is(then_value) || is(else_value),
        ExprKind::List(items) | ExprKind::Tuple(items) => items.iter().any(is),
        ExprKind::Index { base, .. } => is(base),
        ExprKind::Call { function, args, .. } if function == "range" && args.len() > 1 => is(&args[0]) || is(&args[1]),
        kind if found.what == Rare::Negative => match kind {
            ExprKind::Unary { op: UnaryOp::Neg, operand } => !matches!(operand.kind, ExprKind::Integer(0)),
            ExprKind::Binary { left, op: BinaryOp::Mul | BinaryOp::FloorDiv, right } => is(left) != is(right),
            _ => false,
        },
        ExprKind::BigInteger(_) => true,
        ExprKind::Unary { op: UnaryOp::Neg, operand } => is(operand),
        ExprKind::Binary { left, op, right } => {
            constant(expr).is_some_and(|n| i64::try_from(n).is_err()) || matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul) && (is(left) || is(right))
        }
        _ => false,
    }
}

fn names(target: &Expr, out: &mut Vec<String>) {
    match &target.kind {
        ExprKind::Name(name) => out.push(name.clone()),
        ExprKind::Tuple(items) | ExprKind::Chain(items) => items.iter().for_each(|item| names(item, out)),
        ExprKind::Starred(inner) => names(inner, out),
        _ => {}
    }
}

fn bind(target: &Expr, value: &Expr, scope: &str, found: &mut Found) {
    match (&target.kind, &value.kind) {
        (ExprKind::Tuple(targets), ExprKind::Tuple(values)) if targets.len() == values.len() => {
            targets.iter().zip(values).for_each(|(target, value)| bind(target, value, scope, found));
        }
        _ if is_rare(value, scope, found) => {
            let mut all = Vec::new();
            names(target, &mut all);
            found.names.extend(all.into_iter().map(|name| (scope.to_string(), name)));
        }
        _ => {}
    }
}

fn look_at(expr: &Expr, scope: &str, functions: &Functions, found: &mut Found) {
    if let ExprKind::Call { function: name, args, keywords } | ExprKind::MethodCall { method: name, args, keywords, .. } = &expr.kind {
        for (scope_there, params) in functions.get(last(name)).into_iter().flatten() {
            // A method has the object first.
            let bound = params.first().is_some_and(|name| name == "self") as usize;
            let given = args.iter().enumerate().filter_map(|(i, arg)| Some((params.get(i + bound)?, arg)));
            let named = keywords.iter().filter_map(|(name, arg)| Some((params.iter().find(|param| *param == name)?, arg)));
            let all: Vec<&String> = given.chain(named).filter(|(_, arg)| is_rare(arg, scope, found)).map(|(param, _)| param).collect();
            found.names.extend(all.into_iter().map(|param| (scope_there.clone(), param.clone())));
        }
    }
    if let ExprKind::Comprehension { clauses, .. } | ExprKind::Generator { clauses, .. } = &expr.kind {
        clauses.iter().for_each(|clause| bind(&clause.target, &clause.iterable, scope, found));
    }
    if let ExprKind::Named { name, value } = &expr.kind {
        if is_rare(value, scope, found) {
            found.names.insert((scope.into(), name.clone()));
        }
    }
    expr.children().into_iter().for_each(|child| look_at(child, scope, functions, found));
}

fn look(body: &[Stmt], scope: &str, functions: &Functions, found: &mut Found) {
    for stmt in body.iter().filter(|stmt| !stmt.pos.in_library()) {
        match &stmt.kind {
            StmtKind::FunctionDef(def) => {
                let inner = if scope.is_empty() { &def.name } else { scope };
                for param in &def.params {
                    if param.default.as_ref().is_some_and(|value| is_rare(value, scope, found)) {
                        found.names.insert((inner.to_string(), param.name.clone()));
                    }
                }
            }
            StmtKind::Assign { name, value, .. } if is_rare(value, scope, found) => {
                found.names.insert((scope.into(), name.clone()));
            }
            StmtKind::Unpack { target, value } => bind(target, value, scope, found),
            StmtKind::For { target, iterable, .. } => bind(target, iterable, scope, found),
            _ => {}
        }
        stmt.parts().0.into_iter().for_each(|expr| look_at(expr, scope, functions, found));
        each_block(stmt, scope, &mut |block, scope| look(block, scope, functions, found));
    }
}

/// Builtins that go through what they get from its start to its end.
const READERS: &[&str] = &["all", "any", "enumerate", "filter", "frozenset", "iter", "list", "map", "max", "min", "set", "sorted", "sum", "tuple", "zip"];

/// Replaces `range(...)` where its items are only needed one after the other.
fn replace_range(expr: &mut Expr, scope: &str, found: &Found) {
    if let ExprKind::Call { function, args, keywords } = &mut expr.kind {
        if function == "range" && keywords.is_empty() && args.iter().any(|arg| is_rare(arg, scope, found)) {
            *function = format!("_count{MODULE_MARK}_builtins");
        }
    }
}

fn replace_in(expr: &mut Expr, scope: &str, found: &Found, is_own: bool) {
    expr.children_mut().into_iter().for_each(|child| replace_in(child, scope, found, is_own));
    let pos = expr.pos;
    let power = || format!("_power{MODULE_MARK}_builtins");
    match &mut expr.kind {
        ExprKind::Binary { left, op: BinaryOp::Pow, right } if found.what == Rare::Negative => {
            // One of the base `2.0` is a float anyway, and `2 ** -3` is known to be one.
            let is_known = matches!(left.kind, ExprKind::Float(_)) || matches!(right.kind, ExprKind::Unary { .. });
            if !is_known && is_rare(right, scope, found) {
                let none = || Expr { kind: ExprKind::None, pos };
                let args = vec![std::mem::replace(&mut **left, none()), std::mem::replace(&mut **right, none())];
                expr.kind = ExprKind::Call { function: power(), args, keywords: Vec::new() };
            }
        }
        ExprKind::Call { function, args, keywords } if found.what == Rare::Negative => {
            if function == "pow" && !is_own && args.len() == 2 && keywords.is_empty() && is_rare(&args[1], scope, found) {
                *function = power();
            }
        }
        ExprKind::Call { function, args, .. } if !is_own && READERS.contains(&function.as_str()) => {
            args.iter_mut().for_each(|arg| replace_range(arg, scope, found));
        }
        ExprKind::Comprehension { clauses, .. } | ExprKind::Generator { clauses, .. } if !is_own => {
            clauses.iter_mut().for_each(|clause| replace_range(&mut clause.iterable, scope, found));
        }
        _ => {}
    }
}

fn replace(body: &mut [Stmt], scope: &str, found: &Found, is_own: bool) {
    for stmt in body {
        if stmt.pos.in_library() {
            continue;
        }
        match &mut stmt.kind {
            StmtKind::FunctionDef(def) => {
                let scope = if scope.is_empty() { def.name.clone() } else { scope.to_string() };
                replace(&mut def.body, &scope, found, is_own);
                continue;
            }
            StmtKind::ClassDef(def) => {
                replace(&mut def.body, scope, found, is_own);
                continue;
            }
            StmtKind::For { iterable, .. } if found.what == Rare::Large && !is_own => replace_range(iterable, scope, found),
            // `x **= k`
            StmtKind::AugAssign { name, op: BinaryOp::Pow, value } if found.what == Rare::Negative && is_rare(value, scope, found) => {
                let pos = value.pos;
                let value = std::mem::replace(value, Expr { kind: ExprKind::None, pos });
                let left = Box::new(Expr { kind: ExprKind::Name(name.clone()), pos });
                let power = Expr { kind: ExprKind::Binary { left, op: BinaryOp::Pow, right: Box::new(value) }, pos };
                stmt.kind = StmtKind::Assign { name: name.clone(), annotation: None, value: power };
            }
            _ => {}
        }
        stmt.kind.exprs_mut().into_iter().for_each(|expr| replace_in(expr, scope, found, is_own));
        stmt.kind.blocks_mut().into_iter().for_each(|block| replace(block, scope, found, is_own));
    }
}
