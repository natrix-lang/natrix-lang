//! Generators, iterators, views of dicts, and `async` functions.
//!
//! The type of a call of a generator function is an iterator, see [`Steps`].
//! `enumerate(x)` and the like are compiled as part of a loop where that is
//! possible. As values, they become generators: `enumerate(x)` is then
//! `(pair for pair in enumerate(x))`.

use super::*;
use crate::parser::generators::{call_generator, outside, ADAPTERS};

/// Whether the program may create generators. Can be true for others.
pub(super) fn may_suspend(module: &ast::Module) -> bool {
    /// Whether something creates a generator as a value.
    fn value(e: &ast::Expr) -> bool {
        match &e.kind {
            ast::ExprKind::Lambda(def) if def.yields() => true,
            ast::ExprKind::Name(name) => name == "next" || name == "iter",
            ast::ExprKind::Call { function, .. }
                if matches!(function.as_str(), "next" | "iter") || ADAPTERS.contains(&function.as_str()) =>
            {
                function != "range"
            }
            ast::ExprKind::Call { function, args, .. } if SEQUENCE_BUILTINS.contains(&function.as_str()) => {
                args.iter().any(iterated)
            }
            ast::ExprKind::Comprehension { clauses, .. } | ast::ExprKind::Generator { clauses, .. } => {
                let iterables = || clauses.iter().map(|clause| &clause.iterable);
                iterables().any(iterated)
                    || e.children().into_iter().filter(|e| !iterables().any(|i| std::ptr::eq(i, *e))).any(value)
            }
            _ => e.children().into_iter().any(value),
        }
    }
    /// The same for something that is only iterated over.
    fn iterated(e: &ast::Expr) -> bool {
        match &e.kind {
            ast::ExprKind::Call { function, args, keywords } if ADAPTERS.contains(&function.as_str()) => {
                args.iter().chain(keywords.iter().map(|(_, e)| e)).any(iterated)
            }
            _ => value(e),
        }
    }
    exceptions::any_statement(&module.body, &|stmt| match &stmt.kind {
        ast::StmtKind::FunctionDef(def) => {
            def.is_async || def.yields() || def.params.iter().filter_map(|p| p.default.as_ref()).any(value)
        }
        ast::StmtKind::For { iterable, .. } => iterated(iterable),
        _ => stmt.parts().0.into_iter().any(value),
    })
}

/// The dict of a view.
pub(super) fn viewed(view: Expr) -> Expr {
    Expr { ty: view.ty.viewed(), pos: view.pos, kind: ExprKind::Same(Box::new(view)) }
}

fn unknown(pos: Pos) -> Expr {
    Expr { kind: ExprKind::None, ty: Type::Unknown, pos }
}

impl<'a> Analyzer<'a> {
    // ---- Generator functions ----

    pub(super) fn function_kind(&self, instance: usize) -> FunctionKind {
        if instance == 0 { FunctionKind::Plain } else { self.functions[&self.instances[instance].name].kind }
    }

    /// The kind of a function, and how its generators are printed.
    pub(super) fn about(&self, key: &str) -> (FunctionKind, String) {
        let kind = self.functions.get(key).map_or(FunctionKind::Plain, |source| source.kind);
        let description = match kind {
            FunctionKind::Plain => String::new(),
            FunctionKind::Async => format!("coroutine object {}", self.qualified(key)),
            FunctionKind::AsyncGenerator => format!("async_generator object {}", self.qualified(key)),
            FunctionKind::Generator if self.functions[key].pos.in_library() && self.is_itertools(key) => {
                // `_product_2` is a part of `product`.
                let name = label(key);
                let whole = name.trim_start_matches('_').trim_end_matches(|c: char| c == '_' || c.is_ascii_digit());
                format!("itertools.{} object", if self.functions[key].parent.is_empty() { whole } else { name })
            }
            FunctionKind::Generator if ADAPTERS.contains(&label(key)) => format!("{} object", label(key)),
            FunctionKind::Generator if self.functions[key].pos.in_library() && key.ends_with("_builtins") => match label(key) {
                "_zip_columns" | "_zip_iterators" => "zip object".into(),
                "_map_rows" => "map object".into(),
                "_call_until" => "callable_iterator object".into(),
                _ => format!("generator object {}", self.qualified(key)),
            },
            FunctionKind::Generator => format!("generator object {}", self.qualified(key)),
        };
        (kind, description)
    }

