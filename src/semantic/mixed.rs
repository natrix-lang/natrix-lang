//! Values of several types.
//!
//! Where two types meet that have nothing in common, such as in `[1, "a"]`, the
//! result has the type [`Type::Mixed`], and each value says which type it has.
//! Printing, comparing and hashing leave the rest to the runtime. Everything
//! else is typed once for each type that the operands can have, and the program
//! chooses between the results. A type for which the operation makes no sense
//! leads to the error that Python has for it. Only if none of them makes sense,
//! the program is rejected.
//!
//! What assignments and `isinstance` say about local variables is kept with the
//! variables that are certainly assigned, as `name?+types`. Reading such a
//! variable then gives a value of these types only.

use super::*;
use std::fmt::Display;

/// What an operation gives for each combination of types.
pub(super) enum Arms {
    /// Does the first if the condition holds.
    Branch(Expr, Box<Arms>, Box<Arms>),
    Value(Expr),
    Fail(String, Pos),
}

/// An operation that was typed for several types. The variables hold the
/// operands meanwhile.
pub(super) struct Split {
    pub(super) operands: Vec<(VarRef, Expr)>,
    pub(super) arms: Arms,
}

/// Says which error Python raises if an operation does not work for some types,
/// or `None` if it would work there, so that the program must be rejected.
pub(super) type Failure<'f> = &'f dyn Fn(&[Type], &CompileError) -> Option<String>;

/// Stands for the types of a variable whose value is not known yet.
const NOT_KNOWN_YET: &str = "?";

/// The prefix of what is known about the types of a variable.
fn types_fact(name: &str) -> String {
    format!("{name}?+")
}

/// Names what tells a type from the others in a mixed one.
fn key(ty: Type) -> String {
    let (form, detail) = ty.form();
    format!("{form}.{detail}")
}

/// Joins what is known on two ways that lead to the same place: a variable has
/// one of the types that it has on either of them.
pub(super) fn join_types(a: &HashSet<String>, b: &HashSet<String>, joined: &mut HashSet<String>) {
    for entry in a {
        let Some((name, first)) = entry.split_once("?+") else { continue };
        let prefix = types_fact(name);
        let Some(second) = b.iter().find_map(|entry| entry.strip_prefix(&prefix)) else { continue };
        let mut keys: Vec<&str> = first.split(' ').chain(second.split(' ')).filter(|key| !key.is_empty()).collect();
        keys.sort();
        keys.dedup();
        joined.remove(entry);
        joined.insert(format!("{prefix}{}", keys.join(" ")));
    }
}

/// Another expression with the same value, if that takes no work.
pub(super) fn again(value: &Expr) -> Option<Expr> {
    let kind = match &value.kind {
        ExprKind::Int(n) => ExprKind::Int(*n),
        ExprKind::Float(n) => ExprKind::Float(*n),
        ExprKind::Bool(b) => ExprKind::Bool(*b),
        ExprKind::Str(text) => ExprKind::Str(text.clone()),
        ExprKind::None => ExprKind::None,
        ExprKind::Load { var: var @ VarRef::Local(_), name, checked: false } => {
            ExprKind::Load { var: *var, name: name.clone(), checked: false }
        }
        ExprKind::Cast { value, message } => ExprKind::Cast { value: Box::new(again(value)?), message: message.clone() },
        ExprKind::Unwrap { value, message } => ExprKind::Unwrap { value: Box::new(again(value)?), message: message.clone() },
        _ => return None,
    };
    Some(Expr { kind, ty: value.ty, pos: value.pos })
}

/// The type of the values that all arms give, and the first error.
impl Arms {
    /// The types of the views among the results.
    fn views(&self, found: &mut Vec<Type>) {
        match self {
            Arms::Branch(_, a, b) => {
                a.views(found);
                b.views(found);
            }
            Arms::Value(value) if matches!(value.ty, Type::View(..)) => found.push(value.ty),
            _ => {}
        }
    }
}

fn common(arms: &Arms, ty: &mut Type) -> Result<()> {
    match arms {
        Arms::Branch(_, a, b) => {
            common(a, ty)?;
            common(b, ty)
        }
        Arms::Value(value) => {
            *ty = ty.mix(value.ty).ok_or_else(|| too_different(*ty, value.ty, value.pos))?;
            Ok(())
        }
        Arms::Fail(..) => Ok(()),
    }
}

fn too_different(a: Type, b: Type, pos: Pos) -> CompileError {
    CompileError { pos, message: format!("this can be {a} or {b}, which is not supported") }
}

/// The names of the methods and attributes of builtin types that programs
/// commonly use. `None` for other types.
fn members_of(ty: Type) -> Option<&'static str> {
    Some(match ty {
        Type::Int | Type::Big | Type::Bool => {
            " bit_length bit_count conjugate is_integer to_bytes from_bytes real imag numerator denominator as_integer_ratio "
        }
        Type::Float => " is_integer as_integer_ratio conjugate hex fromhex real imag ",
        Type::Complex => " conjugate real imag ",
        Type::Str => " capitalize casefold center count encode endswith expandtabs find format format_map index isalnum isalpha \
            isascii isdecimal isdigit isidentifier islower isnumeric isprintable isspace istitle isupper join ljust lower lstrip \
            maketrans partition removeprefix removesuffix replace rfind rindex rjust rpartition rsplit rstrip split splitlines \
            startswith strip swapcase title translate upper zfill ",
        Type::Bytes => " capitalize center count decode endswith expandtabs find fromhex hex index isalnum isalpha isascii \
            isdigit islower isspace istitle isupper join ljust lower lstrip maketrans partition removeprefix removesuffix \
            replace rfind rindex rjust rpartition rsplit rstrip split splitlines startswith strip swapcase title translate \
            upper zfill ",
        Type::List(_) => " append clear copy count extend index insert pop remove reverse sort ",
        Type::Dict(..) => " clear copy fromkeys get items keys pop popitem setdefault update values ",
        Type::Set(_) => " add clear copy difference difference_update discard intersection intersection_update isdisjoint \
            issubset issuperset pop remove symmetric_difference symmetric_difference_update union update ",
        Type::Frozen(_) => " copy difference intersection isdisjoint issubset issuperset symmetric_difference union ",
        Type::Tuple(_) | Type::Row(_) => " count index ",
        Type::None => " ",
        _ => return None,
    })
}

/// Whether values of a builtin type have a method or attribute.
pub(super) fn has_member(ty: Type, name: &str) -> bool {
    members_of(ty).is_some_and(|all| all.split_whitespace().any(|member| member == name))
}

impl<'a> Analyzer<'a> {
    // ---- What is known about variables ----

