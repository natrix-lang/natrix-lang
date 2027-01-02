//! What happens when control leaves a block early: errors, `return`, `break`
//! and `continue`.
//!
//! After everything that can fail, compiled code looks for a pending exception
//! and goes to the innermost [`Frame`] if there is one. On the way it releases
//! what was in use: the values that are [held](Lowering::hold) by half-evaluated
//! expressions, and the objects that loops and handlers own. All of this only
//! exists in programs that can catch errors; in others, an error ends the
//! program at once.
//!
//! `return`, `break` and `continue` walk through the same [`Scope`]s, and also
//! run the `finally` blocks in them. Such a block is compiled once for every way
//! that leads through it.

use super::*;
use std::collections::HashSet;

/// Where errors go.
#[derive(Clone, Copy)]
pub(super) struct Frame {
    block: BlockId,
    /// The numbers of scopes and held values that stay valid there.
    scopes: usize,
    held: usize,
}

/// Something to do when control leaves a part of the program.
#[derive(Clone, Copy)]
pub(super) enum Scope<'a> {
    /// Release an object.
    Owned(LocalId, Type),
    /// Run a `finally` block. Errors in it go to the frame that was in use at
    /// the `try`, and `raise` in it refers to the exception from there.
    Finally { body: &'a [Stmt], frames: usize, handling: usize },
    /// The same for a call of `__exit__`.
    Exit { call: &'a Expr, hidden: [VarRef; 3], frames: usize, handling: usize },
}

/// The targets of `continue` and `break`, and the state there.
#[derive(Clone, Copy)]
pub(super) struct Loop {
    pub next: BlockId,
    pub end: BlockId,
    pub scopes: usize,
    pub held: usize,
}

type Cleanup = (BlockId, Vec<Reg>, Vec<LocalId>);

/// The state that decides where errors go and what they release.
#[derive(Default)]
pub(super) struct Unwinding<'a> {
    pub scopes: Vec<Scope<'a>>,
    frames: Vec<Frame>,
    held: Vec<Value>,
    /// The exceptions that enclosing `except` blocks handle.
    handling: Vec<LocalId>,
    /// All variables with exceptions that the runtime knows to be handled.
    tracked: HashSet<LocalId>,
    /// The variable that the current handler gives to an exception.
    names: HashMap<LocalId, VarRef>,
    /// The blocks made so far, by what they release and where they go.
    cleanups: HashMap<Cleanup, BlockId>,
    /// Blocks that note the line for a traceback, by where they go and the line.
    notes: HashMap<(BlockId, u32), BlockId>,
}

impl Unwinding<'_> {
    /// The values that half-evaluated expressions own.
    pub fn held(&self) -> &[Value] {
        &self.held
    }
}

/// Whether the runtime can make a value of the type `from` look like one of the
/// type `to`. It can only convert the items of a tuple, not what is in them.
fn fits_argument(from: Type, to: Type) -> bool {
    let is_container = |ty: Type| ty.is_tuple() || matches!(ty, Type::List(_) | Type::Dict(..) | Type::Set(_) | Type::Frozen(_));
    let item = |from: Type, to: Type| {
        let all = to.members();
        from.members().into_iter().all(|ty| !is_container(ty) || all.contains(&ty))
    };
    match (from, to) {
        (Type::Tuple(from), Type::Tuple(to)) => from.iter().zip(to).all(|(from, to)| item(*from, *to)),
        (from, Type::Row(to)) if from.is_tuple() => from.tuple_types(1).into_iter().all(|from| item(from, *to)),
        _ => !is_container(from) || from == to,
    }
}

/// Like [`fits_argument`], if the runtime also converts what is inside of tuples
/// and frozensets, for which it needs the [`shape`] of the type.
fn converts(from: Type, to: Type) -> bool {
    if from.can_be_none() && !to.can_be_none() {
        return false;
    }
    let fits = |from: Type, to: Type| match (from, to) {
        (Type::Frozen(from), Type::Frozen(to)) => converts(*from, *to),
        (Type::Tuple(from), Type::Tuple(to)) => from.iter().zip(to).all(|(from, to)| converts(*from, *to)),
        (from, Type::Row(to)) if from.is_tuple() => from.tuple_types(1).into_iter().all(|from| converts(from, *to)),
        _ => fits_argument(from, to),
    };
    from.members().into_iter().all(|from| to.members().into_iter().any(|to| from.is_like(to) && fits(from, to)))
}

