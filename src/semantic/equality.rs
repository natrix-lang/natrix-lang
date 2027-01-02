//! Equality inside containers.
//!
//! The runtime compares what containers hold, and calls `__eq__` for objects. The method
//! that it usually calls takes another object of the same class. But Python also asks an
//! object when it meets a number, a text, None or an object of another class, as in
//! `5 in [Value(5), 1]`. So while a program is typed, this collects what the objects of each
//! class can meet, and compiles `__eq__` once more for an operand that can be any of that.
//!
//! If that is not possible, the runtime raises an error when two such values really meet.

use super::*;

/// What a class does with values that its usual `__eq__` does not take.
#[derive(Debug, Clone)]
pub enum Equality {
    /// They are never equal: the method is a generated one that says so.
    Never,
    /// Objects of a named tuple are equal to other tuples with the same items, which are in
    /// these attributes.
    Tuple(Vec<usize>),
    /// This function compares an object with a value of this type.
    Asks(usize, Type),
}

/// What the objects of classes can be compared with inside containers.
#[derive(Default)]
pub(super) struct Meetings {
    /// Whether a class in use has an `__eq__` that could accept anything.
    matters: bool,
    /// By the number of the class.
    others: HashMap<usize, Vec<Type>>,
    /// Types whose contents were looked at in this round.
    seen: HashSet<Type>,
    /// Pairs of types that were compared. Some types contain themselves.
    pairs: HashSet<(Type, Type)>,
    /// The functions found in this round.
    functions: HashMap<usize, (usize, Type)>,
}

impl<'a> Analyzer<'a> {
    /// Starts a round.
    pub(super) fn forget_meetings(&mut self) {
        let matters = (0..self.classes.len()).any(|id| self.classes[id].created && self.asks_others(self.classes[id].info).is_some());
        self.meetings = Meetings { matters, ..Meetings::default() };
    }

    /// The class whose `__eq__` the objects of a class have, unless it was generated. That
    /// only accepts objects of the class.
    fn asks_others(&self, class: Class) -> Option<Class> {
        let owner = self.find_method(class, "__eq__")?;
        let data = &self.classes[owner.0.id];
        let is_written = self.functions[&data.methods["__eq__"].key].pos != data.pos;
        (is_written && class.0.value.is_none()).then_some(owner)
    }

    /// Notes that a program has values of a type. What one container holds can meet.
    pub(super) fn note_type(&mut self, ty: Type) {
        if !self.meetings.matters || !ty.has_hooks() || !self.meetings.seen.insert(ty) {
            return;
        }
        let contents = match ty {
            Type::List(item) | Type::Set(item) | Type::Frozen(item) | Type::Row(item) => vec![*item],
            Type::Dict(key, value) | Type::View(_, key, value) => vec![*key, *value],
            Type::Tuple(items) | Type::Mixed(items) => items.to_vec(),
            Type::Optional(inner) => vec![*inner],
            Type::Iterator(steps) => vec![steps.item],
            _ => return,
        };
        for item in contents {
            self.note_type(item);
            self.note_meeting(item, item);
        }
    }

    /// Notes that a value of one type can be compared with one of the other, each of which
    /// is in a container.
    pub(super) fn note_meeting(&mut self, a: Type, b: Type) {
        if !self.meetings.matters || !(a.has_hooks() || b.has_hooks()) || !self.meetings.pairs.insert((a, b)) {
            return;
        }
        if a == b && !a.is_mixed() && !matches!(a.some(), Type::Class(_)) {
            return self.note_contents(a.some(), b.some());
        }
        for x in a.members() {
            for y in b.members() {
                self.note_contents(x, y);
                self.note_object(x, y);
                self.note_object(y, x);
            }
        }
    }

    /// The same for what two containers hold.
    pub(super) fn note_contents(&mut self, a: Type, b: Type) {
        match (a, b) {
            (Type::List(a), Type::List(b)) => self.note_meeting(*a, *b),
            (Type::Set(a) | Type::Frozen(a), Type::Set(b) | Type::Frozen(b)) => self.note_meeting(*a, *b),
            (Type::Dict(k, v), Type::Dict(l, w)) => {
                self.note_meeting(*k, *l);
                self.note_meeting(*v, *w);
            }
            (Type::Tuple(a), Type::Tuple(b)) => a.iter().zip(b).for_each(|(a, b)| self.note_meeting(*a, *b)),
            (a, b) if a.is_tuple() && b.is_tuple() => {
                let count = if let Type::Tuple(items) = a { items.len() } else { b.tuple_types(1).len() };
                a.tuple_types(count).into_iter().zip(b.tuple_types(count)).for_each(|(a, b)| self.note_meeting(a, b));
            }
            _ => {}
        }
    }