    /// The types that a variable with the type `ty` can have here.
    pub(super) fn narrowed(&self, cx: &Context, name: &str, ty: Type) -> Type {
        let prefix = types_fact(cx.scoped(name));
        let known = cx.flow.as_ref().and_then(|flow| flow.iter().find_map(|entry| entry.strip_prefix(&prefix)));
        let Some(known) = known.filter(|_| ty.is_mixed()) else { return ty };
        let members = ty.members();
        let left: Vec<Type> = members.iter().copied().filter(|ty| known.split(' ').any(|k| k == key(*ty))).collect();
        if left.is_empty() || left.len() == members.len() {
            return ty;
        }
        let left = Type::one_of(left);
        if ty.can_be_none() { left.or_none() } else { left }
    }

    /// Whether a variable has a value now whose type is not known yet.
    pub(super) fn is_not_known_yet(&self, cx: &Context, name: &str) -> bool {
        let fact = types_fact(cx.scoped(name)) + NOT_KNOWN_YET;
        !self.strict && cx.flow.as_ref().is_some_and(|flow| flow.contains(&fact))
    }

    /// Remembers the types of the value that a variable has now.
    pub(super) fn note_types(&self, cx: &mut Context, name: &str, ty: Type) {
        let name = cx.scoped(name).to_string();
        let Some(flow) = &mut cx.flow else { return };
        let prefix = types_fact(&name);
        flow.retain(|entry| !entry.starts_with(&prefix));
        // A later round finds out what it is. Until then, the types that the
        // variable has elsewhere say nothing.
        flow.insert(if ty == Type::Unknown { prefix + NOT_KNOWN_YET } else { Self::fact_of(&name, &ty.members()) });
    }

    fn fact_of(name: &str, types: &[Type]) -> String {
        let keys: Vec<String> = types.iter().map(|ty| key(*ty)).collect();
        format!("{}{}", types_fact(name), keys.join(" "))
    }

    /// That a variable has a value of this type now.
    pub(super) fn fact_of_value(&self, name: &str, ty: Type) -> String {
        Self::fact_of(name, &ty.members())
    }

    /// What the outcome of `isinstance` says about a variable.
    pub(super) fn type_facts(&self, cx: &Context, value: &Expr, types: &[Type], outcome: bool) -> Vec<String> {
        let mut inner = value;
        while let ExprKind::Cast { value, .. } | ExprKind::Unwrap { value, .. } = &inner.kind {
            inner = value;
        }
        let (ExprKind::Load { var: VarRef::Local(index), .. } | ExprKind::Keep { var: VarRef::Local(index), .. }) = &inner.kind else {
            return Vec::new();
        };
        let local = &self.instances[cx.instance].locals[*index];
        if local.cell {
            return Vec::new();
        }
        let is = |ty: &Type| types.iter().any(|wanted| wanted.is_like(*ty));
        let left: Vec<Type> = value.ty.members().into_iter().filter(|ty| is(ty) == outcome).collect();
        let mut facts = vec![Self::fact_of(&local.name, &left)];
        if outcome {
            facts.push(format!("{}?", local.name));
        }
        facts
    }

    // ---- One operation for several types ----

    /// A hidden variable of the function that is being typed.
    pub(super) fn hidden(&mut self, instance: usize, name: String, ty: Type) -> VarRef {
        let locals = &mut self.instances[instance].locals;
        let at = locals.iter().position(|local| local.name == name).unwrap_or_else(|| {
            locals.push(Variable { name, ty, needs_flag: false, cell: false });
            locals.len() - 1
        });
        // What is known about the contents stays from round to round.
        locals[at].ty = locals[at].ty.merge(ty).unwrap_or(ty);
        VarRef::Local(at)
    }

    /// Keeps operands in variables, unless that would be pointless, so that
    /// several expressions can use them.
    pub(super) fn keep(&mut self, instance: usize, values: Vec<Expr>, pos: Pos) -> (Vec<(VarRef, Expr)>, Vec<Expr>) {
        let is_cell = |e: &Expr| {
            let mut inner = e;
            while let ExprKind::Cast { value, .. } | ExprKind::Unwrap { value, .. } = &inner.kind {
                inner = value;
            }
            matches!(inner.kind, ExprKind::Load { var: VarRef::Local(index), .. } if self.instances[instance].locals[index].cell)
        };
        let simple: Vec<bool> = values.iter().map(|value| again(value).is_some() && !is_cell(value)).collect();
        let all_simple = simple.iter().all(|simple| *simple);
        let (mut kept, mut parts) = (Vec::new(), Vec::new());
        for (i, (value, simple)) in values.into_iter().zip(simple).enumerate() {
            let is_variable = !matches!(value.kind, ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::None);
            if simple && (all_simple || !is_variable) {
                parts.push(value);
                continue;
            }
            // The same place can be typed for different types.
            let name = format!("operand{i}@{}:{}:{}", pos.line, pos.col, value.ty);
            let var = self.hidden(instance, name.clone(), value.ty);
            let VarRef::Local(at) = var else { unreachable!("made above") };
            let ty = self.instances[instance].locals[at].ty;
            parts.push(Expr { kind: ExprKind::Load { var, name, checked: false }, ty, pos: value.pos });
            kept.push((var, value));
        }
        (kept, parts)
    }

    /// Types an operation for each type that its operands can have.
    pub(super) fn split(
        &mut self,
        instance: usize,
        values: Vec<Expr>,
        pos: Pos,
        failure: Failure,
        build: &mut dyn FnMut(&mut Self, Vec<Expr>) -> Result<Expr>,
    ) -> Result<Split> {
        let (operands, parts) = self.keep(instance, values, pos);
        let mut first = None;
        let arms = self.arms(&parts, Vec::new(), pos, failure, build, &mut first)?;
        fn works(arms: &Arms) -> bool {
            match arms {
                Arms::Branch(_, a, b) => works(a) || works(b),
                arms => matches!(arms, Arms::Value(_)),
            }
        }
        match first {
            Some(error) if !works(&arms) => Err(error),
            _ => Ok(Split { operands, arms }),
        }
    }