/// Describes a type to the runtime, which reads it in `Shape::read`: its kind, the
/// number of tuples and frozensets that it can be, and for each of these the
/// number of items plus 2, or 1 for a tuple of any length, or 0 for a frozenset,
/// and then the shapes of the items.
fn shape(ty: Type, out: &mut String) {
    let number = |n: usize| char::from_u32(n as u32).expect("tuples are not that long");
    let mut members = ty.members();
    members.retain(|ty| ty.is_tuple() || matches!(ty, Type::Frozen(_)));
    out.extend([number(kind(ty) as usize), number(members.len())]);
    for member in members {
        match member {
            Type::Tuple(items) => {
                out.push(number(items.len() + 2));
                items.iter().for_each(|ty| shape(*ty, out));
            }
            _ => {
                out.push(number(member.is_tuple() as usize));
                shape(member.item(), out);
            }
        }
    }
}

impl<'a> Lowering<'a> {
    // ---- Errors ----

    /// Makes errors release `value` until [`Self::unhold`]. Does nothing if they
    /// do so already, or if there is nothing to release.
    pub(super) fn hold(&mut self, value: Value) {
        let known = self.unwinding.held.iter().any(|(reg, _)| *reg == value.0);
        if self.program.catches && value.1.is_heap() && !known {
            self.unwinding.held.push(value);
        }
    }

    /// Must come before the value is released or gets another owner.
    pub(super) fn unhold(&mut self, reg: Reg) {
        self.unwinding.held.retain(|(held, _)| *held != reg);
    }

    /// Compiles one of several branches, which all start with the same values
    /// held.
    pub(super) fn branch_held<T>(&mut self, compile: impl FnOnce(&mut Self) -> T) -> T {
        let held = self.unwinding.held.clone();
        let result = compile(self);
        self.unwinding.held = held;
        result
    }

    /// The block for errors at this point.
    pub(super) fn error_target(&mut self) -> Option<BlockId> {
        let frame = *self.unwinding.frames.last()?;
        let held = self.unwinding.held[frame.held..].to_vec();
        let owned = self.unwinding.scopes[frame.scopes..].iter().map(|scope| match scope {
            Scope::Owned(local, ty) => (*local, *ty),
            // Each of these comes with a frame.
            Scope::Finally { .. } | Scope::Exit { .. } => unreachable!("handled by a frame"),
        });
        let owned = owned.collect();
        Some(self.cleanup(frame.block, held, owned))
    }

    /// A block that releases values and goes to `target`.
    fn cleanup(&mut self, target: BlockId, mut held: Vec<Value>, mut owned: Vec<(LocalId, Type)>) -> BlockId {
        let regs = held.iter().map(|(reg, _)| *reg).collect();
        let key = (target, regs, owned.iter().map(|(local, _)| *local).collect());
        if let Some(block) = self.unwinding.cleanups.get(&key) {
            return *block;
        }
        let (last_held, last_owned) = match held.pop() {
            None => match owned.pop() {
                None => return target,
                last => (None, last),
            },
            last => (last, None),
        };
        let next = self.cleanup(target, held, owned);
        let block = self.new_block();
        let current = std::mem::replace(&mut self.current, block);
        if let Some(value) = last_held {
            self.release(value);
        }
        if let Some((local, ty)) = last_owned {
            self.release_owned(local, ty);
        }
        self.terminate(Terminator::Jump(next));
        self.current = current;
        self.unwinding.cleanups.insert(key, block);
        block
    }

    fn release_owned(&mut self, local: LocalId, ty: Type) {
        if self.unwinding.tracked.contains(&local) {
            self.runtime_void(&rt::HANDLED, vec![]);
        }
        let value = self.load(local);
        self.release((value, ty));
    }

    /// The block for errors that come from the current line. It notes that for the
    /// traceback, so that only errors take time for it. Tracebacks do not show the
    /// functions of the library, and not the one that [`crate::testcases`] writes.
    fn noting_target(&mut self) -> Option<BlockId> {
        let target = self.error_target()?;
        let is_written = !self.source.name.contains("._call_test");
        if self.source.library || self.spot == 0 || !is_written {
            return Some(target);
        }
        let key = (target, self.spot);
        if let Some(block) = self.unwinding.notes.get(&key) {
            return Some(*block);
        }
        let block = self.new_block();
        let current = std::mem::replace(&mut self.current, block);
        let name = plain(&self.source.name);
        let (name, line) = (self.string(name.rsplit('.').next().unwrap_or(&name)), self.int(self.spot as i64));
        self.runtime_void(&rt::TRACE, vec![name, line]);
        self.terminate(Terminator::Jump(target));
        self.current = current;
        self.unwinding.notes.insert(key, block);
        Some(block)
    }

