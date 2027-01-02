//! Values that can be None.
//!
//! None is a null pointer where the other values are pointers. Numbers have a
//! special value for it, see [`none`](Lowering::none). List items and the like
//! look the same whether their type includes None or not, but every container
//! knows the kind of its items, which must match.

use super::*;
use crate::semantic::optional::operand_error;

/// None among ints. Such a number cannot be used where None is possible.
const NONE_INT: i64 = i64::MIN;
/// The bits of a NaN that no operation results in.
const NONE_FLOAT: u64 = 0x7ff8_6e6f_6e65_0000;
/// Bools that can be None are ints.
const NONE_BOOL: i64 = 2;

/// Whether a tuple with items of one type can stand for one with the other.
/// The runtime then sees the kinds that the tuple has.
fn fits(from: Type, to: Type) -> bool {
    match (from, to) {
        (a, b) if a == b => true,
        // What is in containers looks the same, see `agree`.
        (Type::Json | Type::Nested(_), Type::Json | Type::Nested(_)) => true,
        (Type::Mixed(_) | Type::Json | Type::Nested(_), Type::Mixed(_) | Type::Json | Type::Nested(_)) => from.members().iter().all(|a| {
            let whole = to.members().into_iter().find(|b| a.is_like(*b));
            !a.is_tuple() || whole.map_or(true, |b| fits(*a, b))
        }),
        (Type::Tuple(a), Type::Tuple(b)) => a.iter().zip(b).all(|(a, b)| fits(*a, *b)),
        (Type::Tuple(items), Type::Row(whole)) => items.iter().all(|item| fits(*item, *whole)),
        (Type::Row(a), Type::Row(b)) => *a == Type::Unknown || fits(*a, *b),
        (Type::Optional(a), Type::Optional(b)) => fits(*a, *b),
        (Type::None, Type::Optional(b)) => b.is_heap(),
        (Type::Int | Type::Bool, Type::Big) | (Type::Big, Type::Int) => false,
        (a, Type::Optional(b)) => fits(a, *b),
        (Type::Mixed(_) | Type::Json | Type::Nested(_), _) | (_, Type::Mixed(_) | Type::Json | Type::Nested(_)) => false,
        _ => true,
    }
}

/// Whether containers of one type are really containers of the other, as far as
/// None and mixed types are concerned.
fn agree(from: Type, to: Type) -> bool {
    let same = |a: Type, b: Type| {
        let unknown = a == Type::Unknown || b == Type::Unknown;
        let mixed = a.is_mixed() == b.is_mixed() || a == Type::None;
        // One type can stand for tuples with different lengths, so their items
        // must look alike.
        if let (Type::Tuple(_) | Type::Row(_), Type::Row(_)) = (a.some(), b.some()) {
            return fits(a, b) && agree(a, b);
        }
        unknown || mixed && (kind(a) == kind(b) || (a.is_heap() && b.is_heap()) || (a == Type::None && b.is_heap())) && agree(a, b)
    };
    match (from.some(), to.some()) {
        // A type can contain itself.
        (a, b) if a == b => true,
        // Who shares a container must expect the same values in it.
        (a @ (Type::Json | Type::Nested(_)), b @ (Type::Json | Type::Nested(_))) => a == b,
        (a, b) if a.is_mixed() || b.is_mixed() => {
            let others = b.members();
            a.members().iter().all(|a| others.iter().all(|b| !a.is_like(*b) || agree(*a, *b)))
        }
        (Type::List(a), Type::List(b)) | (Type::Set(a), Type::Set(b)) | (Type::Frozen(a), Type::Frozen(b)) => same(*a, *b),
        (Type::Dict(k, v), Type::Dict(l, w)) => same(*k, *l) && same(*v, *w),
        (Type::Tuple(a), Type::Tuple(b)) => a.iter().zip(b).all(|(a, b)| agree(*a, *b)),
        (Type::Tuple(items), Type::Row(whole)) => items.iter().all(|item| agree(*item, *whole)),
        // The runtime converts the items, but not what is in them.
        (Type::Row(a), Type::Row(b)) => agree(*a, *b) && (fits(*a, *b) || !a.some().is_tuple() && !a.is_mixed()),
        (a, b) => match (a.parts(), b.parts()) {
            // What nothing is known about is None.
            (Some(a), Some(b)) => a.into_iter().zip(b).all(|((a, optional), (b, _))| (optional && a == Type::None) || same(a, b)),
            _ => true,
        },
    }
}

impl<'a> Lowering<'a> {
    /// None as a value of a type.
    pub(super) fn none(&mut self, ty: Type) -> Reg {
        match ty {
            Type::Optional(Type::Int) => self.int(NONE_INT),
            Type::Optional(Type::Float) => {
                self.define(|dst| Instruction::ConstFloat { dst, value: f64::from_bits(NONE_FLOAT) })
            }
            Type::Optional(Type::Bool) => self.int(NONE_BOOL),
            ty => self.zero(machine_type(ty)),
        }
    }