    fn arms(
        &mut self,
        parts: &[Expr],
        chosen: Vec<Type>,
        pos: Pos,
        failure: Failure,
        build: &mut dyn FnMut(&mut Self, Vec<Expr>) -> Result<Expr>,
        first: &mut Option<CompileError>,
    ) -> Result<Arms> {
        let same = |part: &Expr| again(part).expect("kept in a variable, or simple");
        let Some(part) = parts.get(chosen.len()) else {
            let as_type = |(part, ty): (&Expr, &Type)| match ty {
                Type::None => Expr { kind: ExprKind::None, ty: Type::None, pos: part.pos },
                ty if !part.ty.is_mixed() => Expr { ty: *ty, ..same(part) },
                ty => Expr { kind: ExprKind::Cast { value: Box::new(same(part)), message: None }, ty: *ty, pos: part.pos },
            };
            let values = parts.iter().zip(&chosen).map(as_type).collect();
            return match build(self, values) {
                Ok(value) => Ok(Arms::Value(value)),
                Err(error) => match failure(&chosen, &error) {
                    Some(message) => {
                        first.get_or_insert(error);
                        Ok(Arms::Fail(message, pos))
                    }
                    None => Err(error),
                },
            };
        };
        if !part.ty.is_mixed() {
            return self.arms(parts, [&chosen[..], &[part.ty]].concat(), pos, failure, build, first);
        }
        let mut types = part.ty.members();
        if part.ty.can_be_none() {
            types.insert(0, Type::None);
        }
        let mut arms = Vec::new();
        for ty in types.into_iter().rev() {
            arms.push((ty, self.arms(parts, [&chosen[..], &[ty]].concat(), pos, failure, build, first)?));
        }
        // The types that lead to errors are asked for last. None has to be the first,
        // because the others are only told apart for values that exist.
        arms.sort_by_key(|(ty, arm)| if *ty == Type::None { 2 } else { !matches!(arm, Arms::Fail(..)) as u8 });
        let mut arms = arms.into_iter();
        let (_, mut result) = arms.next().expect("there are several types");
        for (ty, arm) in arms {
            let value = Box::new(same(part));
            let kind = if ty == Type::None {
                let right = Box::new(Expr { kind: ExprKind::None, ty: Type::None, pos });
                ExprKind::Is { left: value, right, negated: false }
            } else {
                ExprKind::IsType { value, types: vec![ty] }
            };
            result = Arms::Branch(Expr { kind, ty: Type::Bool, pos }, Box::new(arm), Box::new(result));
        }
        Ok(result)
    }

    /// Makes one expression of an operation that was typed for several types.
    pub(super) fn unsplit(&mut self, cx: &Context, mut split: Split) -> Result<Expr> {
        let mut ty = Type::Unknown;
        common(&split.arms, &mut ty)?;
        let result = self.choose(cx, split.arms, ty);
        for (var, value) in &mut split.operands {
            let ty = self.variable(cx, *var).ty;
            self.refine(cx, value, ty);
        }
        Ok(Self::with_operands(split.operands, result))
    }

    pub(super) fn with_operands(operands: Vec<(VarRef, Expr)>, body: Expr) -> Expr {
        operands.into_iter().rev().fold(body, |body, (var, value)| {
            let (ty, pos) = (body.ty, body.pos);
            Expr { kind: ExprKind::Let { var, value: Box::new(value), body: Box::new(body) }, ty, pos }
        })
    }

    fn choose(&mut self, cx: &Context, arms: Arms, ty: Type) -> Expr {
        match arms {
            Arms::Value(mut value) => {
                self.refine(cx, &mut value, ty);
                value
            }
            Arms::Fail(message, pos) => Expr { kind: ExprKind::Fail(message), ty, pos },
            Arms::Branch(condition, a, b) => {
                let pos = condition.pos;
                let (then_value, else_value) = (Box::new(self.choose(cx, *a, ty)), Box::new(self.choose(cx, *b, ty)));
                Expr { kind: ExprKind::Conditional { condition: Box::new(condition), then_value, else_value }, ty, pos }
            }
        }
    }

    /// Evaluates both operands of something that is false for their types.
    pub(super) fn never(&mut self, instance: usize, values: Vec<Expr>, result: ExprKind, ty: Type, pos: Pos) -> Expr {
        let mut operands = Vec::new();
        for (i, value) in values.into_iter().enumerate().filter(|(_, value)| again(value).is_none()) {
            let var = self.hidden(instance, format!("unused{i}@{}:{}:{}", pos.line, pos.col, value.ty), value.ty);
            operands.push((var, value));
        }
        Self::with_operands(operands, Expr { kind: result, ty, pos })
    }

    /// Gives a list that the runtime makes, such as the parts of a string, items
    /// of several types: they are copied to another list. Returns false for any
    /// other expression.
    pub(super) fn widen(&mut self, cx: &Context, expr: &mut Expr, ty: Type) -> bool {
        let (Type::List(old), Type::List(new)) = (expr.ty, ty) else { return false };
        // The runtime makes a list of plain integers of bytes, whatever is wanted.
        let is_bytes = matches!(expr.kind, ExprKind::Method { method: Method::BytesItems, .. });
        if *old == Type::Unknown || old.has_mixed() || !(new.is_mixed() || is_bytes) {
            return false;
        }
        let is_new = match &expr.kind {
            ExprKind::Method { method, .. } => !matches!(
                method,
                Method::DictGet | Method::DictPop | Method::DictPopOr | Method::DictSetDefault
                    | Method::ListExtreme | Method::ListExtremeBy | Method::TupleIndex | Method::SetPop
            ),
            ExprKind::Builtin { .. } | ExprKind::Native { .. } => true,
            _ => false,
        };
        if !is_new {
            return false;
        }
        let pos = expr.pos;
        let name = format!("part@{}:{}:{old}", pos.line, pos.col);
        let var = self.hidden(cx.instance, name.clone(), *old);
        let list = std::mem::replace(expr, Expr { kind: ExprKind::None, ty, pos });
        let element = Box::new(Expr { kind: ExprKind::Load { var, name, checked: false }, ty: *old, pos });
        let clause = Clause { pattern: Pattern::Var(var), iterable: Iterable::Sequence(list), conditions: Vec::new() };
        expr.kind = ExprKind::Comprehension { element, value: None, clauses: vec![clause] };
        true
    }

    /// Leaves only those types of a value that a use allows, if there are any.
    /// `message` is the error for all others, in which `{}` is their name.
    pub(super) fn only(&self, value: &mut Expr, allowed: impl Fn(Type) -> bool, message: impl Display) {
        if !value.ty.is_mixed() {
            return;
        }
        let left: Vec<Type> = value.ty.members().into_iter().filter(|ty| allowed(*ty)).collect();
        if left.is_empty() || (left.len() == value.ty.members().len() && !value.ty.can_be_none()) {
            return;
        }
        let ty = Type::one_of(left);
        let pos = value.pos;
        let inside = std::mem::replace(value, Expr { kind: ExprKind::None, ty, pos });
        value.kind = ExprKind::Cast { value: Box::new(inside), message: Some(message.to_string()) };
    }

    /// Like [`Self::only`] for the integers. What is left has one type.
    pub(super) fn only_int(&mut self, cx: &Context, value: &mut Expr, message: &str) -> Result<()> {
        let is_int = |ty: Type| matches!(ty, Type::Int | Type::Big | Type::Bool);
        self.only(value, is_int, message);
        self.convert_all(cx, value, is_int, if value.ty.members().contains(&Type::Big) { Type::Big } else { Type::Int })
    }

    /// Like [`Self::only_int`] for all real numbers, as a float.
    pub(super) fn only_float(&mut self, cx: &Context, value: &mut Expr, message: &str) -> Result<()> {
        self.only(value, Type::is_numeric, message);
        self.convert_all(cx, value, Type::is_numeric, Type::Float)
    }