    /// The same for instructions that go there themselves.
    pub(super) fn noting_at(&mut self, pos: Pos) -> Option<BlockId> {
        let around = self.spot;
        if around == 0 {
            self.spot = pos.line;
        }
        let target = self.noting_target();
        self.spot = around;
        target
    }

    /// Follows everything that can fail.
    pub(super) fn check_raised(&mut self) {
        if let Some(target) = self.noting_target() {
            self.emit(Instruction::CheckRaised { target });
        }
    }

    /// Follows calls that always fail.
    pub(super) fn failed(&mut self) {
        let target = self.noting_target();
        self.terminate(target.map_or(Terminator::Unreachable, Terminator::Jump));
    }

    /// The same where an exception that was caught here goes on, which is no new place.
    fn goes_on(&mut self) {
        let target = self.error_target();
        self.terminate(target.map_or(Terminator::Unreachable, Terminator::Jump));
    }

    /// Sends errors in what follows to `block`.
    pub(super) fn push_frame(&mut self, block: BlockId) {
        let (scopes, held) = (self.unwinding.scopes.len(), self.unwinding.held.len());
        self.unwinding.frames.push(Frame { block, scopes, held });
    }

    // ---- Leaving blocks ----

    pub(super) fn enter_loop(&mut self, next: BlockId, end: BlockId) {
        let (scopes, held) = (self.unwinding.scopes.len(), self.unwinding.held.len());
        self.loops.push(Loop { next, end, scopes, held });
    }

    /// Does what is necessary to get out of the scopes from number `scopes` on.
    /// It can happen that this never ends normally. What follows in the source
    /// is still inside them.
    fn leave(&mut self, scopes: usize) {
        let (saved_scopes, saved_frames) = (self.unwinding.scopes.clone(), self.unwinding.frames.clone());
        let saved_handling = self.unwinding.handling.clone();
        while self.unwinding.scopes.len() > scopes && !self.terminated() {
            match self.unwinding.scopes.pop().expect("there are more than `scopes`") {
                Scope::Owned(local, ty) => {
                    self.end_name(local);
                    self.release_owned(local, ty);
                }
                Scope::Finally { body, frames, handling } => {
                    self.unwinding.frames.truncate(frames);
                    self.unwinding.handling.truncate(handling);
                    self.block(body);
                }
                Scope::Exit { call, hidden, frames, handling } => {
                    self.unwinding.frames.truncate(frames);
                    self.unwinding.handling.truncate(handling);
                    self.expr(call);
                    self.end_variables(&hidden);
                }
            }
        }
        self.unwinding.scopes = saved_scopes;
        self.unwinding.frames = saved_frames;
        self.unwinding.handling = saved_handling;
    }

    /// Leaves the function with an owned value.
    pub(super) fn return_value(&mut self, value: Value) {
        let ty = self.source.result();
        let value = (self.convert(value, ty), ty);
        self.branch_held(|s| {
            s.hold(value);
            s.leave(0);
            s.unhold(value.0);
            // In a `finally` block, this can replace another `return`.
            s.abandon(0);
        });
        if !self.terminated() {
            self.release_variables(false);
            self.finish_function(value.0);
        }
    }

    /// Releases the held values from number `from` on.
    fn abandon(&mut self, from: usize) {
        if !self.terminated() {
            for value in self.unwinding.held.split_off(from) {
                self.release(value);
            }
        }
    }

    /// Leaves a loop, or its current round.
    pub(super) fn jump_out(&mut self, to: Loop, target: BlockId) {
        self.branch_held(|s| {
            s.leave(to.scopes);
            s.abandon(to.held);
        });
        self.terminate(Terminator::Jump(target));
    }

    // ---- Statements ----