    /// Whether a value of an optional type is None.
    pub(super) fn is_none(&mut self, (value, ty): Value) -> Reg {
        let (lhs, rhs) = match ty {
            Type::Optional(Type::Float) => {
                let bits = self.define(|dst| Instruction::ToItem { dst, src: value });
                (bits, self.int(NONE_FLOAT as i64))
            }
            Type::Optional(Type::Int) => (value, self.int(NONE_INT)),
            Type::Optional(Type::Bool) => (value, self.int(NONE_BOOL)),
            Type::None => return self.bool(true),
            ty if ty.is_heap() => (value, self.int(0)),
            _ => return self.bool(false),
        };
        self.define(|dst| Instruction::IntCompare { dst, op: CompareOp::Eq, lhs, rhs })
    }

    /// The value of an optional type that is not None.
    pub(super) fn inside(&mut self, (value, ty): Value) -> Value {
        let Type::Optional(inner) = ty else { return (value, ty) };
        if *inner == Type::Bool {
            return (self.define(|dst| Instruction::FromItem { dst, src: value, ty: Ty::Bool }), Type::Bool);
        }
        (value, *inner)
    }

    /// Gives one of two results, depending on whether a value is None.
    pub(super) fn if_none(
        &mut self,
        value: Value,
        ty: Type,
        none: impl FnOnce(&mut Self) -> Reg,
        some: impl FnOnce(&mut Self, Value) -> Reg,
    ) -> Reg {
        let condition = self.is_none(value);
        self.choose(condition, ty, none, |s| {
            let inside = s.inside(value);
            some(s, inside)
        })
    }

    /// Fails with a message if a value is None.
    pub(super) fn not_none(&mut self, value: Value, message: &str, pos: Pos) -> Value {
        let missing = self.is_none(value);
        self.fail_if(missing, message, pos);
        self.inside(value)
    }

    pub(super) fn fail_if(&mut self, condition: Reg, message: &str, pos: Pos) {
        let (wrong, fine) = (self.new_block(), self.new_block());
        self.branch(condition, wrong, fine);
        self.current = wrong;
        let message = self.string(message);
        let line = self.int(pos.line as i64);
        self.runtime_void(&rt::FAIL, vec![message, line]);
        self.failed();
        self.current = fine;
    }

    /// Converts an owned value to another type that can hold it. If the target
    /// excludes None, the value must be known not to be None.
    pub(super) fn convert(&mut self, value: Value, to: Type) -> Reg {
        let (reg, from) = value;
        if from == to || !self.needs_conversion(from, to) {
            return reg;
        }
        match (from, to) {
            (Type::None, _) => self.none(to),
            (Type::Optional(_), Type::Optional(_)) if from.is_mixed() != to.is_mixed() => {
                self.if_none(value, to, |s| s.none(to), |s, inside| s.convert(inside, to))
            }
            (Type::Optional(_), _) if to.is_mixed() && !from.is_mixed() => {
                let inside = self.inside(value);
                self.convert(inside, to)
            }
            _ if from.is_mixed() && to.is_mixed() => self.remix(value, to),
            _ if to.is_mixed() => self.mixed(value, to),
            _ if from.is_mixed() => {
                let result = self.unbox(value, to);
                self.release(value);
                result
            }
            (Type::Int | Type::Bool, Type::Big | Type::Optional(Type::Big)) => self.to_big(value),
            (Type::Big, Type::Int) => self.narrow(reg),
            (Type::Big, Type::Optional(Type::Int)) => {
                let inside = self.narrow(reg);
                self.convert((inside, Type::Int), to)
            }
            (Type::Optional(Type::Tuple(_) | Type::Row(_)), Type::Optional(Type::Tuple(_) | Type::Row(_))) | (Type::Optional(_), Type::Optional(Type::Big)) => {
                self.if_none(value, to, |s| s.none(to), |s, inside| s.convert(inside, to.some()))
            }
            (Type::Optional(_), to) => {
                let inside = self.inside(value);
                self.convert(inside, to)
            }
            (Type::Int, Type::Optional(_)) => {
                let rhs = self.int(NONE_INT);
                let clash = self.define(|dst| Instruction::IntCompare { dst, op: CompareOp::Eq, lhs: reg, rhs });
                let message = "OverflowError: -9223372036854775808 cannot be used where None is possible";
                self.fail_if(clash, message, self.at);
                reg
            }
            (Type::Bool, Type::Optional(_)) => self.define(|dst| Instruction::BoolToInt { dst, src: reg }),
            (Type::Tuple(types), _) => {
                let wanted = to.some().tuple_types(types.len());
                let items = self.tuple_items(reg, types, 0..types.len());
                let convert = |(item, to): (Value, Type)| (self.convert(item, to), to);
                let items: Vec<Value> = items.into_iter().zip(wanted).map(convert).collect();
                let result = self.tuple(items);
                self.release(value);
                result
            }
            (Type::Row(_), _) => {
                let (kind, line) = (self.int(kind(to.some().item())), self.int(self.at.line as i64));
                let result = self.runtime(&rt::TUPLE_CONVERT, vec![reg, kind, line]);
                self.release(value);
                result
            }
            _ => reg,
        }
    }

