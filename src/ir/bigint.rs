//! Integers of any size.
//!
//! The runtime decides how they look: small ones are not objects, but odd
//! numbers, see `bigint.rs` there. So they are reference-counted with functions
//! of their own.

use super::*;

impl<'a> Lowering<'a> {
    /// A big integer from an int or bool.
    pub(super) fn to_big(&mut self, value: Value) -> Reg {
        let src = self.to_int(value);
        self.runtime(&rt::BIG_FROM_INT, vec![src])
    }

    /// Evaluates an integer as a big one, for a use after `later`.
    fn big_operand(&mut self, expr: &Expr, later: &[&Expr]) -> Operand {
        if expr.ty == Type::Big {
            return self.operand_before(expr, later);
        }
        if let ExprKind::Int(n @ -0x4000_0000_0000_0000..=0x3fff_ffff_ffff_ffff) = expr.kind {
            // What the runtime would make of it.
            let src = self.int(n * 2 + 1);
            let word = self.define(|dst| Instruction::FromItem { dst, src, ty: Ty::Ptr });
            return Operand { value: (word, Type::Big), owned: false };
        }
        let value = self.expr(expr);
        let word = self.to_big((value, expr.ty));
        self.hold((word, Type::Big));
        Operand { value: (word, Type::Big), owned: true }
    }

    /// `left op right`, where at least one of the operands or the result is a big
    /// integer, and all are integers, except for the result of a division.
    pub(super) fn big_binary(&mut self, expr: &Expr, left: &Expr, op: BinaryOp, right: &Expr) -> Reg {
        let lhs = self.big_operand(left, &[right]);
        let rhs = self.big_operand(right, &[]);
        let (a, b) = (lhs.value.0, rhs.value.0);
        let mut result = match op {
            BinaryOp::Add => self.runtime(&rt::BIG_ADD, vec![a, b]),
            BinaryOp::Sub => self.runtime(&rt::BIG_SUB, vec![a, b]),
            BinaryOp::Mul => self.runtime(&rt::BIG_MUL, vec![a, b]),
            BinaryOp::Div => self.runtime_line(&rt::BIG_DIV, vec![a, b], expr.pos),
            _ => self.big_op(op, a, b, expr.pos),
        };
        if expr.ty == Type::Int {
            result = self.narrowed(result, expr.pos);
        }
        self.done(rhs);
        self.done(lhs);
        result
    }

    fn big_op(&mut self, op: BinaryOp, a: Reg, b: Reg, pos: Pos) -> Reg {
        let function = match op {
            BinaryOp::FloorDiv => &rt::BIG_FLOOR_DIV,
            BinaryOp::Mod => &rt::BIG_MOD,
            BinaryOp::Pow => &rt::BIG_POW,
            BinaryOp::Shl => &rt::BIG_SHL,
            BinaryOp::Shr => &rt::BIG_SHR,
            BinaryOp::BitAnd => return self.runtime(&rt::BIG_AND, vec![a, b]),
            BinaryOp::BitOr => return self.runtime(&rt::BIG_OR, vec![a, b]),
            _ => return self.runtime(&rt::BIG_XOR, vec![a, b]),
        };
        self.runtime_line(function, vec![a, b], pos)
    }

    /// Turns an owned big integer into an int.
    fn narrowed(&mut self, word: Reg, pos: Pos) -> Reg {
        self.hold((word, Type::Big));
        let rule = self.int(0);
        let result = self.runtime_line(&rt::BIG_TO_INT, vec![word, rule], pos);
        self.unhold(word);
        self.release((word, Type::Big));
        result
    }

    /// Like [`Self::narrowed`], for a value to store.
    pub(super) fn narrow(&mut self, word: Reg) -> Reg {
        self.narrowed(word, self.at)
    }

    pub(super) fn big_divmod(&mut self, expr: &Expr, left: &Expr, right: &Expr) -> [Value; 2] {
        let Type::Tuple(&[_, rest_type]) = expr.ty else { unreachable!("divmod gives two numbers") };
        let lhs = self.big_operand(left, &[right]);
        let rhs = self.big_operand(right, &[]);
        let (a, b) = (lhs.value.0, rhs.value.0);
        let quotient = self.big_op(BinaryOp::FloorDiv, a, b, expr.pos);
        self.hold((quotient, Type::Big));
        let mut rest = self.big_op(BinaryOp::Mod, a, b, expr.pos);
        if rest_type == Type::Int {
            rest = self.narrowed(rest, expr.pos);
        }
        self.unhold(quotient);
        self.done(rhs);
        self.done(lhs);
        [(quotient, Type::Big), (rest, rest_type)]
    }

    /// A builtin function whose argument or result is a big integer. `None` if
    /// this is like for other values.
    pub(super) fn big_builtin(&mut self, builtin: Builtin, value: Value, pos: Pos) -> Option<Reg> {
        let (reg, ty) = value;
        Some(match (builtin, ty) {
            (Builtin::Big, Type::Float) => self.runtime_line(&rt::FLOAT_TO_BIG, vec![reg], pos),
            (Builtin::Big, Type::Big) => {
                self.retain(value);
                reg
            }
            (Builtin::Big, _) => self.to_big(value),
            (Builtin::Int | Builtin::Narrow | Builtin::Clamp | Builtin::Index | Builtin::Repeat, Type::Big) => {
                let rule = self.int(match builtin {
                    Builtin::Clamp => 1,
                    Builtin::Index => 2,
                    Builtin::Repeat => 3,
                    _ => 0,
                });
                self.runtime_line(&rt::BIG_TO_INT, vec![reg, rule], pos)
            }
            (Builtin::Float, Type::Big) => self.runtime_line(&rt::BIG_TO_FLOAT, vec![reg], pos),
            (Builtin::Str | Builtin::Repr, Type::Big) => self.runtime(&rt::BIG_TO_STR, vec![reg]),
            (Builtin::Abs, Type::Big) => self.runtime(&rt::BIG_ABS, vec![reg]),
            (Builtin::TypeName, Type::Big) => self.string("int"),
            _ => return None,
        })
    }

    /// Compares two numbers, of which the first is a big integer.
    pub(super) fn big_compare(&mut self, left: Reg, op: CompareOp, right: Value) -> Reg {
        let lhs = match right.1 {
            Type::Float => {
                let op = self.int(op as i64);
                return self.runtime(&rt::BIG_FLOAT_COMPARE, vec![left, right.0, op]);
            }
            Type::Big => self.runtime(&rt::BIG_COMPARE, vec![left, right.0]),
            _ => {
                let right = self.to_int(right);
                self.runtime(&rt::BIG_INT_COMPARE, vec![left, right])
            }
        };
        let rhs = self.int(0);
        self.define(|dst| Instruction::IntCompare { dst, op, lhs, rhs })
    }
}
