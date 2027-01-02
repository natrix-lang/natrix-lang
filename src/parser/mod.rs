//! Recursive-descent parser: tokens to AST.
//!
//! Each expression method handles one precedence level and calls the next
//! tighter one, from `expression` (loosest) down to `atom`.

pub mod ast;
pub mod generators;
pub mod matching;
mod star;

use crate::error::{err, Pos, Result, LIBRARY_FILES, SLICE};
use crate::lexer::token::{Token, TokenKind};
use ast::*;

/// Bounds recursion so that hostile input gives an error, not a stack overflow.
const MAX_DEPTH: u32 = 100;

pub fn parse(tokens: &[Token]) -> Result<Module> {
    let mut parser = Parser {
        tokens,
        index: 0,
        depth: 0,
        loops: 0,
        blocks: 0,
        classes: Vec::new(),
        type_params: Vec::new(),
        params: Vec::new(),
        in_function: false,
        can_yield: false,
        in_async: false,
        in_await: false,
    };
    let mut body = Vec::new();
    while !parser.at(&TokenKind::Eof) {
        parser.statement(&mut body)?;
    }
    Ok(Module { body })
}

struct Parser<'a> {
    tokens: &'a [Token],
    index: usize,
    depth: u32,
    /// Enclosing loops within the current function.
    loops: u32,
    /// Enclosing blocks of any kind.
    blocks: u32,
    /// The names of the enclosing classes.
    classes: Vec<String>,
    /// The type parameters of the enclosing definitions.
    type_params: Vec<String>,
    /// The parameters of the innermost function that is not a lambda.
    params: Vec<String>,
    in_function: bool,
    /// Whether the innermost function is not a lambda.
    can_yield: bool,
    /// Whether it is an `async` one.
    in_async: bool,
    /// Whether it is a method `__await__`, where `yield from` is the same as `await`.
    in_await: bool,
}