    /// Converts all types that a value can have to the same type of number.
    fn convert_all(&mut self, cx: &Context, value: &mut Expr, is: fn(Type) -> bool, to: Type) -> Result<()> {
        if !value.ty.is_mixed() || value.ty.can_be_none() || !value.ty.members().into_iter().all(is) {
            return Ok(());
        }
        let builtin = match to {
            Type::Big => Builtin::Big,
            Type::Float => Builtin::Float,
            _ => Builtin::Int,
        };
        let pos = value.pos;
        let inside = std::mem::replace(value, Expr { kind: ExprKind::None, ty: Type::None, pos });
        let convert = &mut |_: &mut Self, mut values: Vec<Expr>| Ok(bigint::wrap(builtin, values.remove(0), to));
        let split = self.split(cx.instance, vec![inside], pos, &|_, _| None, convert)?;
        *value = self.unsplit(cx, split)?;
        Ok(())
    }

    // ---- Operations ----

    /// The error for `left op right`.
    pub(super) fn operator_failure(op: BinaryOp, types: &[Type]) -> Option<String> {
        match (types[0], op, types[1]) {
            // Python can do these, but the compiler cannot.
            (Type::Dict(..), BinaryOp::BitOr, Type::Dict(..)) => return None,
            _ => {}
        }
        let name = |ty: Type| ty.python_name();
        Some(optional::operand_error(op, false, &name(types[0]), &name(types[1])))
    }

    /// The error for a method or attribute that a type does not have.
    fn attribute_failure(&self, ty: Type, name: &str) -> Option<String> {
        let exists = match ty {
            Type::Class(class) => {
                let known = |name| self.has_field(class, name) || self.has_attribute(class, name) || self.has_method(class, name);
                known(name) || known("__getattr__")
            }
            Type::Function(_) => name.starts_with("__"),
            ty => members_of(ty).map_or(true, |all| name.starts_with("__") || all.contains(&format!(" {name} "))),
        };
        (!exists).then(|| format!("AttributeError: '{}' object has no attribute '{name}'", ty.python_name()))
    }

    /// Types `object.name`.
    pub(super) fn mixed_attribute(&mut self, cx: &mut Context, object: Expr, name: &str, pos: Pos) -> Result<Expr> {
        let failures = self.failures(object.ty, |s, ty| s.attribute_failure(ty, name));
        let split = self.split(cx.instance, vec![object], pos, &|types, _| failures(types[0]), &mut |s, mut values| {
            s.attribute_of(cx, values.remove(0), name, pos)
        })?;
        self.unsplit(cx, split)
    }

    /// Works out the errors for all types that a value can have.
    fn failures(&self, ty: Type, of: impl Fn(&Self, Type) -> Option<String>) -> impl Fn(Type) -> Option<String> {
        let all: Vec<(Type, Option<String>)> =
            ty.members().into_iter().chain([Type::None]).map(|ty| (ty, of(self, ty))).collect();
        move |ty| all.iter().find(|(known, _)| *known == ty).and_then(|(_, failure)| failure.clone())
    }

    /// Types `object.name(...)`.
    pub(super) fn mixed_method(
        &mut self,
        cx: &mut Context,
        object: Expr,
        name: &str,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        let mut given = Vec::new();
        if let "pop" | "index" | "count" = name {
            for arg in args {
                given.push(self.type_of(cx, arg)?);
            }
        }
        let failures = self.failures(object.ty, |s, ty| s.attribute_failure(ty, name).or_else(|| Self::argument_failure(ty, name, &given)));
        // The keys of a dict in JSON are always texts. If those of another one in `object`
        // are not, the two have no common view, and the items go to a list.
        let has_json = object.ty.members().iter().any(|ty| matches!(ty, Type::Dict(_, value) if value.some() == Type::Json));
        let has_json = has_json && matches!(name, "keys" | "values" | "items") && args.is_empty();
        let mut split = self.split(cx.instance, vec![object], pos, &|types, _| failures(types[0]), &mut |s, mut values| {
            s.method_on(cx, Box::new(values.remove(0)), name, args, keywords, pos)
        })?;
        let mut views = Vec::new();
        if has_json {
            split.arms.views(&mut views);
        }
        let is_known = |ty: &Type| matches!(ty, Type::View(_, key, value) if **key != Type::Unknown && **value != Type::Unknown);
        if !views.iter().all(|ty| *ty == views[0]) && views.iter().all(is_known) {
            split.arms = self.collected(cx, split.arms)?;
        }
        self.unsplit(cx, split)
    }

    /// The results with lists in place of views.
    fn collected(&mut self, cx: &mut Context, arms: Arms) -> Result<Arms> {
        Ok(match arms {
            Arms::Branch(condition, a, b) => Arms::Branch(condition, Box::new(self.collected(cx, *a)?), Box::new(self.collected(cx, *b)?)),
            Arms::Value(value) => Arms::Value(self.collect(cx, value)?),
            fail => fail,
        })
    }

    /// The error for a method that several types have, but with other parameters.
    fn argument_failure(ty: Type, name: &str, given: &[Type]) -> Option<String> {
        let first = given.first().map(|ty| ty.members());
        let lacks = |test: fn(&Type) -> bool| first.as_ref().is_some_and(|all| !all.iter().any(test));
        let shown = given.first().map(|ty| ty.python_name()).unwrap_or_default();
        let message = match (ty, name) {
            (Type::Dict(..), "pop") if given.is_empty() => "pop expected at least 1 argument, got 0".into(),
            (Type::List(_), "pop") if given.len() > 1 => format!("pop expected at most 1 argument, got {}", given.len()),
            (Type::List(_), "pop") if lacks(|ty| matches!(ty, Type::Int | Type::Big | Type::Bool)) => {
                format!("'{shown}' object cannot be interpreted as an integer")
            }
            (Type::Str, "index" | "count") if lacks(|ty| *ty == Type::Str) => format!("{name}() argument 1 must be str, not {shown}"),
            _ => return None,
        };
        Some(format!("TypeError: {message}"))
    }

    /// Types `value is True`, where only one of the two is known to be a bool.
    pub(super) fn mixed_is_bool(&mut self, cx: &Context, left: Expr, right: Expr, negated: bool, pos: Pos) -> Result<Expr> {
        let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
        let split = self.split(cx.instance, vec![left, right], pos, &|_, _| None, &mut |_, mut values| {
            let right = values.pop().expect("there are two");
            let left = values.remove(0);
            if left.ty != Type::Bool || right.ty != Type::Bool {
                return Ok(boolean(ExprKind::Bool(negated)));
            }
            let op = if negated { ast::CompareOp::Ne } else { ast::CompareOp::Eq };
            Ok(boolean(ExprKind::Compare { first: Box::new(left), rest: vec![(op, right)] }))
        })?;
        self.unsplit(cx, split)
    }