    fn is_itertools(&self, key: &str) -> bool {
        let source = &self.functions[key];
        let outer = if source.parent.is_empty() { key } else { &source.parent };
        outer.split_once(MODULE_MARK).is_some_and(|(_, module)| module == "itertools")
    }

    /// The type of what `return` returns in an instance.
    pub(super) fn result_type(&self, instance: usize) -> Type {
        match (self.function_kind(instance), self.instances[instance].ret) {
            (FunctionKind::Generator | FunctionKind::AsyncGenerator, Type::Iterator(steps)) => steps.result,
            (FunctionKind::Async, Type::Coroutine(result)) => *result,
            (_, ret) => ret,
        }
    }

    /// The type of a call, if `return` returns something of the type `result`.
    pub(super) fn whole_type(&self, instance: usize, result: Type) -> Type {
        match self.function_kind(instance) {
            FunctionKind::Plain => result,
            FunctionKind::Generator => Type::iterator(Type::Unknown, Type::Unknown, result),
            FunctionKind::Async => Type::coroutine(result),
            FunctionKind::AsyncGenerator => Type::async_iterator(Type::Unknown, Type::Unknown),
        }
    }

    pub(super) fn learn_result(&mut self, instance: usize, ty: Type) -> bool {
        let known = self.instances[instance].ret;
        let Some(merged) = known.mix(ty) else { return false };
        self.changed |= merged != known;
        self.instances[instance].ret = merged;
        true
    }

    /// Calls of these functions return at once, whatever the body does.
    pub(super) fn start_generator(&mut self, instance: usize) {
        if self.function_kind(instance) != FunctionKind::Plain {
            let ty = self.whole_type(instance, Type::Unknown);
            self.learn_result(instance, ty);
            self.instances[instance].returned = true;
        }
    }

    /// Once all code is known, what never happens is None.
    pub(super) fn finish_generator(&mut self, instance: usize) {
        if !self.settled || self.function_kind(instance) == FunctionKind::Plain {
            return;
        }
        if self.result_type(instance) == Type::Unknown {
            let ty = self.whole_type(instance, Type::None);
            self.learn_result(instance, ty);
        }
        if matches!(self.instances[instance].ret, Type::Iterator(steps) if steps.sent == Type::Unknown) {
            self.learn_result(instance, Type::iterator(Type::Unknown, Type::None, Type::Unknown));
        }
    }

    fn steps(&self, cx: &Context, pos: Pos) -> Result<Steps> {
        match self.instances[cx.instance].ret {
            Type::Iterator(steps) if self.function_kind(cx.instance) != FunctionKind::Plain => Ok(*steps),
            _ => err(pos, "'yield' is not supported here"),
        }
    }

    pub(super) fn yield_value(&mut self, cx: &mut Context, value: Option<&ast::Expr>, pos: Pos) -> Result<Expr> {
        let mut value = match value {
            Some(value) => self.expr(cx, value)?,
            None => Expr { kind: ExprKind::None, ty: Type::None, pos },
        };
        let known = self.steps(cx, pos)?.item;
        if !self.learn_result(cx.instance, Type::yields(value.ty)) {
            return err(pos, format!("this generator yields {} here but {known} elsewhere", value.ty));
        }
        let steps = self.steps(cx, pos)?;
        self.refine(cx, &mut value, steps.item);
        Ok(Expr { kind: ExprKind::Yield { value: Box::new(value), used: true }, ty: steps.sent, pos })
    }

    pub(super) fn yield_from(&mut self, cx: &mut Context, value: &ast::Expr, pos: Pos) -> Result<Expr> {
        let (iterable, ty) = self.iterable(cx, value)?;
        let known = self.steps(cx, pos)?.item;
        if !self.learn_result(cx.instance, Type::yields(ty)) {
            return err(pos, format!("this generator yields {ty} here but {known} elsewhere"));
        }
        let steps = self.steps(cx, pos)?;
        if let Iterable::Iterator(mut iterator) = iterable {
            // What is sent goes to the inner one.
            let inner = iterator.ty;
            if let Type::Iterator(inner) = inner {
                if !self.learn_result(cx.instance, Type::iterator(Type::Unknown, inner.sent, Type::Unknown)) {
                    return err(pos, format!("{} is sent to this generator, but {} is sent on", steps.sent, inner.sent));
                }
            }
            let steps = self.steps(cx, pos)?;
            self.refine(cx, &mut iterator, Type::iterator(steps.item, steps.sent, Type::Unknown));
            let Type::Iterator(inner) = iterator.ty else { unreachable!("refining keeps the form") };
            let ty = self.known_result(inner.result);
            return Ok(Expr { kind: ExprKind::Delegate(Box::new(iterator)), ty, pos });
        }
        let (clause, item) = self.each(cx, iterable, steps.item, pos)?;
        Ok(Expr { kind: ExprKind::YieldEach { clause: Box::new(clause), item: Box::new(item) }, ty: Type::None, pos })
    }

