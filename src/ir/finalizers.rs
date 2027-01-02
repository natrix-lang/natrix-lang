//! Where code of the program can run because an object is freed.
//!
//! The runtime never calls `__del__` where an object loses its last reference, but at the
//! next [checkpoint](Lowering::checkpoint). That is an instruction of its own, so all
//! that is known about releasing values stays true: it changes nothing that the program
//! can see. Checkpoints come after statements, at the start of blocks, and around calls
//! of compiled functions, after which nothing counts on what it knew about variables and
//! lists. Programs in which nothing can happen when objects are freed have none.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Checkpoints {
    None,
    /// Only to search for circles, which can lead through generators. Ending these runs
    /// their `finally` blocks.
    Searches,
    All,
}

/// What is decided for the whole program.
pub(super) struct Plan {
    /// Which classes, and after them which functions that are values, have objects that can
    /// refer to themselves through others. Can also name some more.
    pub circular: Vec<bool>,
    /// The same for those with a `__del__` or weak references.
    pub watched: Vec<bool>,
    pub checkpoints: Checkpoints,
}

impl Plan {
    pub fn new(program: &typed::Program) -> Plan {
        let (circular, has_generators) = circular(program);
        let finalizes = |class: &typed::ClassLayout| class.hooks.iter().any(|(hook, _, _)| *hook >= typed::FREEING);
        let count = circular.len();
        if !program.classes.iter().any(finalizes) {
            let checkpoints = if has_generators { Checkpoints::Searches } else { Checkpoints::None };
            return Plan { circular, watched: vec![false; count], checkpoints };
        }
        let mut watched = vec![false; count];
        // What weak references refer to.
        let mut targets = Vec::new();
        program.fields.iter().filter(|field| field.is_weak).for_each(|field| Graph::new(program).collect(field.ty, &mut targets));
        // A function that captures nothing is there only once, and always.
        let first = program.classes.len();
        targets.retain(|id| *id < first || !program.values[id - first].captures.is_empty());
        targets.into_iter().for_each(|id| watched[id] = true);
        for (id, class) in program.classes.iter().enumerate() {
            // Exceptions keep the variables of functions that they end.
            watched[id] |= finalizes(class) || class.info.0.is_exception;
        }
        Plan { circular, watched, checkpoints: Checkpoints::All }
    }
}

/// Finds out which objects a value can lead to.
struct Graph<'a> {
    program: &'a typed::Program,
    /// The iterators on the way.
    iterators: Vec<Type>,
}