    /// Types `left is right`, where at least one of them can have several types. Numbers and
    /// texts have no identity here.
    pub(super) fn mixed_is(&mut self, cx: &Context, left: Expr, right: Expr, negated: bool, pos: Pos) -> Result<Expr> {
        let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
        let has_identity = |ty: Type| matches!(ty, Type::Class(_) | Type::Function(_) | Type::List(_) | Type::Dict(..) | Type::Set(_) | Type::Iterator(_) | Type::Task(_));
        let (a, b) = (left.ty, right.ty);
        if !a.members().iter().any(|a| has_identity(*a) && b.members().iter().any(|b| a.is_like(*b))) {
            return err(pos, format!("use == to compare {a} with {b}"));
        }
        let split = self.split(cx.instance, vec![left, right], pos, &|_, _| None, &mut |_, mut values| {
            let right = values.pop().expect("there are two");
            let left = values.remove(0);
            let (a, b) = (left.ty, right.ty);
            let is_none = a.can_be_none() && b.can_be_none();
            if has_identity(a) && has_identity(b) && a.is_like(b) || is_none {
                return Ok(boolean(ExprKind::Is { left: Box::new(left), right: Box::new(right), negated }));
            }
            if !a.is_like(b) {
                return Ok(boolean(ExprKind::Bool(negated)));
            }
            let message = format!("NotImplementedError: natrix cannot tell whether two values of type {} are the same object; use ==", a.python_name());
            Ok(boolean(ExprKind::Fail(message)))
        })?;
        self.unsplit(cx, split)
    }

    /// Types `base[index]`.
    pub(super) fn mixed_index(&mut self, cx: &mut Context, base: Expr, index: &ast::Expr, pos: Pos) -> Result<Expr> {
        let by = self.type_of(cx, index)?;
        let failures = self.failures(base.ty, |s, ty| s.subscript_failure(ty, by, index));
        let split = self.split(cx.instance, vec![base], pos, &|types, _| failures(types[0]), &mut |s, mut values| {
            let base = values.remove(0);
            match base.ty {
                Type::Dict(key, _) if key.is_unlike(by) => err(pos, format!("the keys of this dict are {key}, not {by}")),
                _ => s.index_of(cx, base, index, pos),
            }
        })?;
        self.unsplit(cx, split)
    }

    /// The type of an expression that is typed again later.
    pub(super) fn type_of(&mut self, cx: &mut Context, expr: &ast::Expr) -> Result<Type> {
        let flow = cx.flow.clone();
        let ty = self.expr(cx, expr)?.ty;
        cx.flow = flow;
        Ok(ty)
    }

    /// The error for `x[index]`, where the index has the type `by`.
    fn subscript_failure(&self, ty: Type, by: Type, index: &ast::Expr) -> Option<String> {
        let name = ty.python_name();
        let integer = by.members().iter().any(|ty| matches!(ty, Type::Int | Type::Big | Type::Bool));
        match ty {
            Type::List(_) | Type::Tuple(_) | Type::Row(_) if !integer => {
                Some(format!("TypeError: {name} indices must be integers or slices, not {}", by.python_name()))
            }
            // The number is too large for this one.
            Type::Tuple(_) => Some("IndexError: tuple index out of range".into()),
            Type::Str if !integer => Some(format!("TypeError: string indices must be integers, not '{}'", by.python_name())),
            Type::Dict(key, _) if key.is_unlike(by) => Some(match &index.kind {
                ast::ExprKind::Integer(n) => format!("KeyError: {n}"),
                ast::ExprKind::Str(text) => format!("KeyError: '{text}'"),
                _ => "KeyError: this key".into(),
            }),
            Type::List(_) | Type::Row(_) | Type::Dict(..) | Type::Str | Type::Bytes => None,
            Type::Class(class) if self.has_method(class, "__getitem__") => None,
            _ => Some(format!("TypeError: '{name}' object is not subscriptable")),
        }
    }

    /// Types `base[lower:upper:step]`.
    pub(super) fn mixed_slice(&mut self, cx: &mut Context, base: Expr, bounds: [&Option<Box<ast::Expr>>; 3], pos: Pos) -> Result<Expr> {
        let shown = bounds.map(|bound| match bound.as_ref().map(|bound| &bound.kind) {
            None | Some(ast::ExprKind::None) => "None".to_string(),
            Some(ast::ExprKind::Integer(n)) => n.to_string(),
            _ => "...".into(),
        });
        let is_getter = |ty: &Type| matches!(ty, Type::Class(class) if self.has_method(*class, "__getitem__"));
        let getters: Vec<Type> = base.ty.members().into_iter().filter(is_getter).collect();
        let failure = |types: &[Type], _: &CompileError| match types[0] {
            Type::List(_) | Type::Tuple(_) | Type::Row(_) | Type::Str | Type::Bytes => None,
            ty if getters.contains(&ty) => None,
            Type::Dict(..) => Some(format!("KeyError: slice({})", shown.join(", "))),
            ty => Some(format!("TypeError: '{}' object is not subscriptable", ty.python_name())),
        };
        let split = self.split(cx.instance, vec![base], pos, &failure, &mut |s, mut values| {
            s.slice_of(cx, values.remove(0), bounds, pos)
        })?;
        self.unsplit(cx, split)
    }

    /// Types a unary operator, for which `build` types a value of one type.
    pub(super) fn mixed_unary(
        &mut self,
        cx: &mut Context,
        value: Expr,
        op: UnaryOp,
        symbol: &str,
        pos: Pos,
    ) -> Result<Expr> {
        let failure = |types: &[Type], _: &CompileError| {
            Some(format!("TypeError: bad operand type for unary {symbol}: '{}'", types[0].python_name()))
        };
        let split = self.split(cx.instance, vec![value], pos, &failure, &mut |s, mut values| {
            s.unary(cx, op, values.remove(0), pos)
        })?;
        self.unsplit(cx, split)
    }

    /// Types `left op right`.
    pub(super) fn mixed_binary(&mut self, cx: &Context, left: Expr, op: BinaryOp, right: Expr, pos: Pos) -> Result<Expr> {
        let failure = |types: &[Type], _: &CompileError| Self::operator_failure(op, types);
        let split = self.split(cx.instance, vec![left, right], pos, &failure, &mut |s, mut values| {
            let right = values.pop().expect("there are two");
            s.binary(cx, values.remove(0), op, right, pos)
        })?;
        self.unsplit(cx, split)
    }