    /// In the last round, the result of something that never returns.
    fn known_result(&self, ty: Type) -> Type {
        if self.strict && ty == Type::Unknown { Type::None } else { ty }
    }

    pub(super) fn await_value(&mut self, cx: &mut Context, value: &ast::Expr, pos: Pos) -> Result<Expr> {
        let value = self.expr(cx, value)?;
        self.wait_for(cx, value, pos)
    }

    /// `await` for a value that has a type already.
    pub(super) fn wait_for(&mut self, cx: &mut Context, mut value: Expr, pos: Pos) -> Result<Expr> {
        self.soften(&mut value);
        if let Type::Optional(inner @ (Type::Coroutine(_) | Type::Task(_))) = value.ty {
            let message = "TypeError: object NoneType can't be used in 'await' expression".to_string();
            value = Expr { kind: ExprKind::Unwrap { value: Box::new(value), message }, ty: *inner, pos };
        }
        if let Type::Class(class) = value.ty {
            if self.has_method(class, "__await__") {
                value = self.invoke(cx, value, "__await__", Given::plain(Vec::new()), 0, pos)?;
            }
        }
        let ty = match value.ty {
            Type::Coroutine(result) | Type::Task(result) => self.known_result(*result),
            Type::Unknown => Type::Unknown,
            ty => return err(pos, format!("cannot await {ty}")),
        };
        Ok(Expr { kind: ExprKind::Delegate(Box::new(value)), ty, pos })
    }

    /// Continues [`Self::refine`] for expressions that belong to iterators.
    pub(super) fn refine_step(&mut self, cx: &Context, expr: &mut Expr, ty: Type) {
        match &mut expr.kind {
            ExprKind::Next { iterator, default } => {
                let optional = matches!(iterator.ty, Type::Iterator(steps) if matches!(steps.item, Type::Optional(_)));
                self.refine(cx, iterator, Type::yields(if optional || default.is_none() { ty } else { ty.some() }));
                if let Some(default) = default {
                    self.refine(cx, default, ty);
                }
            }
            ExprKind::Send { iterator, .. } | ExprKind::Throw { iterator, .. } => self.refine(cx, iterator, Type::yields(ty)),
            ExprKind::Yield { .. } => {
                self.learn_result(cx.instance, Type::iterator(Type::Unknown, ty, Type::Unknown));
            }
            ExprKind::Delegate(value) => {
                let whole = match value.ty {
                    Type::Iterator(_) => Type::iterator(Type::Unknown, Type::Unknown, ty),
                    Type::Coroutine(_) => Type::coroutine(ty),
                    _ => Type::task(ty),
                };
                self.refine(cx, value, whole);
            }
            ExprKind::Same(value) => {
                let whole = match (value.ty, ty) {
                    (Type::View(view, ..), _) => Type::view(view, ty),
                    _ => ty.viewed(),
                };
                self.refine(cx, value, whole);
            }
            ExprKind::Async { operation, arg, .. } => {
                let whole = match (operation, ty) {
                    (AsyncOp::Run, _) => Type::coroutine(ty),
                    (AsyncOp::Start, Type::Task(result)) => Type::coroutine(*result),
                    // Nothing else gives it a type.
                    (AsyncOp::Future, _) => return,
                    // The items have been refined to what the list holds.
                    (AsyncOp::Gather, Type::Task(Type::List(item))) => match arg.ty {
                        Type::List(Type::Task(Type::None)) => return,
                        _ => Type::task(**item).list(),
                    },
                    (AsyncOp::Result, _) => Type::task(ty),
                    (AsyncOp::Next | AsyncOp::Send | AsyncOp::Throw, _) => Type::yields(ty),
                    _ => return,
                };
                self.refine(cx, arg, whole);
            }
            _ => {}
        }
    }

    // ---- Using iterators ----

    /// A loop over something, and the item in it.
    fn each(&mut self, cx: &mut Context, mut iterable: Iterable, ty: Type, pos: Pos) -> Result<(Clause, Expr)> {
        let flow = cx.flow.clone();
        let name = format!("each@{}:{}", pos.line, pos.col);
        let var = self.assign(cx, &name, ty, pos)?;
        let ty = self.variable(cx, var).ty;
        self.refine_iterable(cx, &mut iterable, ty)?;
        let item = self.load(cx, &name, pos)?;
        cx.flow = flow;
        Ok((Clause { pattern: Pattern::Var(var), iterable, conditions: Vec::new() }, item))
    }