    pub(super) fn raise(&mut self, value: Option<&Expr>, cause: Option<&Expr>, pos: Pos) {
        self.spot = pos.line;
        let is_new = value.is_some();
        let exception = match (value, self.unwinding.handling.last().copied()) {
            (Some(value), _) => {
                let exception = self.expr(value);
                if let Some(cause) = cause {
                    self.hold((exception, value.ty));
                    let cause = if cause.ty == Type::None { self.zero(Ty::Ptr) } else { self.expr(cause) };
                    self.unhold(exception);
                    self.runtime_void(&rt::EXCEPTION_CAUSE, vec![exception, cause]);
                }
                exception
            }
            (None, Some(handled)) => {
                let exception = self.load(handled);
                self.runtime_void(&rt::OBJECT_RETAIN, vec![exception]);
                exception
            }
            (None, None) => {
                let line = self.int(pos.line as i64);
                self.runtime_void(&rt::RAISE_AGAIN, vec![line]);
                return self.failed();
            }
        };
        let line = self.int(pos.line as i64);
        self.runtime_void(&rt::RAISE, vec![exception, line]);
        if is_new { self.failed() } else { self.goes_on() }
    }

    /// Takes the pending exception. A scope owns it from here on.
    fn take_raised(&mut self) -> LocalId {
        let exception = self.runtime(&rt::TAKE_RAISED, vec![]);
        let local = self.new_local(Ty::Ptr);
        self.store(local, exception);
        self.unwinding.scopes.push(Scope::Owned(local, self.exception_type()));
        // What was in use has been released on the way here.
        self.checkpoint();
        local
    }

    /// The same, where the program can see that the exception is being handled.
    fn handle_raised(&mut self) -> LocalId {
        let local = self.take_raised();
        // What the library handles is not for programs to see.
        if !self.source.library {
            let exception = self.load(local);
            self.runtime_void(&rt::HANDLE, vec![exception]);
            self.unwinding.tracked.insert(local);
        }
        local
    }

    fn exception_type(&self) -> Type {
        // All classes are released in the same way.
        Type::Class(self.program.classes[0].info)
    }

    /// Ends the handling of an exception and goes on at `end`.
    fn handled(&mut self, exception: LocalId, end: BlockId) {
        self.unwinding.scopes.pop();
        if !self.terminated() {
            self.end_name(exception);
            self.release_owned(exception, self.exception_type());
            self.terminate(Terminator::Jump(end));
        }
    }

    /// Raises the exception being handled again, and ends its scope.
    fn pass_on(&mut self, exception: LocalId) {
        self.unwinding.scopes.pop();
        if !self.terminated() {
            let (value, line) = (self.load(exception), self.int(0));
            self.runtime_void(&rt::RAISE, vec![value, line]);
            if self.unwinding.tracked.contains(&exception) {
                self.runtime_void(&rt::HANDLED, vec![]);
            }
            self.goes_on();
        }
    }

    /// Ends the variable that a handler has for an exception, and so what the exception
    /// keeps.
    fn end_name(&mut self, exception: LocalId) {
        if let Some(var) = self.unwinding.names.get(&exception).copied() {
            self.end_variables(&[var]);
        }
    }

    /// Releases what hidden variables have, if the program can tell when.
    fn end_variables(&mut self, variables: &[VarRef]) {
        if self.plan.checkpoints != Checkpoints::All || self.terminated() {
            return;
        }
        for var in variables {
            let ty = self.variable_type(*var);
            if ty.is_nullable() {
                let nothing = self.zero(Ty::Ptr);
                self.replace(*var, (nothing, ty));
            }
        }
        self.checkpoint();
    }

    fn assign_exception(&mut self, var: VarRef, exception: LocalId) {
        let value = (self.load(exception), self.exception_type());
        self.retain(value);
        self.replace(var, value);
    }

    pub(super) fn try_statement(
        &mut self,
        body: &'a [Stmt],
        handlers: &'a [typed::Handler],
        else_body: &'a [Stmt],
        finally_body: &'a [Stmt],
    ) {
        if finally_body.is_empty() {
            return self.try_except(body, handlers, else_body);
        }
        let (failed, end) = (self.new_block(), self.new_block());
        let (frames, handling) = (self.unwinding.frames.len(), self.unwinding.handling.len());
        self.unwinding.scopes.push(Scope::Finally { body: finally_body, frames, handling });
        self.push_frame(failed);
        self.try_except(body, handlers, else_body);
        self.unwinding.frames.pop();
        self.unwinding.scopes.pop();
        self.block(finally_body);
        self.terminate(Terminator::Jump(end));

        self.current = failed;
        let exception = self.handle_raised();
        self.block(finally_body);
        self.pass_on(exception);
        self.current = end;
    }