    /// Whether `a == b` can compare an object that defines `__eq__` with a value
    /// that is not an object.
    pub(super) fn asks_objects(&self, a: Type, b: Type) -> bool {
        let defines = |ty: Type| ty.members().iter().any(|ty| matches!(ty, Type::Class(class) if self.has_method(*class, "__eq__")));
        let other = |ty: Type| ty.members().iter().any(|ty| !matches!(ty, Type::Class(_) | Type::Unknown | Type::None));
        let unrelated = || {
            let classes = |ty: Type| ty.members().into_iter().filter_map(|ty| if let Type::Class(class) = ty { Some(class.0.group) } else { None });
            (a.is_mixed() || b.is_mixed()) && classes(a).any(|a| classes(b).any(|b| a != b))
        };
        (defines(a) && other(b)) || (defines(b) && other(a)) || (defines(a) || defines(b)) && unrelated()
    }

    /// Whether the types say that values are different, without asking any method.
    pub(super) fn never_equal(&self, a: Type, b: Type) -> bool {
        let alone = |ty: Type, other: Type| {
            let Type::Class(class) = ty else { return false };
            let is_builtin = !other.is_mixed() && !matches!(other, Type::Class(_) | Type::None | Type::Unknown | Type::Optional(_));
            // A named tuple is equal to other tuples.
            let asks = if self.has_plain_equality(class) { other.is_tuple() } else { self.has_method(class, "__eq__") };
            is_builtin && !asks && class.0.value.is_none()
        };
        a.is_unlike(b) || a.is_other_kind(b) || alone(a, b) || alone(b, a)
    }

    /// Types `left == right` or `left != right` for those.
    pub(super) fn equality(&mut self, cx: &Context, left: Expr, op: ast::CompareOp, right: Expr, pos: Pos) -> Result<Expr> {
        let boolean = |kind| Expr { kind, ty: Type::Bool, pos };
        let differs = op == ast::CompareOp::Ne;
        let split = self.split(cx.instance, vec![left, right], pos, &|_, _| None, &mut |s, mut values| {
            let right = values.pop().expect("there are two");
            let left = values.remove(0);
            let ask = |ty| matches!(ty, Type::Class(class) if s.has_method(class, "__eq__"));
            let is_row = |ty| matches!(ty, Type::Class(class) if s.has_plain_equality(class));
            let (object, other) = match (left.ty, right.ty) {
                (a, b) if s.never_equal(a, b) => return Ok(boolean(ExprKind::Bool(differs))),
                (a, b) if is_row(a) && b.is_tuple() || is_row(b) && a.is_tuple() => {
                    let (row, other) = if is_row(a) { (left, right) } else { (right, left) };
                    let row = Box::new(s.tuple_in(cx, row)?);
                    return Ok(boolean(ExprKind::Compare { first: row, rest: vec![(op, other)] }));
                }
                (Type::Class(a), Type::Class(b)) if a.0.group != b.0.group && (ask(left.ty) || ask(right.ty)) => {
                    return s.equals_other(cx, left, op, right, pos);
                }
                (Type::Class(_), Type::Class(_)) | (Type::None, _) | (_, Type::None) => {
                    return Ok(boolean(ExprKind::Compare { first: Box::new(left), rest: vec![(op, right)] }));
                }
                (a, _) if ask(a) => (left, right),
                (_, b) if ask(b) => (right, left),
                _ => return Ok(boolean(ExprKind::Compare { first: Box::new(left), rest: vec![(op, right)] })),
            };
            // The object could be None.
            let itself = Box::new(again(&object).expect("kept in a variable, or simple"));
            let none = Box::new(Expr { kind: ExprKind::None, ty: Type::None, pos });
            let is_there = boolean(ExprKind::Is { left: itself, right: none, negated: true });
            let unequal = |_: &mut Self, _: Expr, _: Vec<Expr>, _: Type| Ok(boolean(ExprKind::Bool(false)));
            let result = if s.uses_not_implemented {
                s.with_fallback(cx, object, "__eq__", vec![other], pos, unequal)?
            } else {
                s.invoke(cx, object, "__eq__", Given::plain(vec![other]), 0, pos)?
            };
            let equal = boolean(ExprKind::Truthy(Box::new(result)));
            let equal = boolean(ExprKind::And(Box::new(is_there), Box::new(equal)));
            Ok(if differs { boolean(ExprKind::Not(Box::new(equal))) } else { equal })
        })?;
        self.unsplit(cx, split)
    }

    /// Types `item in container`.
    pub(super) fn mixed_contains(&mut self, cx: &Context, item: Expr, container: Expr, negated: bool, pos: Pos) -> Result<Expr> {
        let failure = |types: &[Type], _: &CompileError| match (types[0], types[1]) {
            (item @ (Type::List(_) | Type::Dict(..)), Type::Dict(..) | Type::Set(_) | Type::Frozen(_)) | (item @ Type::Set(_), Type::Dict(..)) => {
                Some(format!("TypeError: unhashable type: '{}'", item.python_name()))
            }
            (_, Type::List(_) | Type::Dict(..) | Type::Set(_) | Type::Frozen(_) | Type::Tuple(_) | Type::Row(_) | Type::Class(_) | Type::Iterator(_)) => None,
            (item, Type::Str) => {
                Some(format!("TypeError: 'in <string>' requires string as left operand, not {}", item.python_name()))
            }
            (item, Type::Bytes) => Some(format!("TypeError: a bytes-like object is required, not '{}'", item.python_name())),
            (_, ty) => Some(format!("TypeError: argument of type '{}' is not iterable", ty.python_name())),
        };
        let split = self.split(cx.instance, vec![item, container], pos, &failure, &mut |s, mut values| {
            let container = values.pop().expect("there are two");
            let container = if container.ty.is_tuple() { s.tuple_to_list(cx, container)? } else { container };
            s.contains(cx, values.remove(0), container, negated, pos)
        })?;
        self.unsplit(cx, split)
    }

    /// Types a call of a builtin function whose arguments can have several types.
    pub(super) fn mixed_builtin(
        &mut self,
        cx: &mut Context,
        name: &str,
        args: &[ast::Expr],
        typed: Vec<Expr>,
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        let failure = |types: &[Type], _: &CompileError| {
            let bad = types[0].python_name();
            let is_number = types[0].is_numeric();
            let message = match name {
                "len" if !matches!(types[0], Type::Class(_)) => format!("object of type '{bad}' has no len()"),
                "abs" if !is_number => format!("bad operand type for abs(): '{bad}'"),
                "int" if !is_number => {
                    format!("int() argument must be a string, a bytes-like object or a real number, not '{bad}'")
                }
                "float" if !is_number => format!("float() argument must be a string or a real number, not '{bad}'"),
                "round" if !is_number => format!("type {bad} doesn't define __round__ method"),
                "ord" => format!("ord() expected string of length 1, but {bad} found"),
                "chr" | "hex" | "oct" | "bin" => format!("'{bad}' object cannot be interpreted as an integer"),
                "divmod" => format!("unsupported operand type(s) for divmod(): '{bad}' and '{}'", types.get(1)?.python_name()),
                "pow" if types.len() == 2 => return Self::operator_failure(BinaryOp::Pow, types),
                _ => return None,
            };
            Some(format!("TypeError: {message}"))
        };
        let split = self.split(cx.instance, typed, pos, &failure, &mut |s, values| {
            s.builtin(cx, name, args, values, keywords, pos)
        })?;
        self.unsplit(cx, split)
    }