    /// A new list of what an iterator or view yields.
    pub(super) fn collect(&mut self, cx: &mut Context, value: Expr) -> Result<Expr> {
        let pos = value.pos;
        let (iterable, ty) = match value.ty {
            Type::Iterator(steps) => (Iterable::Iterator(value), steps.item),
            Type::View(View::Keys, key, _) => {
                let kind = ExprKind::Method { method: Method::DictKeys, object: Box::new(viewed(value)), args: Vec::new() };
                return Ok(Expr { kind, ty: key.list(), pos });
            }
            Type::View(View::Values, _, item) => {
                let kind = ExprKind::Method { method: Method::DictValues, object: Box::new(viewed(value)), args: Vec::new() };
                return Ok(Expr { kind, ty: item.list(), pos });
            }
            Type::View(View::Items, key, item) => {
                (Iterable::Dict { dict: viewed(value), keys: true, values: true }, Type::tuple(vec![*key, *item]))
            }
            _ => return Ok(value),
        };
        let (clause, item) = self.each(cx, iterable, ty, pos)?;
        let ty = item.ty.list();
        Ok(Expr { kind: ExprKind::Comprehension { element: Box::new(item), value: None, clauses: vec![clause] }, ty, pos })
    }

    /// Types `sum`, `any` or `all` as a loop, or returns the list that it is of.
    pub(super) fn fold(
        &mut self,
        cx: &mut Context,
        name: &str,
        arg: &ast::Expr,
        pos: Pos,
    ) -> Result<std::result::Result<Expr, Expr>> {
        let is_lazy = ["range", "enumerate", "zip", "map", "filter"].iter().any(|name| self.is_builtin_call(arg, name));
        let list = match &arg.kind {
            // With a type for the items, unlike an iterator over nothing.
            ast::ExprKind::Generator { .. } => self.expr(cx, arg)?,
            _ if is_lazy => self.sequence(cx, arg)?,
            _ => {
                let typed = self.list_or(cx, arg)?;
                match typed.ty {
                    Type::Iterator(_) => self.collect(cx, typed)?,
                    _ => return Ok(Err(self.sequence(cx, arg)?)),
                }
            }
        };
        let item = list.ty.item();
        let (fold, ty) = match name {
            "any" => (Fold::Any, Type::Bool),
            "all" => (Fold::All, Type::Bool),
            // The sum of floats is more exact than one addition after the other.
            _ if !matches!(item, Type::Int | Type::Big | Type::Bool) => return Ok(Err(list)),
            _ => (Fold::Sum, Type::Big),
        };
        match list.kind {
            ExprKind::Comprehension { mut element, value: None, clauses } => {
                if fold != Fold::Sum && item != Type::Bool {
                    let pos = element.pos;
                    *element = Expr { kind: ExprKind::Truthy(Box::new(*element)), ty: Type::Bool, pos };
                }
                Ok(Ok(Expr { kind: ExprKind::Fold { fold, element, clauses }, ty, pos }))
            }
            kind => Ok(Err(Expr { kind, ..list })),
        }
    }

    /// Types `item in iterator` as a loop that takes values until one is equal,
    /// as `any(value == item for value in iterator)`, with no call. As in
    /// CPython, the item is evaluated once, before the iterator, and is on the
    /// right of `==`; what follows the equal value stays in the iterator.
    pub(super) fn in_iterator(&mut self, cx: &mut Context, mut item: Expr, iterator: Expr, negated: bool, pos: Pos) -> Result<Expr> {
        let Type::Iterator(steps) = iterator.ty else { unreachable!("called for iterators") };
        let at = format!("@in{}:{}", pos.line, pos.col);
        let (item_name, value_name) = (format!("item{at}"), format!("value{at}"));
        let item_var = self.assign_value(cx, &item_name, &mut item, pos)?;
        let value_var = self.assign(cx, &value_name, steps.item, pos)?;
        let name = |name: &str| ast::Expr { kind: ast::ExprKind::Name(name.into()), pos };
        let rest = vec![(ast::CompareOp::Eq, name(&item_name))];
        let equal = ast::Expr { kind: ast::ExprKind::Compare { first: Box::new(name(&value_name)), rest }, pos };
        let mut element = self.expr(cx, &equal)?;
        if element.ty != Type::Bool {
            element = Expr { kind: ExprKind::Truthy(Box::new(element)), ty: Type::Bool, pos };
        }
        let clause = Clause { pattern: Pattern::Var(value_var), iterable: Iterable::Iterator(iterator), conditions: Vec::new() };
        let found = ExprKind::Fold { fold: Fold::Any, element: Box::new(element), clauses: vec![clause] };
        let found = Expr { kind: found, ty: Type::Bool, pos };
        let found = Expr { kind: ExprKind::Let { var: item_var, value: Box::new(item), body: Box::new(found) }, ty: Type::Bool, pos };
        Ok(if negated { Expr { kind: ExprKind::Not(Box::new(found)), ty: Type::Bool, pos } } else { found })
    }