    /// Whether values of one type look different as the other. Reports containers
    /// that cannot be converted, because others may refer to them.
    pub(super) fn needs_conversion(&mut self, from: Type, to: Type) -> bool {
        if from == Type::Unknown || to == Type::Unknown || to == Type::None {
            return false;
        }
        if !agree(from, to) && self.errors.is_empty() {
            let message = format!("cannot use {from} as {to} here; declare the type where it is created");
            self.errors.push(CompileError { pos: self.at, message });
        }
        match (from, to) {
            (Type::None, to) => !to.is_nullable(),
            (Type::Optional(a), Type::Optional(b)) => !fits(*a, *b),
            (Type::Optional(a), b) => *a == Type::Bool || !fits(*a, b),
            (a, Type::Optional(b)) => matches!(a, Type::Int | Type::Bool) || !fits(a, *b),
            (a, b) => !fits(a, b),
        }
    }

    /// Evaluates an expression as a value of another type. It is owned.
    pub(super) fn expr_as(&mut self, expr: &Expr, to: Type) -> Reg {
        let renewed = self.renewed;
        let value = self.expr(expr);
        self.at = expr.pos;
        self.renewed = renewed;
        let result = self.convert((value, expr.ty), to);
        self.renewed = None;
        result
    }

    /// Like [`Self::operand_unless`], as a value of another type.
    pub(super) fn operand_as(&mut self, hooks: bool, expr: &Expr, to: Type, later: &[&Expr]) -> Operand {
        if expr.ty == to {
            return self.operand_unless(hooks, expr, later);
        }
        // The converted value is a new object.
        let is_new = expr.ty.some().is_tuple() || expr.ty.is_mixed() || to.is_mixed() || (to.some() == Type::Big && expr.ty.some() != Type::Big);
        if !is_new {
            let operand = self.operand_unless(hooks, expr, later);
            self.at = expr.pos;
            let converted = self.convert(operand.value, to);
            if operand.owned {
                self.unhold(operand.value.0);
                self.hold((converted, to));
            }
            return Operand { value: (converted, to), owned: operand.owned && to.is_heap() };
        }
        let value = (self.expr_as(expr, to), to);
        self.hold(value);
        Operand { value, owned: true }
    }

    /// `left op right` where some operand can be None. As in Python, that only
    /// matters once both are evaluated.
    pub(super) fn binary_with_none(&mut self, expr: &Expr, left: &Expr, op: BinaryOp, right: &Expr) -> Reg {
        let lhs = (self.expr(left), left.ty);
        self.hold(lhs);
        let rhs = (self.expr(right), right.ty);
        self.hold(rhs);
        let (first, second) = (left.ty.python_name(), right.ty.python_name());
        let lhs = self.not_none(lhs, &operand_error(op, false, "NoneType", &second), expr.pos);
        let rhs = self.not_none(rhs, &operand_error(op, false, &first, "NoneType"), expr.pos);
        let [left, right] = [(lhs, left), (rhs, right)].map(|((reg, ty), e)| {
            self.unhold(reg);
            Expr { kind: ExprKind::Evaluated(reg.0), ty, pos: e.pos }
        });
        // Both are owned from here on, but not held, so it must be right that
        // nothing fails before they are used.
        self.binary(expr, &left, op, &right)
    }

    /// `left op right` for a comparison where some operand can be None.
    pub(super) fn compare_with_none(&mut self, left: Value, op: CompareOp, right: Value) -> Reg {
        if left.1.is_mixed() || right.1.is_mixed() {
            return self.compare_kinds(left, op, right);
        }
        if !matches!(op, CompareOp::Eq | CompareOp::Ne) {
            let symbol = match op {
                CompareOp::Lt => "<",
                CompareOp::Le => "<=",
                CompareOp::Gt => ">",
                _ => ">=",
            };
            let message = |a: &str, b: &str| format!("TypeError: '{symbol}' not supported between instances of '{a}' and '{b}'");
            let (a, b) = (left.1.python_name(), right.1.python_name());
            let pos = Pos { line: self.line, ..self.at };
            // The other operand can be None too.
            let left_name = message("NoneType", &b);
            if let (Type::Optional(_), Type::Optional(_)) = (left.1, right.1) {
                let (x, y) = (self.is_none(left), self.is_none(right));
                let both = self.choose(x, Type::Bool, |_| y, |s| s.bool(false));
                self.fail_if(both, &message("NoneType", "NoneType"), pos);
            }
            let left = self.not_none(left, &left_name, pos);
            let right = self.not_none(right, &message(&a, "NoneType"), pos);
            return self.compare(left, op, right);
        }
        let equal = self.if_none(
            left,
            Type::Bool,
            |s| s.is_none(right),
            |s, left| {
                s.if_none(
                    right,
                    Type::Bool,
                    |s| if left.1.is_nullable() { s.is_none(left) } else { s.bool(false) },
                    |s, right| s.compare(left, CompareOp::Eq, right),
                )
            },
        );
        if op == CompareOp::Ne { self.not(equal) } else { equal }
    }
}