    fn note_object(&mut self, object: Type, other: Type) {
        let Type::Class(class) = object else { return };
        let other = if other == Type::Int { Type::Big } else { other };
        for class in self.family(class) {
            let Some(owner) = self.asks_others(class) else { continue };
            let wanted = self.comparison_operand(owner, "__eq__");
            if matches!(other, Type::Class(other) if other.is_a(wanted)) {
                continue;
            }
            let others = self.meetings.others.entry(class.0.id).or_default();
            if !others.contains(&other) {
                others.push(other);
            }
        }
    }

    /// Compiles `__eq__` for what objects can meet, at the end of a round.
    pub(super) fn equality_hooks(&mut self) {
        let mut all: Vec<(usize, Vec<Type>)> = std::mem::take(&mut self.meetings.others).into_iter().collect();
        all.sort_by_key(|(id, _)| *id);
        for (id, others) in all {
            if !self.classes[id].created {
                continue;
            }
            let class = self.classes[id].info;
            let Some((owner, member)) = self.find_member(class, "__eq__") else { continue };
            let wanted = Type::Class(self.comparison_operand(owner, "__eq__"));
            // Something in a container must be exactly what the method expects. Generators and
            // functions are left out.
            let plain = |ty: &Type| !matches!(ty, Type::Iterator(_) | Type::Coroutine(_) | Type::Task(_) | Type::View(..) | Type::Function(_));
            let Some(all) = others.iter().copied().filter(plain).try_fold(wanted, |all, ty| all.mix(ty)) else { continue };
            let members = all.members();
            let is_exact = |ty: &Type| matches!(ty, Type::Class(_)) || members.contains(ty);
            let wrong: Vec<Type> = others.iter().copied().filter(|ty| !is_exact(ty)).collect();
            let fits = |ty: &Type| wanted.is_like(*ty) || !wrong.iter().any(|wrong| wrong.form().0 == ty.form().0);
            let all = Type::one_of(members.into_iter().filter(fits).collect()).or_none();
            // This function can have errors that the program never gets to see, because these
            // values need not meet.
            let pos = self.functions[&member.key].pos;
            let (postponed, contradiction, returned) = (self.postponed.take(), self.contradiction.take(), self.instances[0].returned);
            self.trying += 1;
            let result = self.specialize(&member.key, vec![Type::Class(owner), all], pos);
            self.trying -= 1;
            let works = self.postponed.is_none() && self.contradiction.is_none();
            (self.postponed, self.contradiction) = (postponed, contradiction);
            self.instances[0].returned = returned;
            if let (Ok(Some(function)), true) = (result, works) {
                let instance = &self.instances[function];
                if instance.never_returns || instance.ret == Type::Bool {
                    self.meetings.functions.insert(id, (function, all));
                }
            }
        }
    }

    /// What the runtime gets to know about a class.
    pub(super) fn equality_of(&self, class: Class) -> Option<Equality> {
        if let Some((function, ty)) = self.meetings.functions.get(&class.0.id) {
            return Some(Equality::Asks(*function, *ty));
        }
        if self.has_plain_equality(class) {
            let fields = self.tuple_fields(class).into_iter().filter_map(|name| class.field(&name));
            return Some(Equality::Tuple(fields.map(|field| field.slot).collect()));
        }
        (self.find_method(class, "__eq__").is_some() && self.asks_others(class).is_none()).then_some(Equality::Never)
    }

    /// `item in list` where the items have another type that can still be equal. Compares
    /// them one by one.
    pub(super) fn contains_other(&mut self, cx: &Context, item: Expr, list: Expr, negated: bool, pos: Pos) -> Result<Expr> {
        let (operands, mut parts) = self.keep(cx.instance, vec![item, list], pos);
        let list = parts.pop().expect("there are two");
        let item = parts.pop().expect("there are two");
        let ty = list.ty.item();
        let name = format!("among@{}:{}:{ty}", pos.line, pos.col);
        let var = self.hidden(cx.instance, name.clone(), ty);
        let found = Expr { kind: ExprKind::Load { var, name, checked: false }, ty, pos };
        let element = Box::new(self.equality(cx, item, ast::CompareOp::Eq, found, pos)?);
        let clause = Clause { pattern: Pattern::Var(var), iterable: Iterable::Sequence(list), conditions: Vec::new() };
        let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
        let mut result = boolean(ExprKind::Fold { fold: Fold::Any, element, clauses: vec![clause] });
        if negated {
            result = boolean(ExprKind::Not(Box::new(result)));
        }
        Ok(Self::with_operands(operands, result))
    }
}