impl<'a> Graph<'a> {
    fn new(program: &'a typed::Program) -> Graph<'a> {
        Graph { program, iterators: Vec::new() }
    }

    fn collect(&mut self, ty: Type, out: &mut Vec<usize>) {
        let program = self.program;
        match ty {
            Type::Class(class) => {
                let family = program.classes.iter().enumerate().filter(|(_, other)| other.info.is_a(class));
                out.extend(family.map(|(id, _)| id));
            }
            Type::Function(all) => out.extend(all.0.iter().map(|info| program.classes.len() + info.id)),
            Type::List(item) | Type::Set(item) | Type::Frozen(item) | Type::Row(item) | Type::Optional(item) => self.collect(*item, out),
            Type::Dict(key, value) => {
                self.collect(*key, out);
                self.collect(*value, out);
            }
            Type::Tuple(items) | Type::Mixed(items) => items.iter().for_each(|item| self.collect(*item, out)),
            Type::Nested(nest) => nest.leaves().iter().for_each(|item| self.collect(*item, out)),
            // It can come from every generator function with such a result.
            Type::Iterator(_) | Type::Coroutine(_) if !self.iterators.contains(&ty) => {
                self.iterators.push(ty);
                let makers = program.functions.iter().filter(|function| function.kind != FunctionKind::Plain && function.ret == ty);
                makers.for_each(|function| function.locals.iter().for_each(|local| self.collect(local.ty, out)));
            }
            // It has the coroutine, and then its result or an exception.
            Type::Task(result) if !self.iterators.contains(&ty) => {
                self.iterators.push(ty);
                self.collect(*result, out);
                self.collect(Type::Coroutine(result), out);
                let classes = program.classes.iter().enumerate();
                out.extend(classes.filter(|(_, class)| class.info.0.is_exception).map(|(id, _)| id));
            }
            _ => {}
        }
    }
}

/// See [`Plan::circular`]. Also returns whether generators can be part of a circle.
fn circular(program: &typed::Program) -> (Vec<bool>, bool) {
    let of_class = |class: &typed::ClassLayout| {
        let (mut out, mut graph) = (Vec::new(), Graph::new(program));
        if class.info.0.is_exception {
            program.raised.iter().for_each(|ty| graph.collect(*ty, &mut out));
        }
        let fields = class.info.0.fields.iter().filter(|(name, _)| !name.is_empty());
        let owned = fields.map(|(_, field)| &program.fields[*field]).filter(|field| !field.is_weak);
        owned.for_each(|field| graph.collect(field.ty, &mut out));
        (out, !graph.iterators.is_empty())
    };
    let of_function = |function: &typed::FunctionValue| {
        let (mut out, mut graph) = (Vec::new(), Graph::new(program));
        function.captures.iter().for_each(|capture| graph.collect(capture.ty, &mut out));
        (out, !graph.iterators.is_empty())
    };
    let (refers, has_iterator): (Vec<Vec<usize>>, Vec<bool>) =
        program.classes.iter().map(of_class).chain(program.values.iter().map(of_function)).unzip();
    let mut circular = vec![true; refers.len()];
    // In a circle, everything refers to something and is referred to.
    loop {
        let mut used = vec![false; refers.len()];
        for (from, to) in refers.iter().enumerate().filter(|(from, _)| circular[*from]) {
            to.iter().filter(|to| circular[**to] && circular[from]).for_each(|to| used[*to] = true);
        }
        let stays = |i: usize| circular[i] && used[i] && refers[i].iter().any(|to| circular[*to]);
        let next: Vec<bool> = (0..refers.len()).map(stays).collect();
        if next == circular {
            let has_generators = (0..refers.len()).any(|i| circular[i] && has_iterator[i]);
            return (circular, has_generators);
        }
        circular = next;
    }
}

/// Whether freeing a value of this type can free an object.
pub(super) fn may_hold_objects(ty: Type) -> bool {
    ty.is_heap() && !matches!(ty.some(), Type::Str | Type::Bytes | Type::Big | Type::Complex)
}

/// Whether evaluating an expression certainly frees no object.
fn frees_nothing(expr: &Expr) -> bool {
    let all = |list: &[Expr]| list.iter().all(frees_nothing);
    match &expr.kind {
        ExprKind::Int(_) | ExprKind::BigInt(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::None => true,
        ExprKind::Load { .. } | ExprKind::Cell(_) | ExprKind::Item | ExprKind::Carried(_) | ExprKind::Evaluated(_) | ExprKind::Fail(_) => true,
        ExprKind::Neg(e) | ExprKind::Not(e) | ExprKind::Truthy(e) | ExprKind::Same(e) => frees_nothing(e),
        ExprKind::Builtin { arg: e, .. } | ExprKind::Unwrap { value: e, .. } | ExprKind::Cast { value: e, .. } | ExprKind::IsType { value: e, .. } => frees_nothing(e),
        ExprKind::TupleItem { base: e, .. } | ExprKind::Require { object: e, .. } | ExprKind::IsInstance { object: e, .. } => frees_nothing(e),
        ExprKind::Attribute { object, defaults, .. } => frees_nothing(object) && defaults.is_empty(),
        ExprKind::Binary { left: a, right: b, .. } | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::DivMod { left: a, right: b } => frees_nothing(a) && frees_nothing(b),
        ExprKind::Index { base: a, index: b } | ExprKind::Format { value: a, spec: b } | ExprKind::Is { left: a, right: b, .. } => frees_nothing(a) && frees_nothing(b),
        ExprKind::Contains { item, container, .. } => frees_nothing(item) && frees_nothing(container),
        ExprKind::Compare { first, rest } => frees_nothing(first) && rest.iter().all(|(_, e)| frees_nothing(e)),
        ExprKind::Conditional { condition, then_value, else_value } => frees_nothing(condition) && frees_nothing(then_value) && frees_nothing(else_value),
        ExprKind::List(items) | ExprKind::Tuple(items) | ExprKind::Concat(items) => all(items),
        ExprKind::Method { method, object, args } => !method.mutates() && frees_nothing(object) && all(args),
        _ => false,
    }
}

impl Lowering<'_> {
    /// Runs what waits for a place where code of the program can run.
    pub(super) fn checkpoint(&mut self) {
        if self.plan.checkpoints == Checkpoints::All && !self.terminated() {
            self.runtime_void(&rt::CHECKPOINT, vec![]);
        }
    }

    /// The same where a statement ends, if it can have freed something.
    pub(super) fn after_statement(&mut self, stmt: &Stmt) {
        if self.terminated() {
            return;
        }
        match self.plan.checkpoints {
            Checkpoints::None => {}
            Checkpoints::Searches if std::mem::take(&mut self.has_new) => self.runtime_void(&rt::CHECKPOINT, vec![]),
            Checkpoints::Searches => {}
            Checkpoints::All => {
                let is_quiet = match stmt {
                    Stmt::Assign { var, value } => !may_hold_objects(self.variable_type(*var)) && frees_nothing(value),
                    Stmt::Expr(value) => frees_nothing(value),
                    _ => false,
                };
                if !is_quiet {
                    self.checkpoint();
                }
            }
        }
    }

    /// Whether an expression can free values that it used itself. Calls have checkpoints
    /// anyway, and parts of others that are not used yet must stay.
    pub(super) fn frees_parts(&self, expr: &Expr) -> bool {
        let is_call = matches!(expr.kind, ExprKind::Call { .. } | ExprKind::CallValue { .. } | ExprKind::Invoke { .. } | ExprKind::New { .. } | ExprKind::Function { .. });
        self.plan.checkpoints == Checkpoints::All && !is_call && !frees_nothing(expr)
    }

    /// Runs what waits after an expression has freed what it used.
    pub(super) fn settle(&mut self, expr: &Expr, mut operand: Operand) -> Operand {
        if self.frees_parts(expr) {
            if !operand.owned && operand.value.1.is_heap() {
                // That can free what the value was borrowed from.
                self.retain(operand.value);
                self.hold(operand.value);
                operand.owned = true;
            }
            self.checkpoint();
        }
        operand
    }

    /// Like [`has_effects`], also if there can be a checkpoint meanwhile with something to do.
    pub(super) fn has_effects(&self, expr: &Expr) -> bool {
        has_effects(expr) || (self.plan.checkpoints != Checkpoints::None && !frees_nothing(expr))
    }

    /// Tells the runtime at the end of the program what the globals own, in the order in
    /// which they were assigned.
    pub(super) fn end_globals(&mut self) {
        let (globals, locals) = (&self.program.globals, &self.source.locals);
        let all = globals.iter().enumerate().map(|(i, variable)| (VarRef::Global(i), variable));
        let all = all.chain(locals.iter().enumerate().map(|(i, variable)| (VarRef::Local(i), variable)));
        let mut all: Vec<(VarRef, &typed::Variable)> = all.filter(|(_, variable)| may_hold_objects(variable.ty)).collect();
        let order = &self.program.order;
        all.sort_by_key(|(_, variable)| order.iter().position(|name| *name == variable.name).unwrap_or(order.len()));
        for (var, variable) in all {
            let value = self.read(var);
            let kind = self.int(kind(variable.ty));
            self.runtime_void(&rt::END_GLOBAL, vec![kind, value]);
        }
    }

    /// Ends the variables of a comprehension, if the program can tell when.
    pub(super) fn end_pattern(&mut self, pattern: &Pattern) {
        match pattern {
            _ if self.plan.checkpoints != Checkpoints::All => {}
            Pattern::Tuple(parts, _) | Pattern::Chain(parts) => parts.iter().for_each(|part| self.end_pattern(part)),
            Pattern::Starred(part) => self.end_pattern(part),
            Pattern::Var(var) => {
                // Functions can still use those in cells.
                let is_cell = matches!(var, VarRef::Local(index) if self.cells[*index].is_some());
                let ty = self.variable_type(*var);
                if !is_cell && may_hold_objects(ty) {
                    let old = self.read(*var);
                    let nothing = self.zero(machine_type(ty));
                    self.assign(*var, nothing);
                    self.release((old, ty));
                }
            }
            _ => {}
        }
    }

    /// Gives a variable of a function that an exception ends to the exception.
    pub(super) fn keep(&mut self, value: Reg, kind: i64) {
        let item = self.define(|dst| Instruction::ToItem { dst, src: value });
        let kind = self.int(kind);
        self.runtime_void(&rt::KEEP, vec![kind, item]);
    }

    /// Stores an owned object in an attribute that does not own it.
    pub(super) fn store_weakly(&mut self, object: Reg, field: Field, value: Value) {
        let slot = self.int(field.slot as i64);
        if value.1.is_mixed() || self.program.fields[field.id].ty.is_mixed() {
            let message = "weak references to objects of unrelated classes in one place are not supported yet";
            self.errors.push(CompileError { pos: self.at, message: message.into() });
        }
        let target = if value.1.is_heap() { value.0 } else { self.zero(Ty::Ptr) };
        self.runtime_void(&rt::WEAK_SET, vec![object, slot, target]);
        if self.program.fields[field.id].checked {
            self.runtime_void(&rt::OBJECT_MARK, vec![object, slot]);
        }
        self.release(value);
    }
}