    fn try_except(&mut self, body: &'a [Stmt], handlers: &'a [typed::Handler], else_body: &'a [Stmt]) {
        if handlers.is_empty() {
            return self.block(body);
        }
        let (failed, end) = (self.new_block(), self.new_block());
        self.push_frame(failed);
        self.block(body);
        self.unwinding.frames.pop();
        self.block(else_body);
        self.terminate(Terminator::Jump(end));

        self.current = failed;
        let exception = self.handle_raised();
        for handler in handlers {
            let next = self.new_block();
            if let Some(classes) = &handler.classes {
                let found = self.new_block();
                for class in classes {
                    let (value, class) = (self.load(exception), self.int(*class as i64));
                    let matches = self.runtime(&rt::EXCEPTION_MATCHES, vec![value, class]);
                    let other = self.new_block();
                    self.branch(matches, found, other);
                    self.current = other;
                }
                if let Some((var, test)) = &handler.test {
                    self.assign_exception(*var, exception);
                    let matches = self.expr(test);
                    let nothing = self.none(self.exception_type());
                    self.replace(*var, (nothing, self.exception_type()));
                    self.branch(matches, found, next);
                } else {
                    self.terminate(Terminator::Jump(next));
                }
                self.current = found;
            }
            let scopes = self.unwinding.scopes.len();
            self.unwinding.names.remove(&exception);
            if let Some(var) = handler.var {
                self.assign_exception(var, exception);
                self.unwinding.names.insert(exception, var);
            }
            self.unwinding.handling.push(exception);
            self.block(&handler.body);
            self.unwinding.handling.pop();
            let owner = self.unwinding.scopes[scopes - 1];
            self.handled(exception, end);
            self.unwinding.scopes.push(owner);
            self.current = next;
        }
        // After a handler for everything, nothing leads here.
        self.pass_on(exception);
        self.current = end;
    }

    /// Evaluates something, and goes to `stop` if that raises an exception of
    /// the class.
    pub(super) fn catch(&mut self, class: usize, stop: BlockId, evaluate: impl FnOnce(&mut Self) -> Reg) -> Reg {
        let failed = self.new_block();
        self.push_frame(failed);
        let result = evaluate(self);
        self.unwinding.frames.pop();
        // Blocks must follow those that define their registers.
        let end = self.new_block();
        self.terminate(Terminator::Jump(end));

        self.current = failed;
        let exception = self.take_raised();
        let (value, class) = (self.load(exception), self.int(class as i64));
        let matches = self.runtime(&rt::EXCEPTION_MATCHES, vec![value, class]);
        let (found, other) = (self.new_block(), self.new_block());
        self.branch(matches, found, other);
        let owner = *self.unwinding.scopes.last().expect("the exception has a scope");
        self.current = found;
        self.handled(exception, stop);
        self.unwinding.scopes.push(owner);
        self.current = other;
        self.pass_on(exception);
        self.current = end;
        result
    }

    pub(super) fn with_statement(
        &mut self,
        enter: &'a [Stmt],
        body: &'a [Stmt],
        exit: &'a Expr,
        kind: VarRef,
        error: VarRef,
    ) {
        self.block(enter);
        let Some(Stmt::Assign { var: object, .. }) = enter.first() else { unreachable!("it starts with the object") };
        let hidden = [*object, kind, error];
        let (failed, end) = (self.new_block(), self.new_block());
        let (frames, handling) = (self.unwinding.frames.len(), self.unwinding.handling.len());
        self.unwinding.scopes.push(Scope::Exit { call: exit, hidden, frames, handling });
        self.push_frame(failed);
        self.block(body);
        self.unwinding.frames.pop();
        self.unwinding.scopes.pop();
        if !self.terminated() {
            self.expr(exit);
            self.terminate(Terminator::Jump(end));
        }

        self.current = failed;
        let exception = self.handle_raised();
        self.assign_exception(error, exception);
        let value = self.load(exception);
        let is_type = |class: &typed::ClassLayout| class.info.0.name == "@type";
        let class = self.program.classes.iter().position(is_type).expect("programs with 'with' have it");
        let class = self.int(class as i64);
        let ty = self.runtime(&rt::EXCEPTION_TYPE, vec![value, class]);
        self.replace(kind, (ty, self.exception_type()));
        let suppressed = self.expr(exit);
        let (swallow, go_on) = (self.new_block(), self.new_block());
        self.branch(suppressed, swallow, go_on);
        let owner = *self.unwinding.scopes.last().expect("the exception has a scope");
        self.current = swallow;
        self.handled(exception, end);
        self.unwinding.scopes.push(owner);
        self.current = go_on;
        self.pass_on(exception);
        self.current = end;
        self.end_variables(&hidden);
    }