    /// Types something iterable as a generator that is called `name`.
    fn lazily(&mut self, cx: &mut Context, name: &str, iterable: &ast::Expr, pos: Pos) -> Result<Expr> {
        let mut iterable = iterable.clone();
        let args = {
            let probe = |name: &str| {
                let kind = ast::ExprKind::Call { function: name.into(), args: Vec::new(), keywords: Vec::new() };
                self.is_builtin_call(&ast::Expr { kind, pos }, name)
            };
            outside(&mut iterable, &probe)
        };
        let item = || ast::Expr { kind: ast::ExprKind::Name(".item".into()), pos };
        let clause = ast::Clause { target: item(), iterable, conditions: Vec::new() };
        let call = call_generator(name, item(), vec![clause], args, false, pos);
        let ast::ExprKind::CallValue { callee, args, keywords } = call.kind else { unreachable!("made above") };
        let ast::ExprKind::Lambda(def) = callee.kind else { unreachable!("made above") };
        let key = scopes::nested_key(name, pos);
        if !self.functions.contains_key(&key) {
            self.functions.insert(key.clone(), Source::new(Box::leak(def), pos)?);
        }
        let callee = self.function_value(cx, &key, pos)?;
        self.call_with(cx, callee, &args, &keywords, pos)
    }

    /// Types `iter`, `next`, and those builtins that return iterators.
    pub(super) fn iterator_builtin(
        &mut self,
        cx: &mut Context,
        name: &str,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Option<Expr>> {
        if self.functions.contains_key(name) || name == "range" {
            return Ok(None);
        }
        if ADAPTERS.contains(&name) {
            let kind = ast::ExprKind::Call { function: name.into(), args: args.to_vec(), keywords: keywords.to_vec() };
            return self.lazily(cx, name, &ast::Expr { kind, pos }, pos).map(Some);
        }
        match (name, args) {
            ("iter", [arg]) if keywords.is_empty() => {
                if self.is_builtin_call(arg, "range") {
                    return self.lazily(cx, "iterator", arg, pos).map(Some);
                }
                let mut typed = self.expr(cx, arg)?;
                self.soften(&mut typed);
                match typed.ty {
                    Type::Iterator(_) | Type::Unknown => Ok(Some(typed)),
                    Type::Class(_) => Ok(self.object_builtin(cx, name, vec![typed], pos)?.ok()),
                    _ => self.lazily(cx, "iterator", arg, pos).map(Some),
                }
            }
            ("next", [iterator] | [iterator, _]) if keywords.is_empty() => {
                let mut iterator = self.expr(cx, iterator)?;
                self.soften(&mut iterator);
                let default = args.get(1).map(|default| self.expr(cx, default)).transpose()?;
                if let Type::Class(_) = iterator.ty {
                    let given = [iterator].into_iter().chain(default).collect();
                    return Ok(self.object_builtin(cx, name, given, pos)?.ok());
                }
                self.next(cx, iterator, default, pos).map(Some)
            }
            ("aiter", [arg]) if keywords.is_empty() => {
                let object = Box::new(self.expr(cx, arg)?);
                self.method_on(cx, object, "__aiter__", &[], &[], pos).map(Some)
            }
            ("anext", [arg]) if keywords.is_empty() => {
                let object = Box::new(self.expr(cx, arg)?);
                self.method_on(cx, object, "__anext__", &[], &[], pos).map(Some)
            }
            ("anext", [arg, _]) if keywords.is_empty() => {
                let object = self.expr(cx, arg)?;
                self.call_library(cx, &format!("_async_next_or{MODULE_MARK}_builtins"), vec![object], &args[1..], &[], pos).map(Some)
            }
            ("aiter" | "anext", _) => err(pos, format!("{name}() got the wrong number of arguments")),
            ("iter", _) => err(pos, "iter() takes exactly one argument here"),
            ("next", _) => err(pos, "next() takes an iterator and an optional default"),
            _ => Ok(None),
        }
    }

    fn next(&mut self, cx: &mut Context, mut iterator: Expr, default: Option<Expr>, pos: Pos) -> Result<Expr> {
        let mut ty = match iterator.ty {
            Type::Iterator(steps) if steps.waits => return err(iterator.pos, "next() needs an iterator, not an asynchronous generator; use 'await anext(...)'"),
            Type::Iterator(steps) => steps.item,
            Type::Unknown => return Ok(unknown(pos)),
            ty => return err(iterator.pos, format!("next() needs an iterator, not {ty}; use iter() to get one")),
        };
        if let Some(default) = &default {
            ty = match ty.mix(default.ty) {
                Some(ty) => ty,
                None => {
                    let found = default.ty;
                    return err(default.pos, format!("the default must have the type of the items, which is {ty}, not {found}"));
                }
            };
        }
        // The items can only be None if the generator yields None.
        let Type::Iterator(steps) = iterator.ty else { unreachable!("checked above") };
        let optional = matches!(steps.item, Type::Optional(_));
        self.refine(cx, &mut iterator, Type::yields(steps.item.shaped(if optional { ty } else { ty.some() })));
        if self.strict && ty.has_unknown() {
            return err(pos, "cannot infer the type of the items of this iterator");
        }
        let mut default = default.map(Box::new);
        if let Some(default) = &mut default {
            self.refine(cx, default, ty);
        }
        Ok(Expr { kind: ExprKind::Next { iterator: Box::new(iterator), default }, ty, pos })
    }

    /// Types a method of an iterator, a coroutine or a task.
    pub(super) fn iterator_method(
        &mut self,
        cx: &mut Context,
        mut object: Box<Expr>,
        name: &str,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        let ty = object.ty;
        if let Type::Task(_) = ty {
            let function = format!("_task_{name}{MODULE_MARK}asyncio");
            if name == "__await__" && args.is_empty() {
                return Ok(*object);
            }
            if !self.functions.contains_key(&function) {
                return err(pos, format!("a task has no method '{name}' here"));
            }
            return self.call_library(cx, &function, vec![*object], args, keywords, pos);
        }
        if ty.is_async_iterator() && name != "__aiter__" {
            let function = match name {
                "__anext__" => "_async_next",
                "asend" => "_async_send",
                "athrow" => "_async_throw",
                "aclose" => "_async_close",
                _ => return err(pos, format!("an asynchronous generator has no method '{name}'")),
            };
            return self.call_library(cx, &format!("{function}{MODULE_MARK}_builtins"), vec![*object], args, keywords, pos);
        }
        if !keywords.is_empty() {
            return err(pos, format!("'{name}' takes no keyword arguments here"));
        }
        Ok(match (ty, name, args) {
            (Type::Iterator(_), "__next__", []) => self.next(cx, *object, None, pos)?,
            (Type::Iterator(_), "__iter__", []) => *object,
            (Type::Iterator(_) | Type::Coroutine(_), "close", []) => {
                Expr { kind: ExprKind::Close(object), ty: Type::None, pos }
            }
            (Type::Iterator(steps), "send", [value]) => {
                let mut value = self.expr(cx, value)?;
                if value.ty == Type::None {
                    return self.next(cx, *object, None, pos);
                }
                let Some(sent) = steps.sent.mix(value.ty) else {
                    return err(pos, format!("{} is sent here, but {} elsewhere; or it is no generator", value.ty, steps.sent));
                };
                self.refine(cx, &mut object, Type::iterator(Type::Unknown, sent.or_none(), Type::Unknown));
                let Type::Iterator(steps) = object.ty else { unreachable!("refining keeps the form") };
                self.refine(cx, &mut value, steps.sent);
                Expr { kind: ExprKind::Send { iterator: object, value: Box::new(value) }, ty: steps.item, pos }
            }
            (Type::Iterator(steps), "throw", [exception]) => {
                let Stmt::Raise { value: Some(exception), .. } = ({
                    let flow = cx.flow.clone();
                    let raise = self.raise(cx, Some(exception), None, pos)?;
                    cx.flow = flow;
                    raise
                }) else {
                    unreachable!("there is a value")
                };
                Expr { kind: ExprKind::Throw { iterator: object, exception: Box::new(exception) }, ty: steps.item, pos }
            }
            (Type::Iterator(_), "__aiter__", []) | (Type::Coroutine(_), "__await__", []) => *object,
            _ => return err(pos, format!("method '{name}' of {ty} with {} argument(s) is not supported yet", args.len())),
        })
    }

    // ---- asyncio ----

    /// Types something that the library calls as `__async_...`, if the type of the result
    /// depends on the arguments.
    pub(super) fn async_operation(&mut self, cx: &mut Context, name: &str, args: &mut Vec<Expr>, pos: Pos) -> Result<Option<Expr>> {
        let operation = match name {
            "async_run" => AsyncOp::Run,
            "async_start" => AsyncOp::Start,
            "async_hidden" => AsyncOp::Hidden,
            "async_future" => AsyncOp::Future,
            "async_gather" | "async_gather_tuple" | "async_gather_all" | "async_gather_all_tuple" => AsyncOp::Gather,
            "async_finish" => AsyncOp::Finish,
            "async_result" => AsyncOp::Result,
            "async_next" => AsyncOp::Next,
            "async_send" => AsyncOp::Send,
            "async_throw" => AsyncOp::Throw,
            "async_close" => AsyncOp::Close,
            // Makes a task of a coroutine, and leaves others as they are.
            "async_ensure" => {
                let value = args.remove(0);
                return self.ensure_task(value).map(Some);
            }
            _ => return Ok(None),
        };
        let mut args = std::mem::take(args).into_iter();
        let mut arg = args.next().unwrap_or(Expr { kind: ExprKind::Int(0), ty: Type::Int, pos });
        let mut other = args.next();
        self.soften(&mut arg);
        if arg.ty == Type::Unknown {
            return Ok(Some(unknown(pos)));
        }
        let ty = match (operation, arg.ty) {
            (AsyncOp::Run, Type::Coroutine(result)) | (AsyncOp::Result, Type::Task(result)) => self.known_result(*result),
            (AsyncOp::Start, Type::Coroutine(result)) => Type::Task(result),
            (AsyncOp::Hidden, Type::Coroutine(_)) => Type::task(Type::None),
            (AsyncOp::Future, _) => Type::task(Type::Unknown),
            (AsyncOp::Gather, _) => {
                let gathered = self.gathered(cx, arg, name.ends_with("_tuple"), name.contains("_all"), pos)?;
                let Some((tasks, ty)) = gathered else { return Ok(Some(unknown(pos))) };
                arg = tasks;
                ty
            }
            (AsyncOp::Finish, Type::Task(result)) => {
                let value = other.as_mut().expect("the library gives it");
                let Some(merged) = result.mix(value.ty) else {
                    return err(pos, format!("the result of this future is {} here, but {result} elsewhere", value.ty));
                };
                self.refine(cx, &mut arg, Type::task(merged));
                let Type::Task(result) = arg.ty else { unreachable!("refining keeps the form") };
                self.refine(cx, value, *result);
                Type::None
            }
            (AsyncOp::Next | AsyncOp::Throw, Type::Iterator(steps)) if steps.waits => steps.item,
            (AsyncOp::Send, Type::Iterator(steps)) if steps.waits => {
                let value = other.as_mut().expect("the library gives it");
                let Some(sent) = steps.sent.mix(value.ty) else {
                    return err(pos, format!("{} is sent here, but {} elsewhere", value.ty, steps.sent));
                };
                self.refine(cx, &mut arg, Type::async_iterator(Type::Unknown, sent.or_none()));
                let Type::Iterator(steps) = arg.ty else { unreachable!("refining keeps the form") };
                self.refine(cx, value, steps.sent);
                steps.item
            }
            (AsyncOp::Close, Type::Iterator(steps)) if steps.waits => Type::None,
            (AsyncOp::Result | AsyncOp::Finish, ty) => return err(pos, format!("this needs a task or future, not {ty}")),
            (_, ty) => return err(pos, format!("a coroutine was expected, not {ty}")),
        };
        Ok(Some(Expr { kind: ExprKind::Async { operation, arg: Box::new(arg), other: other.map(Box::new) }, ty, pos }))
    }

    /// The task for something that one can wait for.
    fn ensure_task(&self, value: Expr) -> Result<Expr> {
        let (pos, ty) = (value.pos, value.ty);
        Ok(match ty {
            Type::Coroutine(result) => {
                let kind = ExprKind::Async { operation: AsyncOp::Start, arg: Box::new(value), other: None };
                Expr { kind, ty: Type::Task(result), pos }
            }
            Type::Task(_) | Type::Unknown => value,
            ty => return err(pos, format!("a coroutine, task or future was expected, not {ty}")),
        })
    }

    /// The list of tasks for a tuple of what was given to `gather`, and the type of the
    /// task that waits for them.
    fn gathered(&mut self, cx: &mut Context, all: Expr, as_tuple: bool, with_errors: bool, pos: Pos) -> Result<Option<(Expr, Type)>> {
        let error = Type::Class(self.builtin_class("BaseException"));
        let whole = |ty: Type| if with_errors { ty.mix(error).unwrap_or(ty) } else { ty };
        let result = |ty: Type| match ty {
            Type::Coroutine(result) | Type::Task(result) => Ok(Some(*result)),
            Type::Unknown => Ok(None),
            ty => err(pos, format!("gather() needs coroutines, tasks and futures, not {ty}")),
        };
        let items = match all.ty {
            Type::Tuple(items) => items,
            Type::Row(item) => {
                if *item == Type::Unknown {
                    return Ok(None);
                }
                let list = self.tuple_to_list(cx, all)?;
                let (clause, item) = self.each(cx, Iterable::Sequence(list), *item, pos)?;
                let Some(ty) = result(item.ty)? else { return Ok(None) };
                let task = self.ensure_task(item)?;
                let list = Expr { ty: task.ty.list(), pos, kind: ExprKind::Comprehension { element: Box::new(task), value: None, clauses: vec![clause] } };
                return Ok(Some((list, Type::task(whole(ty).list()))));
            }
            ty => return err(pos, format!("gather() needs coroutines, tasks and futures, not {ty}")),
        };
        // It is the parameter of a function in the library.
        let ExprKind::Load { var, name, .. } = all.kind else { unreachable!("the library passes a variable") };
        let mut merged = Type::Unknown;
        let mut types = Vec::new();
        for item in items {
            let Some(ty) = result(*item)? else { return Ok(None) };
            merged = match merged.mix(ty) {
                Some(merged) => merged,
                None if as_tuple => merged,
                None => return err(pos, format!("the results of gather() are {merged} and {ty}, which one list cannot hold; unpack them at once instead")),
            };
            types.push(ty);
        }
        let mut tasks = Vec::new();
        for (index, ty) in types.iter_mut().enumerate() {
            let mut item = Expr { kind: ExprKind::TupleItem { base: Box::new(Expr { kind: ExprKind::Load { var, name: name.clone(), checked: false }, ty: all.ty, pos }), index }, ty: items[index], pos };
            if !as_tuple {
                // Lists in them have to hold what the lists of the others do.
                let wanted = merged.members().into_iter().find(|member| member.is_like(ty.some())).unwrap_or(merged);
                let whole = if let Type::Task(_) = item.ty { Type::task(wanted) } else { Type::coroutine(wanted) };
                self.refine(cx, &mut item, whole);
                *ty = result(item.ty)?.expect("it was known before");
                let fits = |a: Type, b: Type| a == b || a == Type::None || b.members().contains(&a.some());
                if self.strict && !fits(*ty, merged) {
                    return err(pos, format!("the results of gather() are {ty} and {merged}, which one list cannot hold; unpack them at once instead"));
                }
            }
            // The list does not need to know the results.
            let mut task = self.ensure_task(item)?;
            if let ExprKind::Async { .. } = task.kind {
                task.ty = Type::task(Type::None);
            } else {
                task = self.native(cx, "async_same", vec![task], pos)?;
            }
            tasks.push(task);
        }
        let ty = if as_tuple { Type::tuple(types.into_iter().map(whole).collect()) } else { whole(merged).list() };
        let list = Expr { kind: ExprKind::List(tasks), ty: Type::task(Type::None).list(), pos };
        Ok(Some((list, Type::task(ty))))
    }

    /// Calls a function of a library module that is always there, or is there if there are
    /// tasks.
    fn call_library(&mut self, cx: &mut Context, function: &str, mut values: Vec<Expr>, args: &[ast::Expr], keywords: &[(String, ast::Expr)], pos: Pos) -> Result<Expr> {
        let Some(mut given) = self.given(cx, args, keywords)? else { return Ok(unknown(pos)) };
        let count = values.len();
        values.append(&mut given.values);
        given.values = values;
        given.positional.iter_mut().for_each(|at| *at += count);
        given.named.iter_mut().for_each(|(_, at)| *at += count);
        given.positional.splice(0..0, 0..count);
        self.call_directly(cx, function, None, Some(given), pos)
    }
}