    /// Uses one value several times: `build` gets expressions for it and the
    /// others, all of which are evaluated once, before what it returns.
    pub(super) fn shared(
        &mut self,
        cx: &Context,
        values: Vec<Expr>,
        pos: Pos,
        build: impl FnOnce(&mut Self, Expr, Vec<Expr>) -> Result<Vec<Expr>>,
    ) -> Result<Expr> {
        let (mut operands, mut parts) = self.keep(cx.instance, values, pos);
        let first = parts.remove(0);
        let mut steps = build(self, first, parts)?;
        let last = steps.pop().expect("there is at least one");
        for (var, value) in &mut operands {
            let ty = self.variable(cx, *var).ty;
            self.refine(cx, value, ty);
        }
        operands.extend(steps.into_iter().enumerate().map(|(i, step)| {
            let name = format!("step{i}@{}:{}", pos.line, pos.col);
            (self.hidden(cx.instance, name, step.ty), step)
        }));
        Ok(Self::with_operands(operands, last))
    }

    /// The items of a value as a list. Of a dict, these are the keys.
    pub(super) fn mixed_items(&mut self, cx: &Context, value: Expr, problem: &str) -> Result<Expr> {
        let pos = value.pos;
        // Objects that nothing can iterate over are an error when the program runs, like numbers.
        let unable: Vec<Type> = value.ty.members().into_iter().filter(|ty| {
            matches!(ty, Type::Class(class) if !self.has_method(*class, "__iter__") && !self.has_method(*class, "__getitem__"))
        }).collect();
        let failure = move |types: &[Type], _: &CompileError| match types[0] {
            ty @ Type::Class(_) if unable.contains(&ty) => Some(format!("TypeError: {}", problem.replace("{}", &ty.python_name()))),
            Type::Class(_) | Type::Iterator(_) | Type::View(..) => None,
            ty => Some(format!("TypeError: {}", problem.replace("{}", &ty.python_name()))),
        };
        let split = self.split(cx.instance, vec![value], pos, &failure, &mut |s, mut values| {
            let value = values.remove(0);
            let (method, ty) = match value.ty {
                Type::List(_) => return Ok(value),
                Type::Tuple(_) | Type::Row(_) => return s.tuple_to_list(cx, value),
                Type::Dict(key, _) => (Method::DictKeys, key.list()),
                Type::Set(item) | Type::Frozen(item) => (Method::SetItems, item.list()),
                Type::Str => (Method::StrChars, Type::Str.list()),
                Type::Bytes => (Method::BytesItems, Type::Int.list()),
                // Only objects with a length surely have an end.
                Type::Class(class) if s.has_method(class, "__iter__") && s.has_method(class, "__len__") => {
                    return s.call_directly(cx, &format!("_listed{MODULE_MARK}_builtins"), None, Some(Given::plain(vec![value])), pos);
                }
                Type::Class(_) | Type::Iterator(_) | Type::View(..) => {
                    return err(pos, format!("cannot iterate over a value that is sometimes {}", value.ty));
                }
                ty => return err(pos, format!("cannot iterate over {ty}")),
            };
            Ok(Expr { kind: ExprKind::Method { method, object: Box::new(value), args: Vec::new() }, ty, pos })
        })?;
        self.unsplit(cx, split)
    }

    /// Types `isinstance(value, (classes, types))` for a mixed value.
    pub(super) fn mixed_is_instance(&mut self, cx: &Context, value: Expr, classes: Vec<usize>, is: impl Fn(Type) -> bool, pos: Pos) -> Result<Expr> {
        let family = |s: &Self, class: Class| s.family(class).into_iter().map(|class| class.0.id).collect::<Vec<_>>();
        let (mut whole, mut partly) = (Vec::new(), false);
        for ty in value.ty.members() {
            match ty {
                Type::Class(class) if family(self, class).iter().all(|id| classes.contains(id)) => whole.push(ty),
                Type::Class(class) => partly |= family(self, class).iter().any(|id| classes.contains(id)),
                ty if is(ty) => whole.push(ty),
                _ => {}
            }
        }
        if !partly {
            let kind = ExprKind::IsType { value: Box::new(value), types: whole };
            return Ok(Expr { kind, ty: Type::Bool, pos });
        }
        let split = self.split(cx.instance, vec![value], pos, &|_, _| None, &mut |_, mut values| {
            let object = Box::new(values.remove(0));
            let otherwise = is(object.ty);
            let kind = ExprKind::IsInstance { object, classes: classes.clone(), otherwise };
            Ok(Expr { kind, ty: Type::Bool, pos })
        })?;
        self.unsplit(cx, split)
    }

    /// Types a format with something after the colon.
    pub(super) fn mixed_format(&mut self, cx: &Context, value: Expr, spec: Expr, pos: Pos) -> Result<Expr> {
        let failure = |types: &[Type], _: &CompileError| {
            let name = types[0].python_name();
            (!matches!(types[0], Type::Class(_))).then(|| format!("TypeError: unsupported format string passed to {name}.__format__"))
        };
        let split = self.split(cx.instance, vec![value, spec], pos, &failure, &mut |s, mut values| {
            let spec = values.pop().expect("there are two");
            s.format_value(cx, values.remove(0), spec)
        })?;
        self.unsplit(cx, split)
    }

    /// Types `sum` of a list whose items have several types.
    pub(super) fn mixed_sum(&self, list: Expr, pos: Pos) -> Result<Expr> {
        let items = list.ty.item().members();
        if !items.iter().any(|ty| ty.is_numeric()) && !items.contains(&Type::Complex) {
            return err(pos, format!("cannot add up {} items", list.ty.item()));
        }
        let kind = ExprKind::Method { method: Method::ListSumMixed, object: Box::new(list), args: vec![] };
        // Of nothing, the sum is an integer.
        let can_be = [Type::Big, Type::Float, Type::Complex].into_iter().filter(|ty| *ty != Type::Complex || items.contains(ty));
        let sum = Expr { kind, ty: Type::one_of(can_be.collect()), pos };
        if items.contains(&Type::Float) || items.contains(&Type::Complex) {
            return Ok(sum);
        }
        Ok(Expr { kind: ExprKind::Cast { value: Box::new(sum), message: None }, ty: Type::Big, pos })
    }

    /// A sum of floats that becomes a text at once. Without items, it is `0` and not `0.0`.
    /// Anywhere else, it stays a float, which only differs in how it is written.
    pub(super) fn shown_sum(&self, value: Expr) -> Result<Expr> {
        match value.kind {
            ExprKind::Method { method: Method::ListSumFloat, object, .. } => self.mixed_sum(*object, value.pos),
            _ => Ok(value),
        }
    }