    /// Stores the arguments of a builtin exception, which are held. Those in the
    /// list `rest` follow.
    pub(super) fn init_exception(&mut self, object: Reg, args: &[Value], rest: Option<VarRef>, pos: Pos) {
        self.at = pos;
        let field = |(name, field): &(String, usize)| (name == "@args").then_some(*field);
        let field = self.program.classes[0].info.0.fields.iter().find_map(field).expect("all exceptions have it");
        // Unknown if the program does not read them.
        let whole = self.program.fields[field].ty.item();
        let mut items = Vec::new();
        for (value, ty) in args.iter().copied() {
            self.retain((value, ty));
            items.push(if whole == Type::Unknown { (value, ty) } else { (self.convert((value, ty), whole), whole) });
        }
        let mut tuple = if items.is_empty() && rest.is_none() {
            self.define(|dst| Instruction::ConstNull { dst })
        } else {
            self.tuple(items)
        };
        if let Some(rest) = rest {
            let (first, list, ty) = (tuple, self.read(rest), self.variable_type(rest));
            let last = self.runtime(&rt::LIST_TO_TUPLE, vec![list]);
            let item = if whole != Type::Unknown {
                whole
            } else {
                args.iter().fold(ty.item(), |all, (_, ty)| all.mix(*ty).unwrap_or(all))
            };
            let (kind, line) = (self.int(kind(item)), self.int(pos.line as i64));
            tuple = self.runtime(&rt::TUPLE_CONCAT, vec![first, last, kind, line]);
            self.runtime_void(&rt::TUPLE_RELEASE, vec![first]);
            self.runtime_void(&rt::TUPLE_RELEASE, vec![last]);
        }
        self.runtime_void(&rt::EXCEPTION_INIT, vec![object, tuple]);
    }

    /// Tells the runtime which of the arguments that it makes fit the type of
    /// `args`.
    pub(super) fn define_arguments(&mut self) {
        let fields = self.program.classes.first().and_then(|class| class.info.field("@args"));
        let Some(whole) = fields.map(|field| self.program.fields[field.id].ty.item()) else { return };
        if self.program.origins.iter().any(Option::is_some) {
            for member in whole.members() {
                let (len, kinds) = match member {
                    Type::Tuple(items) => (items.len() as i64, items.iter().map(|ty| kind(*ty) as u8 as char).collect()),
                    Type::Row(item) => (-1, (kind(*item) as u8 as char).to_string()),
                    _ => continue,
                };
                let (len, kinds) = (self.int(len), self.string(&kinds));
                self.runtime_void(&rt::EXCEPTION_TUPLE, vec![len, kinds]);
            }
        }
        let mut needs_shape = false;
        for (origin, types) in self.program.origins.iter().enumerate() {
            let Some(types) = types else { continue };
            let (mut kinds, mut unfit) = (0i64, 0i64);
            for member in whole.members() {
                let same = |ty: &Type| ty.members().into_iter().filter(|ty| ty.is_like(member)).all(|ty| fits_argument(ty, member));
                kinds |= match member {
                    // A small one can be put there as a machine number.
                    Type::Big => 1 << kind(Type::Big) | 1 << kind(Type::Int),
                    // The contents must look as expected.
                    _ if !types.iter().all(same) => {
                        let like = |ty: &Type| ty.members().into_iter().filter(|ty| ty.is_like(member)).all(|ty| converts(ty, member));
                        if types.iter().all(like) {
                            needs_shape = true;
                            1 << kind(member)
                        } else {
                            // Nor can tuples of another length have this kind.
                            unfit |= 1 << kind(member);
                            0
                        }
                    }
                    member => 1 << kind(member),
                };
            }
            if whole.can_be_none() {
                kinds |= 1 << kind(Type::None);
            }
            let (origin, kinds) = (self.int(origin as i64), self.int(kinds & !unfit));
            self.runtime_void(&rt::EXCEPTION_KINDS, vec![origin, kinds]);
        }
        if needs_shape {
            let mut text = String::new();
            shape(whole, &mut text);
            let text = self.string(&text);
            self.runtime_void(&rt::EXCEPTION_SHAPE, vec![text]);
        }
    }
}
