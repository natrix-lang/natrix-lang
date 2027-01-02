//! `yield`, `await`, and generator expressions.
//!
//! A generator expression becomes a function that is called on the spot:
//! `(f(x) for x in items)` is the same as
//!
//! ```text
//! def genexpr(first):
//!     for x in first:
//!         yield f(x)
//! genexpr(items)
//! ```
//!
//! As in Python, only the first iterable is evaluated at once.

use super::*;

/// Builtins that evaluate a generator expression to the end, or need nothing
/// but its items, so that a loop in place can do the work.
const CONSUMERS: &[&str] = &["all", "any", "dict", "list", "max", "min", "sorted", "sum"];

/// Builtins that only make sense around what they iterate over.
pub const ADAPTERS: &[&str] = &["enumerate", "filter", "map", "range", "reversed", "zip"];

impl Parser<'_> {
    pub(super) fn yield_expression(&mut self) -> Result<Expr> {
        let pos = self.pos();
        if !self.can_yield {
            return err(pos, "'yield' outside a function");
        }
        self.advance();
        if self.eat(&TokenKind::From) {
            let value = Box::new(self.expression()?);
            return Ok(Expr { kind: if self.in_await { ExprKind::Await(value) } else { ExprKind::YieldFrom(value) }, pos });
        }
        use TokenKind::*;
        let ends = matches!(self.kind(), Newline | Semicolon | RightParen | Equal | FStringExprEnd | FStringConversion(_) | FStringSpec);
        let value = if ends { Option::None } else { Some(Box::new(self.expression_list()?)) };
        Ok(Expr { kind: ExprKind::Yield(value), pos })
    }

    pub(super) fn await_expression(&mut self) -> Result<Expr> {
        let pos = self.pos();
        if !self.in_async {
            return err(pos, "'await' outside an async function");
        }
        self.advance();
        let value = Box::new(self.nested(|p| p.postfix())?);
        Ok(Expr { kind: ExprKind::Await(value), pos })
    }

    /// Whether the comma here is the last thing in the parentheses.
    pub(super) fn closes_after_comma(&self) -> bool {
        self.tokens.get(self.index + 1).is_some_and(|token| token.kind == TokenKind::RightParen)
    }

    /// Whether a builtin certainly has its original meaning everywhere: its name
    /// only occurs in calls.
    fn is_untouched(&self, name: &str) -> bool {
        self.tokens.iter().enumerate().all(|(i, token)| {
            let is_name = matches!(&token.kind, TokenKind::Identifier(other) if other == name);
            let before = i.checked_sub(1).map(|i| &self.tokens[i].kind);
            let is_call = self.tokens.get(i + 1).is_some_and(|next| next.kind == TokenKind::LeftParen)
                && !matches!(before, Some(TokenKind::Def | TokenKind::Class));
            // `x.name` and `def f(name=...)` have nothing to do with it, but
            // only the first is certain here.
            !is_name || is_call || matches!(before, Some(TokenKind::Dot))
        })
    }

    pub(super) fn takes_all_items(&self, function: &str) -> bool {
        CONSUMERS.contains(&function) && self.is_untouched(function)
    }

    /// Makes a generator expression whose `(` is at `pos`.
    pub(super) fn generator(&self, element: Expr, mut clauses: Vec<Clause>, pos: Pos, consumer: bool) -> Result<Expr> {
        no_yield(&element, &clauses)?;
        let inside = |test: fn(&ExprKind) -> bool| {
            let rest = clauses.iter().skip(1).map(|clause| &clause.iterable);
            let conditions = clauses.iter().flat_map(|clause| &clause.conditions);
            rest.chain(conditions).chain([&element]).find(|expr| expr.has(test)).map(|expr| expr.pos)
        };
        // The first iterable is evaluated outside.
        let first = clauses.first().filter(|clause| matches!(clause.iterable.kind, ExprKind::Async(_)));
        let waits = inside(ExprKind::is_await).or(first.map(|clause| clause.iterable.pos));
        if let (Some(pos), true) = (waits, consumer) {
            return err(pos, "this is an asynchronous generator, which only 'async for' can go through; use a list: [... for ...]");
        }
        if consumer {
            return Ok(Expr { kind: ExprKind::Generator { element: Box::new(element), clauses }, pos });
        }
        if let Some(pos) = inside(|kind| matches!(kind, ExprKind::Named { .. })) {
            return err(pos, "':=' in a generator expression is not supported here; use a list: [... for ...]");
        }
        let args = outside(&mut clauses[0].iterable, &|name| self.is_untouched(name));
        Ok(call_generator("<genexpr>", element, clauses, args, waits.is_some(), pos))
    }
}

/// Replaces what has to be evaluated at once by parameters, and returns it.
/// `is_builtin` tells whether a builtin has its original meaning.
pub fn outside(iterable: &mut Expr, is_builtin: &dyn Fn(&str) -> bool) -> Vec<Expr> {
    fn walk(iterable: &mut Expr, is_builtin: &dyn Fn(&str) -> bool, args: &mut Vec<Expr>) {
        match &mut iterable.kind {
            ExprKind::Integer(_) | ExprKind::BigInteger(_) | ExprKind::Str(_) | ExprKind::Bytes(_) | ExprKind::None => {}
            ExprKind::Async(inner) => walk(inner, &|_| false, args),
            ExprKind::Call { function, args: inner, keywords }
                if ADAPTERS.contains(&function.as_str())
                    && is_builtin(function)
                    && !inner.iter().any(|arg| matches!(arg.kind, ExprKind::Starred(_)))
                    && !keywords.iter().any(|(name, _)| name == "**") =>
            {
                let inner = inner.iter_mut().chain(keywords.iter_mut().map(|(_, value)| value));
                inner.for_each(|arg| walk(arg, is_builtin, args));
            }
            _ => {
                let name = Expr { kind: ExprKind::Name(argument(args.len())), pos: iterable.pos };
                args.push(std::mem::replace(iterable, name));
            }
        }
    }
    let mut args = Vec::new();
    walk(iterable, is_builtin, &mut args);
    args
}

/// The name of a parameter, which cannot be written in a program.
fn argument(index: usize) -> String {
    format!(".{index}")
}

/// Makes the function for a generator expression, which can be asynchronous, and calls it.
pub fn call_generator(name: &str, element: Expr, clauses: Vec<Clause>, args: Vec<Expr>, is_async: bool, pos: Pos) -> Expr {
    let mut body = Stmt { kind: StmtKind::Expr(Expr { pos: element.pos, kind: ExprKind::Yield(Some(Box::new(element))) }), pos };
    for clause in clauses.into_iter().rev() {
        for condition in clause.conditions.into_iter().rev() {
            body = Stmt { pos: condition.pos, kind: StmtKind::If { condition, body: vec![body], else_body: Vec::new() } };
        }
        let (target, iterable) = (clause.target, clause.iterable);
        body = Stmt { pos: iterable.pos, kind: StmtKind::For { target, iterable, body: vec![body], else_body: Vec::new() } };
    }
    let param = |index| Param { name: argument(index), kind: ParamKind::Plain, annotation: None, default: None };
    let def = FunctionDef {
        name: name.into(),
        params: (0..args.len()).map(param).collect(),
        body: vec![body],
        is_async,
        decorators: Vec::new(),
    };
    let callee = Box::new(Expr { kind: ExprKind::Lambda(Box::new(def)), pos });
    Expr { kind: ExprKind::CallValue { callee, args, keywords: Vec::new() }, pos }
}