    /// `dict.get(key, default)`, or `pop`, with a default that is not like the
    /// values of the dict.
    pub(super) fn get_or_other(&mut self, cx: &Context, pop: bool, dict: Expr, key: Expr, default: Expr, pos: Pos) -> Result<Expr> {
        let (operands, parts) = self.keep(cx.instance, vec![dict, key, default], pos);
        let part = |i: usize| Box::new(again(&parts[i]).expect("kept in a variable, or simple"));
        let condition = ExprKind::Contains { item: part(1), container: part(0), negated: false };
        let condition = Box::new(Expr { kind: condition, ty: Type::Bool, pos });
        let kind = if pop {
            ExprKind::Method { method: Method::DictPop, object: part(0), args: vec![*part(1)] }
        } else {
            ExprKind::Index { base: part(0), index: part(1) }
        };
        let mut then_value = Box::new(Expr { kind, ty: parts[0].ty.item(), pos });
        let mut else_value = part(2);
        let ty = self.same_type(cx, &mut then_value, &mut else_value, pos)?;
        let result = Expr { kind: ExprKind::Conditional { condition, then_value, else_value }, ty, pos };
        Ok(Self::with_operands(operands, result))
    }

    // ---- Statements ----

    /// Whether `op=` can change a value of a mixed type itself, instead of
    /// making a new one.
    pub(super) fn updates_in_place(&self, ty: Type, op: BinaryOp) -> bool {
        ty.is_mixed() && ty.members().iter().any(|ty| match ty {
            Type::List(_) => op == BinaryOp::Add,
            Type::Set(_) => sets::operation(op).is_some(),
            Type::Dict(..) => op == BinaryOp::BitOr,
            Type::Class(class) => self.has_method(*class, &format!("__i{}__", classes::operator_name(op))),
            _ => false,
        })
    }

    /// Types a statement that changes something in `base`, such as
    /// `base[index] = value`, once for each type of `base`. `make` gives the
    /// steps for a name that stands for it. `value` is evaluated first.
    pub(super) fn mixed_statement(
        &mut self,
        cx: &mut Context,
        base: &ast::Expr,
        value: Option<&ast::Expr>,
        failure: &dyn Fn(&Self, Type) -> Option<String>,
        make: &dyn Fn(ast::Expr, Option<ast::Expr>) -> Vec<ast::StmtKind>,
        pos: Pos,
    ) -> Result<Stmt> {
        if cx.flow.is_none() {
            // It is never reached, and nothing is known about variables there.
            let condition = Expr { kind: ExprKind::Bool(false), ty: Type::Bool, pos };
            return Ok(Stmt::If { condition, body: Vec::new(), else_body: Vec::new() });
        }
        let hidden = |what: &str| format!("{what}@{}:{}", pos.line, pos.col);
        let name = |what: &str| ast::Expr { kind: ast::ExprKind::Name(hidden(what)), pos };
        let assign = |what: &str, value: &ast::Expr| {
            ast::Stmt { kind: ast::StmtKind::Assign { name: hidden(what), annotation: None, value: value.clone() }, pos }
        };
        let mut steps = Vec::new();
        if let Some(value) = value {
            steps.push(assign("given", value));
        }
        steps.push(assign("changed", base));
        let mut body = self.block(cx, &steps)?;
        let loaded = self.load(cx, &hidden("changed"), pos)?;
        let statements = make(name("changed"), value.map(|_| name("given")));
        let statements: Vec<ast::Stmt> = statements.into_iter().map(|kind| ast::Stmt { kind, pos }).collect();
        let before = cx.flow.clone();
        let mut after = None;
        let (mut arms, mut first, mut worked) = (Vec::new(), None, false);
        for ty in loaded.ty.members() {
            // Typing it would give the dict other keys, see `refine`.
            if let (Type::Json | Type::Nested(_), Type::Dict(..), Some(message)) = (loaded.ty.some(), ty, failure(self, ty)) {
                arms.push((ty, vec![Stmt::Expr(Expr { kind: ExprKind::Fail(message), ty: Type::None, pos })]));
                continue;
            }
            cx.flow = before.clone();
            self.note(cx, &hidden("changed"), ty);
            self.trying += 1;
            let result = self.block(cx, &statements);
            self.trying -= 1;
            match result {
                Ok(done) => {
                    worked = true;
                    after = join(after, cx.flow.take());
                    arms.push((ty, done));
                }
                Err(error) => {
                    let Some(message) = failure(self, ty) else { return Err(error) };
                    first.get_or_insert(error);
                    arms.push((ty, vec![Stmt::Expr(Expr { kind: ExprKind::Fail(message), ty: Type::None, pos })]));
                }
            }
        }
        if let (Some(error), false) = (first, worked) {
            return Err(error);
        }
        cx.flow = after;
        // None is left if it is nothing else.
        let message = failure(self, Type::None).unwrap_or_else(|| "TypeError: this is None".into());
        let mut chain = vec![Stmt::Expr(Expr { kind: ExprKind::Fail(message), ty: Type::None, pos })];
        for (ty, done) in arms.into_iter().rev() {
            let value = Box::new(again(&loaded).expect("a local variable"));
            let condition = Expr { kind: ExprKind::IsType { value, types: vec![ty] }, ty: Type::Bool, pos };
            chain = vec![Stmt::If { condition, body: done, else_body: chain }];
        }
        body.extend(chain);
        let condition = Expr { kind: ExprKind::Bool(true), ty: Type::Bool, pos };
        Ok(Stmt::If { condition, body, else_body: Vec::new() })
    }

    /// The error for `x[...] = value` and `del x[...]`.
    pub(super) fn item_change_failure(&self, ty: Type, what: &str, by: Type, index: &ast::Expr) -> Option<String> {
        match ty {
            Type::Dict(key, value) if what == "assignment" && value.some() == Type::Json && key.is_unlike(by) => {
                Some(format!("TypeError: the keys of JSON values are strings, not {}", by.python_name()))
            }
            Type::Dict(key, value) if what == "assignment" && matches!(value.some(), Type::Nested(_)) && key.is_unlike(by) => {
                Some(format!("NotImplementedError: natrix knows only keys of type {key} for these dicts, not {}", by.python_name()))
            }
            Type::List(_) | Type::Dict(..) => self.subscript_failure(ty, by, index),
            Type::Class(class) if self.has_method(class, if what == "deletion" { "__delitem__" } else { "__setitem__" }) => None,
            ty => Some(format!("TypeError: '{}' object does not support item {what}", ty.python_name())),
        }
    }

    /// The error for `x.name = value`.
    pub(super) fn attribute_change_failure(&self, ty: Type, name: &str) -> Option<String> {
        match ty {
            Type::Class(_) => None,
            ty => Some(format!("AttributeError: '{}' object has no attribute '{name}'", ty.python_name())),
        }
    }
}