impl Parser<'_> {
    fn kind(&self) -> &TokenKind {
        &self.tokens[self.index].kind
    }

    fn pos(&self) -> Pos {
        self.tokens[self.index].pos
    }

    fn at(&self, kind: &TokenKind) -> bool {
        self.kind() == kind
    }

    /// Moves on, but never past the final EOF token.
    fn advance(&mut self) {
        if self.index + 1 < self.tokens.len() {
            self.index += 1;
        }
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        let found = self.at(kind);
        if found {
            self.advance();
        }
        found
    }

    fn expect(&mut self, kind: &TokenKind) -> Result<()> {
        if self.eat(kind) {
            return Ok(());
        }
        err(self.pos(), format!("expected {}, found {}", kind.describe(), self.kind().describe()))
    }

    /// In a class, names such as `__x` belong to that class alone. In library
    /// modules, they are functions of the runtime.
    fn mangled(&self, name: &str) -> String {
        match self.classes.last() {
            Some(class) if name.starts_with("__") && !name.ends_with("__") && self.pos().file() < LIBRARY_FILES => {
                format!("_{}{name}", class.trim_start_matches('_'))
            }
            _ => name.to_string(),
        }
    }

    fn identifier(&mut self) -> Result<String> {
        if let TokenKind::Identifier(name) = self.kind() {
            let name = self.mangled(name);
            self.advance();
            return Ok(name);
        }
        err(self.pos(), format!("expected a name, found {}", self.kind().describe()))
    }

    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.depth >= MAX_DEPTH {
            return err(self.pos(), "code is nested too deeply");
        }
        self.depth += 1;
        let result = parse(self);
        self.depth -= 1;
        result
    }

    // ---- Statements ----

    /// Parses one compound statement, or one line of simple statements.
    fn statement(&mut self, out: &mut Vec<Stmt>) -> Result<()> {
        let pos = self.pos();
        let kind = match self.kind() {
            TokenKind::If => self.if_statement()?,
            TokenKind::While => {
                self.advance();
                let condition = self.named_expression()?;
                let (body, else_body) = self.loop_blocks()?;
                StmtKind::While { condition, body, else_body }
            }
            TokenKind::For => self.for_statement(None)?,
            TokenKind::Async if self.tokens.get(self.index + 1).is_some_and(|next| matches!(next.kind, TokenKind::For | TokenKind::With)) => {
                self.advance();
                if self.at(&TokenKind::For) {
                    self.for_statement(Some(pos))?
                } else {
                    self.advance();
                    self.with_statement(Some(pos))?
                }
            }
            TokenKind::Def | TokenKind::Async => self.function(Vec::new())?,
            TokenKind::At => self.decorated()?,
            TokenKind::Class => self.class(Vec::new())?,
            TokenKind::Try => self.try_statement()?,
            TokenKind::With => {
                self.advance();
                self.with_statement(None)?
            }
            TokenKind::Indent => return err(pos, "unexpected indent"),
            _ => return if self.match_statement(out)? { Ok(()) } else { self.simple_line(out) },
        };
        out.push(Stmt { kind, pos });
        Ok(())
    }

    fn simple_line(&mut self, out: &mut Vec<Stmt>) -> Result<()> {
        loop {
            let pos = self.pos();
            let kind = self.simple_statement()?;
            out.push(Stmt { kind, pos });
            if self.eat(&TokenKind::Semicolon) {
                if self.eat(&TokenKind::Newline) {
                    return Ok(());
                }
                continue;
            }
            return self.expect(&TokenKind::Newline);
        }
    }

    fn simple_statement(&mut self) -> Result<StmtKind> {
        let pos = self.pos();
        match self.kind() {
            TokenKind::Pass => {
                self.advance();
                Ok(StmtKind::Pass)
            }
            // `...`, which is only supported as a statement.
            TokenKind::Dot if self.tokens[self.index..].iter().take(3).all(|token| token.kind == TokenKind::Dot) => {
                for _ in 0..3 {
                    self.advance();
                }
                Ok(StmtKind::Pass)
            }
            TokenKind::Break | TokenKind::Continue => {
                let is_break = self.at(&TokenKind::Break);
                if self.loops == 0 {
                    return err(pos, format!("{} outside a loop", self.kind().describe()));
                }
                self.advance();
                Ok(if is_break { StmtKind::Break } else { StmtKind::Continue })
            }
            TokenKind::Return => {
                if !self.in_function {
                    return err(pos, "'return' outside a function");
                }
                self.advance();
                let ends = matches!(self.kind(), TokenKind::Newline | TokenKind::Semicolon);
                Ok(StmtKind::Return(if ends { None } else { Some(self.expression_list()?) }))
            }
            TokenKind::Del => {
                self.advance();
                let mut targets = Vec::new();
                deleted(self.expression_list()?, &mut targets)?;
                Ok(StmtKind::Delete(targets))
            }
            TokenKind::Raise => {
                self.advance();
                let ends = matches!(self.kind(), TokenKind::Newline | TokenKind::Semicolon);
                let value = if ends { None } else { Some(self.expression()?) };
                let cause = if value.is_some() && self.eat(&TokenKind::From) { Some(self.expression()?) } else { None };
                Ok(StmtKind::Raise { value, cause })
            }
            TokenKind::Assert => {
                self.advance();
                let condition = self.expression()?;
                if matches!(&condition.kind, ExprKind::Tuple(items) if !items.is_empty()) {
                    return err(condition.pos, "this is a tuple, which is always true; remove the parentheses");
                }
                let message = if self.eat(&TokenKind::Comma) { Some(self.expression()?) } else { None };
                Ok(StmtKind::Assert { condition, message })
            }
            TokenKind::Import => {
                self.advance();
                let mut names = vec![self.imported_name(true)?];
                while self.eat(&TokenKind::Comma) {
                    names.push(self.imported_name(true)?);
                }
                Ok(StmtKind::Import(names))
            }
            TokenKind::From => self.import_from(),
            TokenKind::Global | TokenKind::Nonlocal => {
                let is_global = self.at(&TokenKind::Global);
                if !is_global && !self.in_function {
                    return err(pos, "'nonlocal' outside a function");
                }
                self.advance();
                let mut names = vec![self.identifier()?];
                while self.eat(&TokenKind::Comma) {
                    names.push(self.identifier()?);
                }
                Ok(if is_global { StmtKind::Global(names) } else { StmtKind::Nonlocal(names) })
            }
            // `type` is an ordinary name everywhere else.
            TokenKind::Identifier(name)
                if name == "type" && matches!(self.tokens.get(self.index + 1).map(|token| &token.kind), Some(TokenKind::Identifier(_))) =>
            {
                self.type_alias()
            }
            _ => self.expression_statement(),
        }
    }

    /// Parses what follows `from`, which is next.
    fn import_from(&mut self) -> Result<StmtKind> {
        self.advance();
        let mut level = 0;
        while self.eat(&TokenKind::Dot) {
            level += 1;
        }
        let module = if level > 0 && self.at(&TokenKind::Import) { String::new() } else { self.dotted_name()? };
        self.expect(&TokenKind::Import)?;
        let pos = self.pos();
        if self.eat(&TokenKind::Star) {
            if self.in_function || !self.classes.is_empty() {
                return err(pos, "'import *' is only allowed at the top level");
            }
            let names = vec![ImportedName { name: "*".into(), alias: None, pos }];
            return Ok(StmtKind::ImportFrom { level, module, names });
        }
        let brackets = self.eat(&TokenKind::LeftParen);
        let mut names = vec![self.imported_name(false)?];
        while self.eat(&TokenKind::Comma) {
            if brackets && self.at(&TokenKind::RightParen) {
                break;
            }
            names.push(self.imported_name(false)?);
        }
        if brackets {
            self.expect(&TokenKind::RightParen)?;
        }
        Ok(StmtKind::ImportFrom { level, module, names })
    }

    fn imported_name(&mut self, dots: bool) -> Result<ImportedName> {
        let pos = self.pos();
        let name = if dots { self.dotted_name()? } else { self.identifier()? };
        let alias = if self.eat(&TokenKind::As) { Some(self.identifier()?) } else { None };
        Ok(ImportedName { name, alias, pos })
    }

    /// Parses `a.b.c`.
    fn dotted_name(&mut self) -> Result<String> {
        let mut name = self.identifier()?;
        while self.eat(&TokenKind::Dot) {
            name.push('.');
            name.push_str(&self.identifier()?);
        }
        Ok(name)
    }

    fn expression_statement(&mut self) -> Result<StmtKind> {
        let target = self.expression_list()?;
        let annotation = if self.eat(&TokenKind::Colon) {
            let annotation = self.annotation()?;
            if matches!(self.kind(), TokenKind::Newline | TokenKind::Semicolon) {
                // Only says something about the type, which is worked out anyway.
                assignable(&target)?;
                if let (ExprKind::Name(name), false, false) = (&target.kind, self.in_function, self.classes.is_empty()) {
                    return Ok(StmtKind::Declare { name: name.clone(), annotation });
                }
                return Ok(StmtKind::Pass);
            }
            if !self.at(&TokenKind::Equal) {
                return err(self.pos(), format!("expected '=', found {}", self.kind().describe()));
            }
            Some(annotation)
        } else {
            None
        };
        let op = match self.kind() {
            TokenKind::Equal => None,
            TokenKind::PlusEqual => Some(BinaryOp::Add),
            TokenKind::MinusEqual => Some(BinaryOp::Sub),
            TokenKind::StarEqual => Some(BinaryOp::Mul),
            TokenKind::AtEqual => Some(BinaryOp::MatMul),
            TokenKind::SlashEqual => Some(BinaryOp::Div),
            TokenKind::DoubleSlashEqual => Some(BinaryOp::FloorDiv),
            TokenKind::PercentEqual => Some(BinaryOp::Mod),
            TokenKind::DoubleStarEqual => Some(BinaryOp::Pow),
            TokenKind::AmpersandEqual => Some(BinaryOp::BitAnd),
            TokenKind::PipeEqual => Some(BinaryOp::BitOr),
            TokenKind::CaretEqual => Some(BinaryOp::BitXor),
            TokenKind::LeftShiftEqual => Some(BinaryOp::Shl),
            TokenKind::RightShiftEqual => Some(BinaryOp::Shr),
            _ => return Ok(StmtKind::Expr(target)),
        };
        let target = sliced_item(target);
        assignable(&target)?;
        if matches!(target.kind, ExprKind::Tuple(_)) && (op.is_some() || annotation.is_some()) {
            return err(target.pos, "this kind of assignment needs a single target");
        }
        self.advance();
        let mut value = self.expression_list()?;
        if self.at(&TokenKind::Equal) && op.is_none() && annotation.is_none() {
            let pos = target.pos;
            assignable(&target)?;
            let mut targets = vec![target];
            while self.eat(&TokenKind::Equal) {
                let next = self.expression_list()?;
                let target = sliced_item(std::mem::replace(&mut value, next));
                assignable(&target)?;
                targets.push(target);
            }
            return Ok(StmtKind::Unpack { target: Expr { kind: ExprKind::Chain(targets), pos }, value });
        }
        Ok(match (target.kind, op) {
            (ExprKind::Name(name), None) => StmtKind::Assign { name, annotation, value },
            (ExprKind::Name(name), Some(op)) => StmtKind::AugAssign { name, op, value },
            (ExprKind::Index { base, index }, None) => StmtKind::AssignIndex { base: *base, index: *index, value },
            (ExprKind::Index { base, index }, Some(op)) => {
                StmtKind::AugAssignIndex { base: *base, index: *index, op, value }
            }
            (ExprKind::Attribute { object, name }, None) => {
                StmtKind::AssignAttribute { object: *object, name, annotation, value }
            }
            (ExprKind::Attribute { object, name }, Some(op)) => {
                StmtKind::AugAssignAttribute { object: *object, name, op, value }
            }
            (kind, _) => StmtKind::Unpack { target: Expr { kind, pos: target.pos }, value },
        })
    }

    /// Parses the target of a loop and the `in` after it.
    fn loop_target(&mut self) -> Result<Expr> {
        let target = self.target_list()?;
        self.expect(&TokenKind::In)?;
        Ok(target)
    }

    /// Parses `name` or `name, (name, *name)`, where names can also be items
    /// and attributes.
    fn target_list(&mut self) -> Result<Expr> {
        self.nested(|p| {
            let pos = p.pos();
            let mut targets = Vec::new();
            let mut is_tuple = false;
            loop {
                let pos = p.pos();
                if p.eat(&TokenKind::LeftParen) {
                    targets.push(p.target_list()?);
                    p.expect(&TokenKind::RightParen)?;
                } else {
                    let starred = p.eat(&TokenKind::Star);
                    let target = p.postfix()?;
                    if !matches!(target.kind, ExprKind::Name(_) | ExprKind::Attribute { .. } | ExprKind::Index { .. } | ExprKind::Slice { .. }) {
                        return err(pos, "expected a name, an item or an attribute");
                    }
                    let target = sliced_item(target);
                    targets.push(if starred { Expr { kind: ExprKind::Starred(Box::new(target)), pos } } else { target });
                }
                if !p.eat(&TokenKind::Comma) {
                    break;
                }
                is_tuple = true;
                if matches!(p.kind(), TokenKind::In | TokenKind::RightParen) {
                    break;
                }
            }
            let target =
                if is_tuple { Expr { kind: ExprKind::Tuple(targets), pos } } else { targets.remove(0) };
            assignable(&target)?;
            Ok(target)
        })
    }

    /// Parses a type, or several with `|` between them.
    fn annotation(&mut self) -> Result<Annotation> {
        let mut types = vec![self.single_annotation()?];
        while self.eat(&TokenKind::Pipe) {
            types.push(self.single_annotation()?);
        }
        Ok(Annotation::union(types))
    }

    fn single_annotation(&mut self) -> Result<Annotation> {
        self.nested(|p| {
            let start = p.index;
            let name = match p.kind() {
                // As in `*args: *Ts`.
                TokenKind::Star => {
                    p.advance();
                    p.expression()?;
                    return Ok(Annotation { name: String::new(), args: Vec::new() });
                }
                TokenKind::Identifier(name) => p.mangled(name),
                TokenKind::None => "None".into(),
                // As in `tuple[int, ...]`.
                TokenKind::Dot => {
                    for _ in 0..3 {
                        p.expect(&TokenKind::Dot)?;
                    }
                    return Ok(Annotation { name: "...".into(), args: Vec::new() });
                }
                _ => {
                    p.expression()?;
                    return Ok(Annotation { name: String::new(), args: Vec::new() });
                }
            };
            p.advance();
            let mut result = Annotation { name, args: Vec::new() };
            while p.eat(&TokenKind::Dot) {
                let part = p.identifier()?;
                result.name.push('.');
                result.name.push_str(&part);
            }
            if p.eat(&TokenKind::LeftBracket) {
                while !p.at(&TokenKind::RightBracket) {
                    result.args.push(p.annotation()?);
                    if !p.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                p.expect(&TokenKind::RightBracket)?;
            }
            use TokenKind::*;
            if !matches!(p.kind(), RightBracket | RightParen | Comma | Colon | Equal | Pipe | Newline | Semicolon) {
                // It is something else, such as `Field(gt=0)`.
                p.index = start;
                p.expression()?;
                return Ok(Annotation { name: String::new(), args: Vec::new() });
            }
            if p.type_params.contains(&result.name) {
                result = Annotation { name: String::new(), args: Vec::new() };
            }
            Ok(result)
        })
    }

    /// Parses the clauses of a comprehension.
    fn at_clause(&self) -> bool {
        let next = self.tokens.get(self.index + 1).map(|token| &token.kind);
        self.at(&TokenKind::For) || self.at(&TokenKind::Async) && next == Some(&TokenKind::For)
    }

    /// Marks what follows `async for` or `async with`.
    fn waiting(&self, value: Expr, word: &str, pos: Pos) -> Result<Expr> {
        if !self.in_async {
            return err(pos, format!("'async {word}' outside an async function"));
        }
        Ok(Expr { pos: value.pos, kind: ExprKind::Async(Box::new(value)) })
    }

    fn clauses(&mut self) -> Result<Vec<Clause>> {
        let mut clauses = Vec::new();
        while self.at_clause() {
            let start = self.pos();
            let is_async = self.eat(&TokenKind::Async);
            self.expect(&TokenKind::For)?;
            let target = self.loop_target()?;
            only_names(&target)?;
            let mut iterable = self.or_expression()?;
            if is_async {
                iterable = self.waiting(iterable, "for", start)?;
            }
            let mut conditions = Vec::new();
            while self.eat(&TokenKind::If) {
                let condition = self.or_expression()?;
                conditions.push(self.named(condition)?);
            }
            clauses.push(Clause { target, iterable, conditions });
        }
        Ok(clauses)
    }

    /// Parses `if` or `elif`; an `elif` becomes a nested `if` in `else_body`.
    fn if_statement(&mut self) -> Result<StmtKind> {
        self.advance();
        let condition = self.named_expression()?;
        let body = self.block()?;
        let pos = self.pos();
        let else_body = if self.at(&TokenKind::Elif) {
            let kind = self.nested(|p| p.if_statement())?;
            vec![Stmt { kind, pos }]
        } else {
            self.else_block()?
        };
        Ok(StmtKind::If { condition, body, else_body })
    }

    fn else_block(&mut self) -> Result<Vec<Stmt>> {
        if self.eat(&TokenKind::Else) {
            self.block()
        } else {
            Ok(Vec::new())
        }
    }

    fn loop_blocks(&mut self) -> Result<(Vec<Stmt>, Vec<Stmt>)> {
        self.loops += 1;
        let body = self.block();
        self.loops -= 1;
        Ok((body?, self.else_block()?))
    }

    fn try_statement(&mut self) -> Result<StmtKind> {
        let start = self.pos();
        self.advance();
        let mut starred = None;
        let body = self.block()?;
        let mut handlers: Vec<Handler> = Vec::new();
        while self.at(&TokenKind::Except) {
            let pos = self.pos();
            if handlers.last().is_some_and(|last| last.classes.is_none()) {
                return err(pos, "an 'except' without a class must be the last one");
            }
            self.advance();
            let star = self.eat(&TokenKind::Star);
            if starred.is_some_and(|starred| starred != star) {
                return err(pos, "cannot have both 'except' and 'except*' on the same 'try'");
            }
            starred = Some(star);
            if star && self.at(&TokenKind::Colon) {
                return err(self.pos(), "expected one or more exception types");
            }
            let (mut classes, mut name) = (None, None);
            if !self.at(&TokenKind::Colon) {
                let wanted = self.expression()?;
                classes = Some(if let ExprKind::Tuple(items) = wanted.kind { items } else { vec![wanted] });
                if self.eat(&TokenKind::As) {
                    name = Some(self.identifier()?);
                }
            }
            handlers.push(Handler { classes, name, body: self.block()?, pos });
        }
        let else_body = if handlers.is_empty() { Vec::new() } else { self.else_block()? };
        let has_finally = self.eat(&TokenKind::Finally);
        if handlers.is_empty() && !has_finally {
            return err(self.pos(), format!("expected 'except' or 'finally', found {}", self.kind().describe()));
        }
        let finally_body = if has_finally { self.block()? } else { Vec::new() };
        if starred == Some(true) {
            return star::expand(body, handlers, else_body, finally_body, start);
        }
        Ok(StmtKind::Try { body, handlers, else_body, finally_body })
    }

    /// Parses a loop from `for` on. `waits` has the position of an `async` before it.
    fn for_statement(&mut self, waits: Option<Pos>) -> Result<StmtKind> {
        self.advance();
        let target = self.loop_target()?;
        let mut iterable = self.expression_list()?;
        if let Some(pos) = waits {
            iterable = self.waiting(iterable, "for", pos)?;
        }
        let (body, else_body) = self.loop_blocks()?;
        Ok(StmtKind::For { target, iterable, body, else_body })
    }

    /// Parses what follows `with`. `waits` has the position of an `async` before it.
    fn with_statement(&mut self, waits: Option<Pos>) -> Result<StmtKind> {
        // Parentheses can enclose all managers, or be part of the first one.
        let start = self.index;
        let mut managers = Vec::new();
        if self.eat(&TokenKind::LeftParen) {
            let list = self.managers(&TokenKind::RightParen);
            if list.is_ok() && self.eat(&TokenKind::RightParen) && self.at(&TokenKind::Colon) {
                managers = list?;
            }
        }
        if managers.is_empty() {
            self.index = start;
            managers = self.managers(&TokenKind::Colon)?;
        }
        if let Some(pos) = waits {
            let mark = |(manager, target)| Ok((self.waiting(manager, "with", pos)?, target));
            managers = managers.into_iter().map(mark).collect::<Result<_>>()?;
        }
        let mut body = self.block()?;
        let (manager, target) = managers.remove(0);
        for (manager, target) in managers.into_iter().rev() {
            let pos = manager.pos;
            body = vec![Stmt { kind: StmtKind::With { manager, target, body }, pos }];
        }
        Ok(StmtKind::With { manager, target, body })
    }

    /// Parses `manager as target, ...` up to `end`.
    fn managers(&mut self, end: &TokenKind) -> Result<Vec<(Expr, Option<Expr>)>> {
        let mut managers = Vec::new();
        loop {
            let manager = self.expression()?;
            let target = if self.eat(&TokenKind::As) {
                let target = sliced_item(self.postfix()?);
                assignable(&target)?;
                Some(target)
            } else {
                None
            };
            managers.push((manager, target));
            if !self.eat(&TokenKind::Comma) || self.at(end) {
                return Ok(managers);
            }
        }
    }

    fn in_block_of_class(&self) -> bool {
        !self.in_function && !self.classes.is_empty() && self.blocks > self.classes.len() as u32
    }

    fn class(&mut self, decorators: Vec<Expr>) -> Result<StmtKind> {
        if self.in_block_of_class() {
            return err(self.pos(), "a class in a class must be directly in its body, not in a block there");
        }
        self.advance();
        let name = self.identifier()?;
        let params = self.type_parameters()?;
        let outer_params = self.type_params.len();
        let mut is_generic = !params.is_empty();
        self.type_params.extend(params);
        let mut bases: Vec<(String, Pos)> = Vec::new();
        let mut made_base = None;
        let mut options = Vec::new();
        if self.eat(&TokenKind::LeftParen) {
            while !self.at(&TokenKind::RightParen) {
                let mut base = self.expression()?;
                if let ExprKind::Index { base: inner, .. } = base.kind {
                    // `Box[int]`
                    is_generic = true;
                    base = *inner;
                }
                if self.at(&TokenKind::Equal) && matches!(&base.kind, ExprKind::Name(name) if name == "metaclass") {
                    // Only for abstract classes, see `made_classes`.
                    self.advance();
                    let class = self.expression()?;
                    let Some(name) = class.dotted() else { return err(class.pos, "expected the name of a metaclass") };
                    bases.push((format!("{METACLASS}{name}"), class.pos));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                    continue;
                }
                if self.at(&TokenKind::Equal) {
                    self.advance();
                    let name = base.dotted().unwrap_or_default();
                    bases.push((format!("{OPTION}{name}"), base.pos));
                    options.push((name, self.expression()?));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                    continue;
                }
                if matches!(base.kind, ExprKind::Call { .. } | ExprKind::MethodCall { .. }) && made_base.is_none() {
                    bases.push((String::new(), base.pos));
                    made_base = Some(base);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                    continue;
                }
                let Some(name) = base.dotted() else { return err(base.pos, "expected the name of a base class") };
                if bases.iter().any(|(other, _)| *other == name) {
                    return err(base.pos, format!("duplicate base class '{name}'"));
                }
                bases.push((name, base.pos));
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RightParen)?;
        }
        if bases.last().is_some_and(|(name, _)| name == "object") {
            // Every class derives from it anyway.
            bases.pop();
        }
        if is_generic {
            bases.push((GENERIC.into(), self.pos()));
        }
        let outer = (self.in_function, self.blocks, self.loops, self.can_yield, self.in_async);
        (self.in_function, self.blocks, self.loops, self.can_yield, self.in_async) =
            (false, self.classes.len() as u32, 0, false, false);
        self.classes.push(name.clone());
        let body = self.block();
        self.classes.pop();
        self.type_params.truncate(outer_params);
        (self.in_function, self.blocks, self.loops, self.can_yield, self.in_async) = outer;
        Ok(StmtKind::ClassDef(ClassDef { name, bases, made_base, options, has_more: false, body: body?, decorators }))
    }

    /// Parses decorators and the function or class after them.
    fn decorated(&mut self) -> Result<StmtKind> {
        let mut decorators = Vec::new();
        while self.eat(&TokenKind::At) {
            decorators.push(self.expression()?);
            self.expect(&TokenKind::Newline)?;
        }
        if self.at(&TokenKind::Class) {
            return self.class(decorators);
        }
        if !matches!(self.kind(), TokenKind::Def | TokenKind::Async) {
            let found = self.kind().describe();
            return err(self.pos(), format!("expected a function or class after its decorator, found {found}"));
        }
        self.function(decorators)
    }

    fn function(&mut self, decorators: Vec<Expr>) -> Result<StmtKind> {
        if self.in_block_of_class() {
            return err(self.pos(), "a method must be directly in the body of its class, not in a block there");
        }
        let is_async = self.eat(&TokenKind::Async);
        self.expect(&TokenKind::Def)?;
        let name = self.identifier()?;
        let outer_params = self.type_params.len();
        let type_params = self.type_parameters()?;
        self.type_params.extend(type_params);
        self.expect(&TokenKind::LeftParen)?;
        let params = self.parameters(&TokenKind::RightParen)?;
        self.expect(&TokenKind::RightParen)?;
        if self.eat(&TokenKind::Arrow) {
            self.annotation()?;
        }
        let outer = (self.in_function, self.loops, self.can_yield, self.in_async);
        (self.in_function, self.loops, self.can_yield, self.in_async) = (true, 0, true, is_async);
        let around = std::mem::replace(&mut self.params, params.iter().map(|param| param.name.clone()).collect());
        let in_await = std::mem::replace(&mut self.in_await, name == "__await__" && !is_async);
        let body = self.block();
        let is_await = std::mem::replace(&mut self.in_await, in_await);
        self.type_params.truncate(outer_params);
        self.params = around;
        (self.in_function, self.loops, self.can_yield, self.in_async) = outer;
        let mut def = FunctionDef { name, params, body: body?, is_async, decorators };
        def.is_async |= is_await && def.has(ExprKind::is_await);
        Ok(StmtKind::FunctionDef(def))
    }

    /// Parses `[T, *Ts, **P]` after the name of a definition, and returns the names.
    /// What the types can be does not matter.
    fn type_parameters(&mut self) -> Result<Vec<String>> {
        let mut names: Vec<String> = Vec::new();
        if !self.eat(&TokenKind::LeftBracket) {
            return Ok(names);
        }
        loop {
            if !self.eat(&TokenKind::Star) {
                self.eat(&TokenKind::DoubleStar);
            }
            let pos = self.pos();
            let name = self.identifier()?;
            if names.contains(&name) {
                return err(pos, format!("duplicate type parameter '{name}'"));
            }
            names.push(name);
            if self.eat(&TokenKind::Colon) {
                self.expression()?;
            }
            if self.eat(&TokenKind::Equal) {
                self.eat(&TokenKind::Star);
                self.expression()?;
            }
            if !self.eat(&TokenKind::Comma) || self.at(&TokenKind::RightBracket) {
                break;
            }
        }
        self.expect(&TokenKind::RightBracket)?;
        Ok(names)
    }

    /// Parses `type Name[T] = ...`, where `type` is next.
    fn type_alias(&mut self) -> Result<StmtKind> {
        self.advance();
        let name = self.identifier()?;
        let params = self.type_parameters()?;
        self.expect(&TokenKind::Equal)?;
        Ok(StmtKind::TypeAlias { name, params, value: self.annotation()? })
    }

    /// Parses `lambda parameters: expression`.
    fn lambda(&mut self) -> Result<Expr> {
        let pos = self.pos();
        self.advance();
        let params = self.parameters(&TokenKind::Colon)?;
        self.expect(&TokenKind::Colon)?;
        let outer = (self.can_yield, self.in_async);
        (self.can_yield, self.in_async) = (true, false);
        let value = self.expression();
        (self.can_yield, self.in_async) = outer;
        let value = value?;
        let body = vec![Stmt { pos: value.pos, kind: StmtKind::Return(Some(value)) }];
        let def = FunctionDef { name: "<lambda>".into(), params, body, is_async: false, decorators: Vec::new() };
        Ok(Expr { kind: ExprKind::Lambda(Box::new(def)), pos })
    }

    /// Parses parameters up to `end`, which is a colon for a lambda.
    fn parameters(&mut self, end: &TokenKind) -> Result<Vec<Param>> {
        let mut params: Vec<Param> = Vec::new();
        // The kind of parameters without stars at this point.
        let mut plain = ParamKind::Plain;
        while !self.at(end) {
            let pos = self.pos();
            if params.last().is_some_and(|p| p.kind == ParamKind::KeywordRest) {
                return err(pos, "no parameter can follow '**'");
            }
            let mut kind = plain;
            if self.eat(&TokenKind::Slash) {
                let misplaced = params.is_empty() || params.iter().any(|p| p.kind != ParamKind::Plain);
                if misplaced || plain != ParamKind::Plain {
                    return err(pos, "'/' must follow plain parameters");
                }
                params.iter_mut().for_each(|p| p.kind = ParamKind::PositionalOnly);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                continue;
            } else if self.eat(&TokenKind::Star) {
                if plain == ParamKind::KeywordOnly {
                    return err(pos, "'*' can only be used once");
                }
                plain = ParamKind::KeywordOnly;
                if self.eat(&TokenKind::Comma) {
                    if self.at(end) || self.at(&TokenKind::DoubleStar) {
                        return err(self.pos(), "expected a parameter after '*'");
                    }
                    continue;
                }
                kind = ParamKind::Rest;
            } else if self.eat(&TokenKind::DoubleStar) {
                kind = ParamKind::KeywordRest;
            }
            let name = self.identifier()?;
            if params.iter().any(|p| p.name == name) {
                return err(pos, format!("duplicate parameter '{name}'"));
            }
            let annotated = *end != TokenKind::Colon && self.eat(&TokenKind::Colon);
            let annotation = if annotated { Some(self.annotation()?) } else { None };
            let mut default = None;
            if self.at(&TokenKind::Equal) {
                if matches!(kind, ParamKind::Rest | ParamKind::KeywordRest) {
                    return err(self.pos(), "a parameter with a star cannot have a default");
                }
                self.advance();
                default = Some(self.expression()?);
            } else if kind == ParamKind::Plain && params.last().is_some_and(|p| p.default.is_some()) {
                return err(pos, "a parameter without a default cannot follow one with a default");
            }
            params.push(Param { name, kind, annotation, default });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        Ok(params)
    }

    /// Parses `: NEWLINE INDENT statements DEDENT`, or `: simple statements`.
    fn block(&mut self) -> Result<Vec<Stmt>> {
        self.expect(&TokenKind::Colon)?;
        let mut body = Vec::new();
        if !self.eat(&TokenKind::Newline) {
            self.simple_line(&mut body)?;
            return Ok(body);
        }
        self.expect(&TokenKind::Indent)?;
        self.blocks += 1;
        while !self.eat(&TokenKind::Dedent) {
            self.nested(|p| p.statement(&mut body))?;
        }
        self.blocks -= 1;
        Ok(body)
    }

    // ---- Expressions, loosest binding first ----

    /// Parses an expression, or a tuple without parentheses. Also `yield`.
    fn expression_list(&mut self) -> Result<Expr> {
        if self.at(&TokenKind::Yield) {
            return self.yield_expression();
        }
        self.items(|p| p.expression())
    }

    /// Parses `*target`, or an item of a tuple. Whether a star is allowed is
    /// decided by what is done with the tuple.
    fn starred(&mut self, item: fn(&mut Self) -> Result<Expr>) -> Result<Expr> {
        let pos = self.pos();
        if !self.eat(&TokenKind::Star) {
            return item(self);
        }
        let target = Box::new(self.nested(|p| p.operators(0))?);
        Ok(Expr { kind: ExprKind::Starred(target), pos })
    }

    fn items(&mut self, item: fn(&mut Self) -> Result<Expr>) -> Result<Expr> {
        let first = self.starred(item)?;
        if !self.at(&TokenKind::Comma) {
            return Ok(first);
        }
        let pos = first.pos;
        let mut items = vec![first];
        while self.eat(&TokenKind::Comma) {
            use TokenKind::*;
            let ends = matches!(
                self.kind(),
                Newline | Semicolon | Equal | Colon | RightParen | RightBracket | FStringExprEnd | FStringDebug(_)
                    | FStringConversion(_) | FStringSpec
            );
            if ends {
                break;
            }
            items.push(self.starred(item)?);
        }
        Ok(Expr { kind: ExprKind::Tuple(items), pos })
    }

    /// Parses an expression that can be `name := value` without parentheses.
    fn named_expression(&mut self) -> Result<Expr> {
        let expr = self.expression()?;
        self.named(expr)
    }

    /// Parses `:= value` if it follows `expr`.
    fn named(&mut self, expr: Expr) -> Result<Expr> {
        if !self.at(&TokenKind::ColonEqual) {
            return Ok(expr);
        }
        let ExprKind::Name(name) = expr.kind else {
            return err(expr.pos, "':=' can only assign to a name");
        };
        self.advance();
        let value = Box::new(self.expression()?);
        Ok(Expr { kind: ExprKind::Named { name, value }, pos: expr.pos })
    }

    fn expression(&mut self) -> Result<Expr> {
        // Counts as two levels, because it needs many more stack frames than a
        // nested block does.
        self.depth += 1;
        let result = self.nested(|p| {
            if p.at(&TokenKind::Lambda) {
                return p.lambda();
            }
            let value = p.or_expression()?;
            if !p.at(&TokenKind::If) {
                return Ok(value);
            }
            p.advance();
            let condition = p.or_expression()?;
            p.expect(&TokenKind::Else)?;
            let else_value = p.expression()?;
            Ok(Expr {
                pos: value.pos,
                kind: ExprKind::Conditional {
                    condition: Box::new(condition),
                    then_value: Box::new(value),
                    else_value: Box::new(else_value),
                },
            })
        });
        self.depth -= 1;
        result
    }

    fn or_expression(&mut self) -> Result<Expr> {
        let mut left = self.and_expression()?;
        while self.eat(&TokenKind::Or) {
            left = logical(left, LogicalOp::Or, self.and_expression()?);
        }
        Ok(left)
    }

    fn and_expression(&mut self) -> Result<Expr> {
        let mut left = self.not_expression()?;
        while self.eat(&TokenKind::And) {
            left = logical(left, LogicalOp::And, self.not_expression()?);
        }
        Ok(left)
    }

    fn not_expression(&mut self) -> Result<Expr> {
        let pos = self.pos();
        if !self.eat(&TokenKind::Not) {
            return self.comparison();
        }
        let operand = Box::new(self.nested(|p| p.not_expression())?);
        Ok(Expr { kind: ExprKind::Unary { op: UnaryOp::Not, operand }, pos })
    }

    fn comparison(&mut self) -> Result<Expr> {
        let first = self.operators(0)?;
        let negated = self.at(&TokenKind::Not);
        if negated || self.at(&TokenKind::In) {
            self.advance();
            if negated {
                self.expect(&TokenKind::In)?;
            }
            let container = Box::new(self.operators(0)?);
            let pos = first.pos;
            return Ok(Expr { kind: ExprKind::Contains { item: Box::new(first), container, negated }, pos });
        }
        if self.eat(&TokenKind::Is) {
            let negated = self.eat(&TokenKind::Not);
            let (pos, right) = (first.pos, Box::new(self.operators(0)?));
            return Ok(Expr { kind: ExprKind::Is { left: Box::new(first), right, negated }, pos });
        }
        let mut rest = Vec::new();
        loop {
            let op = match self.kind() {
                TokenKind::EqualEqual => CompareOp::Eq,
                TokenKind::NotEqual => CompareOp::Ne,
                TokenKind::Less => CompareOp::Lt,
                TokenKind::LessEqual => CompareOp::Le,
                TokenKind::Greater => CompareOp::Gt,
                TokenKind::GreaterEqual => CompareOp::Ge,
                _ => break,
            };
            self.advance();
            rest.push((op, self.operators(0)?));
        }
        if rest.is_empty() {
            return Ok(first);
        }
        Ok(Expr { pos: first.pos, kind: ExprKind::Compare { first: Box::new(first), rest } })
    }

    /// Parses binary operators that bind at least as tightly as `level`. One
    /// function for all of them needs less stack than one each.
    fn operators(&mut self, level: u32) -> Result<Expr> {
        let mut left = self.factor()?;
        loop {
            let (op, binds) = match self.kind() {
                TokenKind::Pipe => (BinaryOp::BitOr, 0),
                TokenKind::Caret => (BinaryOp::BitXor, 1),
                TokenKind::Ampersand => (BinaryOp::BitAnd, 2),
                TokenKind::LeftShift => (BinaryOp::Shl, 3),
                TokenKind::RightShift => (BinaryOp::Shr, 3),
                TokenKind::Plus => (BinaryOp::Add, 4),
                TokenKind::Minus => (BinaryOp::Sub, 4),
                TokenKind::Star => (BinaryOp::Mul, 5),
                TokenKind::At => (BinaryOp::MatMul, 5),
                TokenKind::Slash => (BinaryOp::Div, 5),
                TokenKind::DoubleSlash => (BinaryOp::FloorDiv, 5),
                TokenKind::Percent => (BinaryOp::Mod, 5),
                _ => return Ok(left),
            };
            if binds < level {
                return Ok(left);
            }
            let pos = self.pos();
            self.advance();
            left = binary(left, op, self.operators(binds + 1)?, pos);
        }
    }

    fn factor(&mut self) -> Result<Expr> {
        let pos = self.pos();
        let op = match self.kind() {
            TokenKind::Minus => UnaryOp::Neg,
            TokenKind::Plus => UnaryOp::Pos,
            TokenKind::Tilde => UnaryOp::Invert,
            _ => return self.power(),
        };
        self.advance();
        let operand = Box::new(self.nested(|p| p.factor())?);
        Ok(Expr { kind: ExprKind::Unary { op, operand }, pos })
    }

    /// `**` binds tighter than unary minus on its left, looser on its right,
    /// and is right-associative.
    fn power(&mut self) -> Result<Expr> {
        let base = self.postfix()?;
        let pos = self.pos();
        if !self.eat(&TokenKind::DoubleStar) {
            return Ok(base);
        }
        let exponent = self.nested(|p| p.factor())?;
        Ok(binary(base, BinaryOp::Pow, exponent, pos))
    }

    fn postfix(&mut self) -> Result<Expr> {
        if self.at(&TokenKind::Await) {
            return self.await_expression();
        }
        let mut expr = self.atom()?;
        loop {
            match self.kind() {
                TokenKind::LeftParen => {
                    let pos = expr.pos;
                    let consumer = if let ExprKind::Name(name) = &expr.kind { self.takes_all_items(name) } else { false };
                    let (args, keywords) = self.arguments(consumer)?;
                    let kind = match expr.kind {
                        ExprKind::Name(function) => ExprKind::Call { function, args, keywords },
                        _ => ExprKind::CallValue { callee: Box::new(expr), args, keywords },
                    };
                    expr = Expr { kind, pos };
                }
                TokenKind::LeftBracket => expr = self.subscript(expr)?,
                TokenKind::Dot => expr = self.method_call(expr)?,
                _ => return Ok(expr),
            }
        }
    }

    /// Parses `.name` or `.method(arguments)`.
    fn method_call(&mut self, object: Expr) -> Result<Expr> {
        let pos = self.pos();
        self.advance();
        let method = self.identifier()?;
        if !self.at(&TokenKind::LeftParen) {
            return Ok(Expr { kind: ExprKind::Attribute { object: Box::new(object), name: method }, pos });
        }
        let (args, keywords) = self.arguments(method == "join" && matches!(object.kind, ExprKind::Str(_)))?;
        let object = Box::new(object);
        Ok(Expr { kind: ExprKind::MethodCall { object, method, args, keywords }, pos })
    }

    /// Parses `[index]`, `[lower:upper]` or `[lower:upper:step]`.
    fn subscript(&mut self, base: Expr) -> Result<Expr> {
        let pos = self.pos();
        let base = Box::new(base);
        self.expect(&TokenKind::LeftBracket)?;
        let lower = if self.at(&TokenKind::Colon) { None } else { Some(Box::new(self.items(|p| p.named_expression())?)) };
        let kind = if self.eat(&TokenKind::Colon) {
            let ends = matches!(self.kind(), TokenKind::RightBracket | TokenKind::Colon);
            let upper = if ends { None } else { Some(Box::new(self.expression()?)) };
            let has_step = self.eat(&TokenKind::Colon) && !self.at(&TokenKind::RightBracket);
            let step = if has_step { Some(Box::new(self.expression()?)) } else { None };
            ExprKind::Slice { base, lower, upper, step }
        } else {
            ExprKind::Index { base, index: lower.expect("parsed above") }
        };
        self.expect(&TokenKind::RightBracket)?;
        Ok(Expr { kind, pos })
    }

    /// `consumer` is set for functions that take all items of a generator
    /// expression at once.
    #[allow(clippy::type_complexity)]
    fn arguments(&mut self, consumer: bool) -> Result<(Vec<Expr>, Vec<(String, Expr)>)> {
        let start = self.pos();
        self.expect(&TokenKind::LeftParen)?;
        let mut args = Vec::new();
        let mut keywords: Vec<(String, Expr)> = Vec::new();
        while !self.at(&TokenKind::RightParen) {
            let pos = self.pos();
            if self.eat(&TokenKind::DoubleStar) {
                keywords.push(("**".into(), self.expression()?));
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                continue;
            }
            let star = self.eat(&TokenKind::Star);
            let mut value = self.named_expression()?;
            if star {
                value = Expr { kind: ExprKind::Starred(Box::new(value)), pos };
            }
            if self.at_clause() {
                if star {
                    return err(self.pos(), "put parentheses around this generator expression");
                }
                let is_only = args.is_empty() && keywords.is_empty();
                let clauses = self.clauses()?;
                if !is_only || (self.at(&TokenKind::Comma) && !self.closes_after_comma()) {
                    return err(pos, "put parentheses around this generator expression, as it is not the only argument");
                }
                args.push(self.generator(value, clauses, start, consumer)?);
                self.eat(&TokenKind::Comma);
                break;
            }
            if self.eat(&TokenKind::Equal) {
                let ExprKind::Name(name) = value.kind else {
                    return err(pos, "expected a parameter name before '='");
                };
                if keywords.iter().any(|(n, _)| *n == name) {
                    return err(pos, format!("keyword argument '{name}' is repeated"));
                }
                keywords.push((name, self.expression()?));
            } else if keywords.is_empty() || star && !keywords.iter().any(|(name, _)| name == "**") {
                args.push(value);
            } else {
                return err(pos, "positional argument follows keyword argument");
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RightParen)?;
        Ok((args, keywords))
    }

    /// Parses string literals. Adjacent ones are joined: "a" "b" is "ab".
    fn string(&mut self) -> Result<Expr> {
        let pos = self.pos();
        let mut parts = Vec::new();
        let mut bytes: Option<String> = None;
        while let TokenKind::Bytes(text) = self.kind() {
            bytes.get_or_insert_default().push_str(text);
            self.advance();
        }
        let is_text = matches!(self.kind(), TokenKind::Str(_) | TokenKind::FStringStart);
        if let Some(bytes) = bytes {
            if is_text {
                return err(self.pos(), "cannot mix bytes and nonbytes literals");
            }
            return Ok(Expr { kind: ExprKind::Bytes(bytes), pos });
        }
        loop {
            if let TokenKind::Str(text) = self.kind() {
                push_text(&mut parts, text);
                self.advance();
            } else if self.eat(&TokenKind::FStringStart) {
                self.fstring_parts(&mut parts)?;
                self.expect(&TokenKind::FStringEnd)?;
            } else {
                break;
            }
        }
        if let TokenKind::Bytes(_) = self.kind() {
            return err(self.pos(), "cannot mix bytes and nonbytes literals");
        }
        let kind = match &mut parts[..] {
            [] => ExprKind::Str(String::new()),
            [FStringPart::Text(text)] => ExprKind::Str(std::mem::take(text)),
            _ => ExprKind::FString(parts),
        };
        Ok(Expr { kind, pos })
    }

    fn fstring_parts(&mut self, parts: &mut Vec<FStringPart>) -> Result<()> {
        loop {
            if let TokenKind::FStringText(text) = self.kind() {
                push_text(parts, text);
                self.advance();
                continue;
            }
            if !self.eat(&TokenKind::FStringExprStart) {
                return Ok(());
            }
            let value = self.expression_list()?;
            let mut conversion = None;
            let mut debug = false;
            if let TokenKind::FStringDebug(text) = self.kind() {
                push_text(parts, text);
                debug = true;
                self.advance();
            }
            if let TokenKind::FStringConversion(c) = *self.kind() {
                conversion = Some(c);
                self.advance();
            }
            let mut spec = Vec::new();
            if self.eat(&TokenKind::FStringSpec) {
                self.fstring_parts(&mut spec)?;
            } else if debug && conversion.is_none() {
                conversion = Some('r');
            }
            self.expect(&TokenKind::FStringExprEnd)?;
            parts.push(FStringPart::Value { value, conversion, spec });
        }
    }

    // These two are separate from `atom` to keep its stack frame small: it is
    // on the stack once for every level of nesting.

    /// Parses `[...]`.
    fn list_display(&mut self) -> Result<Expr> {
        let pos = self.pos();
        self.advance();
        let mut items = Vec::new();
        while !self.at(&TokenKind::RightBracket) {
            items.push(self.starred(|p| p.named_expression())?);
            if self.at_clause() && items.len() == 1 && !matches!(items[0].kind, ExprKind::Starred(_)) {
                let element = Box::new(items.remove(0));
                let clauses = self.clauses()?;
                no_yield(&element, &clauses)?;
                self.expect(&TokenKind::RightBracket)?;
                return Ok(Expr { kind: ExprKind::Comprehension { element, value: None, clauses }, pos });
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RightBracket)?;
        Ok(Expr { kind: ExprKind::List(items), pos })
    }

    /// Parses the rest of a set after its first item.
    fn set_display(&mut self, first: Expr, pos: Pos) -> Result<Expr> {
        let mut items = vec![first];
        if self.at_clause() {
            let element = Box::new(items.remove(0));
            let clauses = self.clauses()?;
            self.expect(&TokenKind::RightBrace)?;
            let list = Expr { kind: ExprKind::Comprehension { element, value: None, clauses }, pos };
            return Ok(Expr { kind: ExprKind::SetOf(Box::new(list)), pos });
        }
        while self.eat(&TokenKind::Comma) && !self.at(&TokenKind::RightBrace) {
            items.push(self.starred(|p| p.named_expression())?);
        }
        self.expect(&TokenKind::RightBrace)?;
        Ok(Expr { kind: ExprKind::Set(items), pos })
    }

    /// Parses `{...}`.
    fn dict_display(&mut self) -> Result<Expr> {
        let pos = self.pos();
        self.advance();
        let mut items = Vec::new();
        let mut first = None;
        while !self.at(&TokenKind::RightBrace) {
            let start = self.pos();
            if self.eat(&TokenKind::DoubleStar) {
                let dict = Box::new(self.nested(|p| p.operators(0))?);
                items.push((Expr { kind: ExprKind::Starred(dict), pos: start }, Expr { kind: ExprKind::None, pos: start }));
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                continue;
            }
            if items.is_empty() {
                let key = self.starred(|p| p.named_expression())?;
                if !self.at(&TokenKind::Colon) || matches!(key.kind, ExprKind::Named { .. }) {
                    return self.set_display(key, pos);
                }
                first = Some(key);
            }
            let key = first.take().map_or_else(|| self.expression(), Ok)?;
            self.expect(&TokenKind::Colon)?;
            let value = self.expression()?;
            if self.at_clause() && items.is_empty() {
                let clauses = self.clauses()?;
                no_yield(&key, &clauses)?;
                no_yield(&value, &clauses)?;
                self.expect(&TokenKind::RightBrace)?;
                let (element, value) = (Box::new(key), Some(Box::new(value)));
                return Ok(Expr { kind: ExprKind::Comprehension { element, value, clauses }, pos });
            }
            items.push((key, value));
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RightBrace)?;
        Ok(Expr { kind: ExprKind::Dict(items), pos })
    }

    fn atom(&mut self) -> Result<Expr> {
        let pos = self.pos();
        let kind = match self.kind().clone() {
            TokenKind::Integer(n) => ExprKind::Integer(n),
            TokenKind::BigInteger(digits) => ExprKind::BigInteger(digits),
            TokenKind::Float(n) => ExprKind::Float(n),
            TokenKind::Imaginary(n) => ExprKind::Imaginary(n),
            TokenKind::True => ExprKind::Bool(true),
            TokenKind::False => ExprKind::Bool(false),
            TokenKind::None => ExprKind::None,
            TokenKind::Identifier(name) => ExprKind::Name(self.mangled(&name)),
            TokenKind::Str(_) | TokenKind::Bytes(_) | TokenKind::FStringStart => return self.string(),
            TokenKind::LeftParen => {
                self.advance();
                if self.eat(&TokenKind::RightParen) {
                    return Ok(Expr { kind: ExprKind::Tuple(Vec::new()), pos });
                }
                let mut inner = if self.at(&TokenKind::Yield) {
                    self.yield_expression()?
                } else {
                    self.items(|p| p.named_expression())?
                };
                if self.at_clause() {
                    if matches!(inner.kind, ExprKind::Tuple(_)) && self.tokens[self.index - 1].kind != TokenKind::RightParen {
                        return err(inner.pos, "put parentheses around the tuple");
                    }
                    let clauses = self.clauses()?;
                    inner = self.generator(inner, clauses, pos, false)?;
                }
                self.expect(&TokenKind::RightParen)?;
                return Ok(inner);
            }
            // `...`, which `typing` removes.
            TokenKind::Dot if self.tokens[self.index..].iter().take(3).all(|token| token.kind == TokenKind::Dot) => {
                self.advance();
                self.advance();
                ExprKind::Name("...".into())
            }
            TokenKind::LeftBracket => return self.list_display(),
            TokenKind::LeftBrace => return self.dict_display(),
            TokenKind::Unsupported(word) => {
                return err(pos, format!("'{word}' is not supported yet"));
            }
            other => return err(pos, format!("expected an expression, found {}", other.describe())),
        };
        self.advance();
        Ok(Expr { kind, pos })
    }
}

/// Comprehensions are not part of the function around them in this respect.
fn no_yield(element: &Expr, clauses: &[Clause]) -> Result<()> {
    let inner = clauses.iter().skip(1).map(|clause| &clause.iterable);
    let conditions = clauses.iter().flat_map(|clause| &clause.conditions);
    match inner.chain(conditions).chain([element]).find(|expr| expr.has(ExprKind::is_yield)) {
        Some(expr) => err(expr.pos, "'yield' cannot be used in a comprehension"),
        None => Ok(()),
    }
}

/// Adds text to the parts of a string, joining it with text before it.
fn push_text(parts: &mut Vec<FStringPart>, text: &str) {
    if let Some(FStringPart::Text(last)) = parts.last_mut() {
        last.push_str(text);
    } else if !text.is_empty() {
        parts.push(FStringPart::Text(text.to_string()));
    }
}

/// Collects the targets of `del`, which can be in parentheses.
fn deleted(target: Expr, out: &mut Vec<Expr>) -> Result<()> {
    match target.kind {
        ExprKind::Name(_) | ExprKind::Index { .. } | ExprKind::Attribute { .. } => out.push(target),
        ExprKind::Slice { .. } => out.push(sliced_item(target)),
        ExprKind::Tuple(targets) => return targets.into_iter().try_for_each(|target| deleted(target, out)),
        _ => return err(target.pos, "'del' only supports names, items and attributes, as in 'del x' and 'del d[key]'"),
    }
    Ok(())
}

/// Makes `base[slice(lower, upper, step)]` of `base[lower:upper:step]`.
fn sliced_item(target: Expr) -> Expr {
    let all = |targets: Vec<Expr>| targets.into_iter().map(sliced_item).collect();
    let kind = match target.kind {
        ExprKind::Tuple(targets) => ExprKind::Tuple(all(targets)),
        ExprKind::Starred(target) => ExprKind::Starred(Box::new(sliced_item(*target))),
        kind => kind,
    };
    let target = Expr { kind, pos: target.pos };
    let ExprKind::Slice { base, lower, upper, step } = target.kind else { return target };
    let pos = target.pos;
    let bound = |bound: Option<Box<Expr>>| bound.map_or(Expr { kind: ExprKind::None, pos }, |bound| *bound);
    let args = [lower, upper, step].map(bound).into();
    let index = Expr { kind: ExprKind::Call { function: SLICE.into(), args, keywords: Vec::new() }, pos };
    Expr { kind: ExprKind::Index { base, index: Box::new(index) }, pos }
}

/// Checks the target of a comprehension, whose variables are its own.
fn only_names(target: &Expr) -> Result<()> {
    match &target.kind {
        ExprKind::Name(_) => Ok(()),
        ExprKind::Tuple(targets) => targets.iter().try_for_each(only_names),
        ExprKind::Starred(target) => only_names(target),
        _ => err(target.pos, "a comprehension can only assign to names"),
    }
}

/// Checks that an expression can be the target of an assignment.
fn assignable(target: &Expr) -> Result<()> {
    match &target.kind {
        ExprKind::Name(_) | ExprKind::Index { .. } | ExprKind::Attribute { .. } => Ok(()),
        ExprKind::Tuple(targets) if !targets.is_empty() => {
            let mut starred = false;
            targets.iter().try_for_each(|target| {
                let ExprKind::Starred(inner) = &target.kind else { return assignable(target) };
                if std::mem::replace(&mut starred, true) {
                    return err(target.pos, "only one target can have a star");
                }
                assignable(inner)
            })
        }
        ExprKind::Starred(_) => err(target.pos, "a target with a star must be one of several, as in 'a, *b = x'"),
        _ => err(target.pos, "can only assign to a name, an item or an attribute"),
    }
}

fn binary(left: Expr, op: BinaryOp, right: Expr, pos: Pos) -> Expr {
    Expr { kind: ExprKind::Binary { left: Box::new(left), op, right: Box::new(right) }, pos }
}

fn logical(left: Expr, op: LogicalOp, right: Expr) -> Expr {
    Expr { pos: left.pos, kind: ExprKind::Logical { left: Box::new(left), op, right: Box::new(right) } }
}
