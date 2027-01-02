//! Lowers the typed tree to the intermediate representation.
//!
//! This is also where reference counting is decided. The rules for strings and
//! lists:
//!
//! - Every variable owns its value, and releases it when it is assigned again
//!   or its function returns. An unassigned variable holds null.
//! - [`Lowering::expr`] returns an owned value: whoever asked for it must store
//!   it, pass it on, or release it.
//! - [`Lowering::operand`] avoids that work for values that are only looked at.
//!   It borrows literals, and local variables unless a `:=` that is evaluated
//!   before their use can rebind them. Globals and list items are borrowed only
//!   if nothing evaluated before their use can change them.
//! - A captured variable that can change is in a cell: a tuple of its value and
//!   its "is assigned" flag, which the functions that use it own together. Such
//!   variables are borrowed under the same conditions as globals.
//! - Calls pass ownership of the arguments to the callee, whose parameters are
//!   ordinary variables, and ownership of the result to the caller.
//! - While something that can fail is evaluated, the owned values that are
//!   needed later must be [held](Lowering::hold), so that errors release them.
//!   Operands always are, from [`Lowering::operand`] to [`Lowering::done`].

mod bigint;
mod finalizers;
mod generators;
mod inline;
mod mixed;
pub mod instruction;
mod loops;
mod optional;
mod suspend;
mod unwind;

use crate::error::{plain, with_module, CompileError, Pos, Result};
use crate::parser::ast::{BinaryOp, CompareOp};
use crate::runtime::{self as rt, RuntimeFn};
use crate::semantic::library::{ANY_FILE, BINARY_FILE, FILE};
use crate::semantic::Equality;
use crate::semantic::typed::{self, Builtin, Clause, Expr, ExprKind, Field, FunctionKind, Iterable, Method, Passed, Pattern, Stmt, Type, VarRef, View};
use finalizers::{Checkpoints, Plan};
use instruction::*;
use std::collections::HashMap;
use unwind::{Loop, Scope, Unwinding};

/// `files` are the numbers and names of imported files. `sources` are all files with
/// their paths and a hash of the text, for tracebacks.
pub fn lower(program: &typed::Program, files: &[(u32, String)], sources: &[(u32, String, i64)]) -> Result<Module> {
    // Each global is followed by its "is assigned" flag.
    let globals: Vec<Ty> = program.globals.iter().flat_map(|v| [machine_type(v.ty), Ty::Bool]).collect();
    let mut strings = Vec::new();
    let plan = Plan::new(program);
    let mut lower_all = |with_classes: bool| {
        strings.clear();
        let lower = |f| Lowering::function(program, &plan, (files, sources), f, &mut strings, with_classes);
        program.functions.iter().map(lower).collect::<Result<Vec<_>>>()
    };
    // The library mentions exceptions, so all programs have their classes. Most small
    // ones never make an object, and an error that nothing can catch needs none.
    let mut functions = Vec::new();
    let mut with_classes = program.catches || !program.values.is_empty();
    if !with_classes {
        functions = lower_all(false)?;
        with_classes = functions.iter().any(makes_objects);
    }
    if with_classes {
        functions = lower_all(true)?;
    }
    generators::split(program, &plan, &mut functions, &globals, &mut strings);
    inline::inline(&mut functions);
    functions.iter_mut().for_each(|function| loops::improve(function, &globals));
    Ok(Module { functions, globals, strings, exported: None })
}

fn makes_objects(function: &Function) -> bool {
    let mut instructions = function.blocks.iter().flat_map(|block| &block.instructions);
    instructions.any(|instruction| matches!(instruction, Instruction::CallRuntime { function, .. } if function.name == rt::OBJECT_NEW.name))
}

fn machine_type(ty: Type) -> Ty {
    match ty {
        Type::Float => Ty::F64,
        Type::Bool => Ty::Bool,
        Type::Big | Type::Complex | Type::Str | Type::Bytes | Type::List(_) | Type::Dict(..) | Type::Set(_) | Type::Frozen(_) => Ty::Ptr,
        Type::Tuple(_) | Type::Row(_) | Type::Class(_) | Type::Function(_) => Ty::Ptr,
        Type::Iterator(_) | Type::Coroutine(_) | Type::Task(_) | Type::View(..) | Type::Mixed(_) | Type::Json | Type::Nested(_) => Ty::Ptr,
        // An Unknown variable is one that is never read.
        Type::Int | Type::None | Type::Unknown => Ty::I64,
        // There are three values.
        Type::Optional(Type::Bool) => Ty::I64,
        Type::Optional(inner) => machine_type(*inner),
    }
}

/// How the runtime identifies types, in eight bits. The contents of containers
/// are not part of it, because every container knows the kinds of its own.
fn kind(ty: Type) -> i64 {
    match ty {
        Type::Int | Type::Unknown => 0,
        Type::Float => 1,
        Type::Bool => 2,
        Type::Str => 3,
        Type::Bytes => 20,
        Type::Big => 21,
        Type::Complex => 22,
        Type::None => 4,
        Type::List(_) => 5,
        Type::Dict(..) => 6,
        Type::Set(_) => 19,
        Type::Frozen(_) => 24,
        Type::Tuple(_) | Type::Row(_) => 7,
        // To the runtime, functions are objects whose attributes are what they
        // capture.
        Type::Class(_) | Type::Function(_) => 8,
        Type::Optional(Type::Int) => 16,
        Type::Optional(Type::Float) => 17,
        Type::Optional(Type::Bool) => 18,
        // Any pointer can be null.
        Type::Optional(inner) => kind(*inner),
        Type::View(View::Items, ..) => 10,
        Type::View(View::Keys, ..) => 11,
        Type::View(View::Values, ..) => 12,
        Type::Iterator(_) | Type::Coroutine(_) => 13,
        Type::Task(_) => 14,
        Type::Mixed(_) | Type::Json | Type::Nested(_) => 23,
    }
}

const CELL_KIND: i64 = 7;

/// The kinds of a dict's keys and values.
fn dict_kind(ty: Type) -> i64 {
    kind(ty.key()) | kind(ty.item()) << 8
}

fn contains_function(container: Type) -> &'static RuntimeFn {
    match container {
        Type::Dict(..) => &rt::DICT_CONTAINS,
        Type::Set(_) | Type::Frozen(_) => &rt::SET_CONTAINS,
        _ => &rt::LIST_CONTAINS,
    }
}

/// The kinds of a tuple's items, as the characters of a literal.
fn tuple_kinds(items: &[Value]) -> String {
    items.iter().map(|(_, ty)| kind(*ty) as u8 as char).collect()
}

/// The runtime function for a method, and whether it needs the line number.
fn method_function(method: Method) -> (&'static RuntimeFn, bool) {
    match method {
        Method::ListSort => (&rt::LIST_SORT, true),
        Method::ListSortBy => (&rt::LIST_SORT_BY, true),
        Method::ListReverse => (&rt::LIST_REVERSE, false),
        Method::ListInsert => (&rt::LIST_INSERT, false),
        Method::ListRemove => (&rt::LIST_REMOVE, true),
        Method::ListIndex => (&rt::LIST_INDEX, true),
        Method::ListCount => (&rt::LIST_COUNT, false),
        Method::ListExtend => (&rt::LIST_EXTEND, false),
        Method::ListClear => (&rt::LIST_CLEAR, false),
        Method::ListCopy => (&rt::LIST_COPY, false),
        Method::ListReversed => (&rt::LIST_REVERSED, false),
        Method::ListAny => (&rt::LIST_ANY, true),
        Method::ListAll => (&rt::LIST_ALL, true),
        Method::ListDelete => (&rt::LIST_DELETE, true),
        Method::ListSorted => (&rt::LIST_SORTED, true),
        Method::ListSortedBy => (&rt::LIST_SORTED_BY, true),
        Method::ListExtremeBy => (&rt::LIST_EXTREME_BY, true),
        Method::ListSumInt => (&rt::LIST_SUM_INT, true),
        Method::ListSumFloat => (&rt::LIST_SUM_FLOAT, true),
        Method::ListSumMixed => (&rt::LIST_SUM_MIXED, true),
        Method::ListExtreme => (&rt::LIST_EXTREME, true),
        Method::DictGet => (&rt::DICT_GET, false),
        Method::DictPop => (&rt::DICT_POP, true),
        Method::DictPopItem => (&rt::DICT_POP_ITEM, true),
        Method::DictPopOr => (&rt::DICT_POP_OR, false),
        Method::DictSetDefault => (&rt::DICT_SET_DEFAULT, false),
        Method::DictUpdate => (&rt::DICT_UPDATE, false),
        Method::DictClear => (&rt::DICT_CLEAR, false),
        Method::DictLock => (&rt::DICT_LOCK, false),
        Method::DictCopy => (&rt::DICT_COPY, false),
        Method::DictKeys => (&rt::DICT_KEYS, false),
        Method::DictValues => (&rt::DICT_VALUES, false),
        Method::SetNew => (&rt::SET_NEW, false),
        Method::SetAdd => (&rt::SET_ADD, false),
        Method::SetDiscard => (&rt::SET_DISCARD, false),
        Method::SetRemove => (&rt::SET_REMOVE, true),
        Method::SetPop => (&rt::SET_POP, true),
        Method::SetClear => (&rt::SET_CLEAR, false),
        Method::SetCopy => (&rt::SET_COPY, false),
        Method::SetItems => (&rt::SET_ITEMS, false),
        Method::SetUpdate => (&rt::SET_UPDATE, false),
        Method::SetCombine => (&rt::SET_COMBINE, false),
        Method::SetCompare => (&rt::SET_COMPARE, false),
        Method::StrUpper => (&rt::STR_UPPER, false),
        Method::StrLower => (&rt::STR_LOWER, false),
        Method::StrCase => (&rt::STR_CASE, false),
        Method::StrIs => (&rt::STR_IS, false),
        Method::StrStrip => (&rt::STR_STRIP, false),
        Method::StrStripOf => (&rt::STR_STRIP_OF, false),
        Method::StrSplit => (&rt::STR_SPLIT, false),
        Method::StrSplitOn => (&rt::STR_SPLIT_ON, true),
        Method::StrLines => (&rt::STR_LINES, false),
        Method::StrPartition => (&rt::STR_PARTITION, true),
        Method::StrRemove => (&rt::STR_REMOVE, false),
        Method::StrPad => (&rt::STR_PAD, true),
        Method::StrZeros => (&rt::STR_ZEROS, false),
        Method::StrPercent => (&rt::STR_PERCENT, true),
        Method::BytesPercent => (&rt::BYTES_PERCENT, true),
        Method::StrToFloat => (&rt::STR_TO_FLOAT, true),
        Method::Ord => (&rt::ORD, true),
        Method::Chr => (&rt::CHR, true),
        Method::RoundFloat => (&rt::ROUND_FLOAT, true),
        Method::FloatRatio => (&rt::FLOAT_RATIO, true),
        Method::FloatIsInteger => (&rt::FLOAT_IS_INTEGER, false),
        Method::RoundFloatTo => (&rt::ROUND_FLOAT_TO, true),
        Method::RoundInt => (&rt::ROUND_INT, false),
        Method::Input => (&rt::INPUT, true),
        Method::StrJoin => (&rt::STR_JOIN, true),
        Method::StrReplace => (&rt::STR_REPLACE, false),
        Method::StrStartsWith => (&rt::STR_STARTS_WITH, false),
        Method::StrEndsWith => (&rt::STR_ENDS_WITH, false),
        Method::StrMatches => (&rt::STR_MATCHES, false),
        Method::StrExpandTabs => (&rt::STR_EXPAND_TABS, false),
        Method::StrCasefold => (&rt::STR_CASEFOLD, false),
        Method::StrTranslate => (&rt::STR_TRANSLATE, true),
        Method::StrFormat => (&rt::STR_FORMAT, true),
        Method::StrFind => (&rt::STR_FIND, true),
        Method::StrCount => (&rt::STR_COUNT, false),
        Method::StrChars => (&rt::STR_CHARS, false),
        Method::StrToBig => (&rt::STR_TO_BIG, true),
        Method::BigPowMod => (&rt::BIG_POW_MOD, true),
        Method::BigBits => (&rt::BIG_BITS, false),
        Method::BigToBytes => (&rt::BIG_TO_BYTES, true),
        Method::BigFromBytes => (&rt::BIG_FROM_BYTES, true),
        Method::ListSumBig => (&rt::LIST_SUM_BIG, true),
        Method::ComplexNew => (&rt::COMPLEX_NEW, false),
        Method::ComplexOp => (&rt::COMPLEX_OP, true),
        Method::ComplexPart => (&rt::COMPLEX_PART, true),
        Method::ComplexNeg => (&rt::COMPLEX_NEG, false),
        Method::StrToComplex => (&rt::STR_TO_COMPLEX, true),
        Method::ListSumComplex => (&rt::LIST_SUM_COMPLEX, true),
        Method::BytesToText => (&rt::BYTES_TO_TEXT, false),
        Method::BytesFromText => (&rt::BYTES_FROM_TEXT, false),
        Method::BytesList => (&rt::BYTES_LIST, false),
        Method::BytesSomeList => (&rt::BYTES_SOME_LIST, true),
        Method::BytesTuple => (&rt::BYTES_TUPLE, false),
        Method::BytesItems => (&rt::BYTES_ITEMS, false),
        Method::BytesOfList => (&rt::BYTES_OF_LIST, true),
        Method::BytesZeros => (&rt::BYTES_ZEROS, true),
        Method::BytesFromHex => (&rt::BYTES_FROM_HEX, true),
        Method::BytesOfInt => (&rt::BYTES_OF_INT, true),
        Method::BytesHex => (&rt::BYTES_HEX, false),
        Method::BytesIsAscii => (&rt::BYTES_IS_ASCII, false),
        Method::BytesDecode => (&rt::BYTES_DECODE, true),
        Method::StrEncode => (&rt::STR_ENCODE, true),
        Method::TupleIndex => (&rt::TUPLE_INDEX, true),
        Method::TupleToList => (&rt::TUPLE_TO_LIST, true),
        Method::TupleConcat => (&rt::TUPLE_CONCAT, true),
        Method::TupleFind => (&rt::TUPLE_FIND, true),
        Method::ListToTuple => (&rt::LIST_TO_TUPLE, false),
        Method::ListsRow => (&rt::LISTS_ROW, false),
    }
}

/// The types that a method needs its object and arguments to have, if they can
/// differ from what is given.
fn argument_types(method: Method, object: Type, result: Type) -> Vec<Type> {
    let item = object.item();
    match method {
        Method::TupleConcat => vec![result, result],
        Method::ListInsert => vec![object, Type::Unknown, item],
        Method::ListRemove | Method::ListIndex | Method::ListCount | Method::TupleFind => vec![object, item],
        Method::SetAdd | Method::SetDiscard | Method::SetRemove => vec![object, item],
        Method::DictGet | Method::DictPopOr => vec![object, object.key(), result],
        Method::DictSetDefault => vec![object, object.key(), item],
        Method::DictPop => vec![object, object.key()],
        _ => Vec::new(),
    }
}

struct Lowering<'a> {
    program: &'a typed::Program,
    plan: &'a Plan,
    source: &'a typed::Function,
    strings: &'a mut Vec<Constant>,
    locals: Vec<Ty>,
    /// The "is assigned" flag of each source variable that needs one.
    flags: Vec<Option<LocalId>>,
    /// The cell of each source variable that has one.
    cells: Vec<Option<LocalId>>,
    /// Hidden variables that would only be copies of others at the moment.
    copies: Vec<(VarRef, VarRef)>,
    /// The variable that gets the value of the expression, as soon as that is known.
    /// A mixed value can then be used again for the new number.
    renewed: Option<VarRef>,
    registers: u32,
    /// A block without a terminator is still being filled.
    blocks: Vec<(Vec<Instruction>, Option<Terminator>)>,
    current: BlockId,
    /// The enclosing loops.
    loops: Vec<Loop>,
    unwinding: Unwinding<'a>,
    /// The value of [`ExprKind::Item`].
    item: Option<Reg>,
    /// The line of the latest comparison or test.
    line: u32,
    /// The line that a traceback shows for errors here, or 0 at the start of a statement.
    spot: u32,
    /// The expression whose value is being converted.
    at: Pos,
    errors: Vec<CompileError>,
    /// The line of the call that is being compiled.
    call_line: u32,
    /// Copies of what the function that is being called captures, while its
    /// arguments are prepared.
    carried: Vec<LocalId>,
    /// What a generator owns at each `yield`, by the block that ends with it.
    owned: Vec<(BlockId, Vec<(Owner, i64)>)>,
    /// Whether a new object could start a search for circles at the next checkpoint.
    has_new: bool,
}

/// A value with the Python type it represents.
type Value = (Reg, Type);

/// A value that is only looked at, then given to [`Lowering::done`].
#[derive(Clone, Copy)]
struct Operand {
    value: Value,
    /// Whether it must be released after use.
    owned: bool,
}

/// Owned values on their way to a pattern. A tuple is only made if needed.
enum Pending {
    Value(Value),
    Tuple(Vec<Pending>),
}

/// The state of a loop over an [`Iterable`].
struct Cursor<'e> {
    next: LocalId,
    /// Set by [`Lowering::check`] to what it found out about the next value.
    at: Reg,
    kind: CursorKind<'e>,
}

enum CursorKind<'e> {
    Range { remaining: LocalId, step: Reg },
    Sequence { object: Reg, ty: Type, pos: Pos },
    Dict { object: Reg, ty: Type, keys: bool, values: bool, len: Reg, pos: Pos },
    Enumerate(Box<Cursor<'e>>),
    /// `line` is the next one.
    Lines { file: Reg, line: LocalId, pos: Pos },
    Zip(Vec<Cursor<'e>>),
    /// `latest` owns the next item until the loop takes it.
    /// `waits` says whether it is an asynchronous generator.
    Iterator { object: Reg, item: Type, latest: LocalId, waits: bool, pos: Pos },
    Map { inner: Box<Cursor<'e>>, pattern: &'e Pattern, call: &'e Expr, result: VarRef, filter: bool },
    /// The value from [`Lowering::check`] is in `item`.
    Object { next: &'e Expr, stop: usize, item: LocalId },
}

/// Whether evaluating `expr` may rebind a global or change a list.
fn has_effects(expr: &Expr) -> bool {
    // No expression names this variable, but calls may touch any global.
    touches(expr, VarRef::Global(usize::MAX))
}

/// Whether evaluating `expr` itself, apart from its parts, may call methods such
/// as `__eq__` or `__str__`.
fn calls_hooks(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::New { args, .. } | ExprKind::InitException { args, .. } => args.iter().any(|e| e.ty.has_hooks()),
        ExprKind::Truthy(e) | ExprKind::Builtin { arg: e, .. } | ExprKind::And(e, _) | ExprKind::Or(e, _) => {
            e.ty.has_hooks()
        }
        ExprKind::Compare { first, rest } => first.ty.has_hooks() || rest.iter().any(|(_, e)| e.ty.has_hooks()),
        ExprKind::Contains { item, container, .. } => item.ty.has_hooks() || container.ty.has_hooks(),
        ExprKind::Method { object, args, .. } => object.ty.has_hooks() || args.iter().any(|e| e.ty.has_hooks()),
        ExprKind::Extreme { args, .. } | ExprKind::Print { args, .. } => args.iter().any(|e| e.ty.has_hooks()),
        // Keys can have a method for their hash.
        ExprKind::Index { base, .. } => base.ty.key().has_hooks(),
        ExprKind::Dict(_) | ExprKind::Comprehension { .. } => expr.ty.key().has_hooks(),
        _ => false,
    }
}

/// The value and the class of an exception's constructor.
fn exception_class(ty: Type) -> typed::Class {
    let Type::Class(class) = ty else { unreachable!("only for exceptions") };
    class
}

/// Whether `expr` is simple and certainly does not read an attribute `name`.
fn avoids_attribute(expr: &Expr, name: &str) -> bool {
    match &expr.kind {
        ExprKind::Int(_) | ExprKind::BigInt(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::Load { .. } => true,
        ExprKind::Attribute { object, name: other, .. } => other != name && avoids_attribute(object, name),
        ExprKind::Require { object: e, .. } | ExprKind::Builtin { arg: e, .. } | ExprKind::Unwrap { value: e, .. } | ExprKind::Cast { value: e, .. } => {
            avoids_attribute(e, name)
        }
        ExprKind::Item => true,
        ExprKind::Binary { left: a, right: b, .. }
        | ExprKind::Index { base: a, index: b }
        | ExprKind::Format { value: a, spec: b } => avoids_attribute(a, name) && avoids_attribute(b, name),
        ExprKind::Concat(parts) => parts.iter().all(|part| avoids_attribute(part, name)),
        _ => false,
    }
}

/// Whether evaluating `expr` may read or change `var`.
fn touches(expr: &Expr, var: VarRef) -> bool {
    reaches(expr, var, true)
}

/// Whether evaluating `expr` may change `var`, or if `reads` is set, read it.
fn reaches(expr: &Expr, var: VarRef, reads: bool) -> bool {
    if matches!(var, VarRef::Global(_)) && calls_hooks(expr) {
        return true;
    }
    let any = |list: &[Expr]| list.iter().any(|e| reaches(e, var, reads));
    let optional = |e: &Option<Box<Expr>>| e.as_ref().is_some_and(|e| reaches(e, var, reads));
    match &expr.kind {
        ExprKind::Int(_) | ExprKind::BigInt(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::None => false,
        ExprKind::Load { var: loaded, .. } | ExprKind::Cell(loaded) => reads && *loaded == var,
        ExprKind::Neg(e) | ExprKind::Not(e) | ExprKind::Truthy(e) => reaches(e, var, reads),
        ExprKind::Builtin { arg, .. } => reaches(arg, var, reads),
        ExprKind::Item | ExprKind::Renew(_) | ExprKind::Carried(_) | ExprKind::Evaluated(_) | ExprKind::Fail(_) => false,
        ExprKind::Unwrap { value, .. } | ExprKind::Cast { value, .. } | ExprKind::IsType { value, .. } => reaches(value, var, reads),
        ExprKind::List(items) | ExprKind::Tuple(items) | ExprKind::Concat(items) | ExprKind::Extreme { args: items, .. }
        | ExprKind::Native { args: items, .. } => {
            any(items)
        }
        ExprKind::TupleItem { base, .. } | ExprKind::TupleSlice { base, .. } => reaches(base, var, reads),
        ExprKind::Format { value, spec } => reaches(value, var, reads) || reaches(spec, var, reads),
        ExprKind::Dict(items) => items.iter().any(|(k, v)| reaches(k, var, reads) || reaches(v, var, reads)),
        ExprKind::Comprehension { element, value, clauses } => {
            let clause = |c: &Clause| {
                iterable_reaches(&c.iterable, var, reads) || any(&c.conditions)
            };
            reaches(element, var, reads) || optional(value) || clauses.iter().any(clause)
        }
        ExprKind::Method { method, object, args } => {
            (method.mutates() && matches!(var, VarRef::Global(_))) || reaches(object, var, reads) || any(args)
        }
        ExprKind::Index { base, index } => reaches(base, var, reads) || reaches(index, var, reads),
        ExprKind::Slice { base, lower, upper, step } => {
            reaches(base, var, reads) || optional(lower) || optional(upper) || optional(step)
        }
        // Assigning can free the old value, which matters like a changed global.
        ExprKind::Keep { var: target, value } | ExprKind::Store { var: target, value } => {
            matches!(var, VarRef::Global(_)) || *target == var || reaches(value, var, reads)
        }
        ExprKind::Contains { item, container, .. } => reaches(item, var, reads) || reaches(container, var, reads),
        // Changing a list can free items, which matters like a changed global.
        ExprKind::Append { list, value } => matches!(var, VarRef::Global(_)) || reaches(list, var, reads) || reaches(value, var, reads),
        ExprKind::Pop { list, index } => matches!(var, VarRef::Global(_)) || reaches(list, var, reads) || optional(index),
        ExprKind::Binary { left, right, .. } | ExprKind::DivMod { left, right } | ExprKind::And(left, right) | ExprKind::Or(left, right) => {
            reaches(left, var, reads) || reaches(right, var, reads)
        }
        ExprKind::Compare { first, rest } => reaches(first, var, reads) || rest.iter().any(|(_, e)| reaches(e, var, reads)),
        ExprKind::Catch { value, otherwise, .. } => reaches(value, var, reads) || reaches(otherwise, var, reads),
        ExprKind::Conditional { condition, then_value, else_value } => {
            reaches(condition, var, reads) || reaches(then_value, var, reads) || reaches(else_value, var, reads)
        }
        // The callee can use any global.
        ExprKind::Check { values, .. } => any(values),
        ExprKind::CallValue { callee, args, .. } => {
            matches!(var, VarRef::Global(_)) || reaches(callee, var, reads) || any(args)
        }
        ExprKind::Function { captures, .. } => any(captures),
        ExprKind::FunctionName(e) => reaches(e, var, reads),
        ExprKind::Let { value, body, .. } => reaches(value, var, reads) || reaches(body, var, reads),
        ExprKind::New { init: None, args, captures, .. } => any(args) || captures.iter().any(|(_, e)| reaches(e, var, reads)),
        ExprKind::Attribute { object, defaults, .. } => {
            reaches(object, var, reads) || defaults.iter().any(|(_, value)| reaches(value, var, reads))
        }
        ExprKind::Require { object, .. } | ExprKind::IsInstance { object, .. } => reaches(object, var, reads),
        ExprKind::Is { left, right, .. } => reaches(left, var, reads) || reaches(right, var, reads),
        // Changes attributes, but only hidden ones.
        ExprKind::InitException { object, args, .. } => reaches(object, var, reads) || any(args),
        ExprKind::Call { args, .. } | ExprKind::Invoke { args, .. } => matches!(var, VarRef::Global(_)) || any(args),
        ExprKind::New { args, captures, .. } => {
            matches!(var, VarRef::Global(_)) || any(args) || captures.iter().any(|(_, value)| reaches(value, var, reads))
        }
        // Other code runs meanwhile.
        ExprKind::Yield { value: e, .. } | ExprKind::Delegate(e) | ExprKind::Close(e) => {
            matches!(var, VarRef::Global(_)) || reaches(e, var, reads)
        }
        ExprKind::Async { arg, other, .. } => {
            matches!(var, VarRef::Global(_)) || reaches(arg, var, reads) || optional(other)
        }
        ExprKind::YieldEach { clause, .. } => {
            matches!(var, VarRef::Global(_)) || iterable_reaches(&clause.iterable, var, reads)
        }
        ExprKind::Next { iterator, default } => {
            matches!(var, VarRef::Global(_)) || reaches(iterator, var, reads) || optional(default)
        }
        ExprKind::Send { iterator, value } | ExprKind::Throw { iterator, exception: value } => {
            matches!(var, VarRef::Global(_)) || reaches(iterator, var, reads) || reaches(value, var, reads)
        }
        ExprKind::Same(e) => reaches(e, var, reads),
        ExprKind::Fold { element, clauses, .. } => {
            let clause = |c: &Clause| iterable_reaches(&c.iterable, var, reads) || any(&c.conditions);
            reaches(element, var, reads) || clauses.iter().any(clause)
        }
        ExprKind::Print { args, sep, end } => {
            any(args) || sep.iter().chain(end).any(|e| reaches(e, var, reads))
        }
    }
}

fn iterable_reaches(iterable: &Iterable, var: VarRef, reads: bool) -> bool {
    match iterable {
        Iterable::Range(r) => reaches(&r.start, var, reads) || reaches(&r.stop, var, reads) || reaches(&r.step, var, reads),
        Iterable::Sequence(e) | Iterable::Lines(e) | Iterable::Dict { dict: e, .. } => reaches(e, var, reads),
        Iterable::Enumerate { inner, start } => iterable_reaches(inner, var, reads) || reaches(start, var, reads),
        Iterable::Iterator(e) => matches!(var, VarRef::Global(_)) || reaches(e, var, reads),
        Iterable::Zip(all) => all.iter().any(|inner| iterable_reaches(inner, var, reads)),
        Iterable::Map { function, inner, call, .. } => {
            let function = function.iter().any(|(_, value)| reaches(value, var, reads));
            function || reaches(call, var, reads) || iterable_reaches(inner, var, reads)
        }
        Iterable::Object { setup, next, .. } => {
            reaches(next, var, reads) || setup.iter().any(|(_, value)| reaches(value, var, reads))
        }
    }
}

impl<'a> Lowering<'a> {
    fn function(program: &'a typed::Program, plan: &'a Plan, (files, sources): (&[(u32, String)], &[(u32, String, i64)]), source: &'a typed::Function, strings: &'a mut Vec<Constant>, with_classes: bool) -> Result<Function> {
        let mut lowering = Lowering {
            program,
            plan,
            source,
            strings,
            locals: source.locals.iter().map(|v| machine_type(v.ty)).collect(),
            flags: Vec::new(),
            cells: Vec::new(),
            copies: Vec::new(),
            renewed: None,
            registers: 0,
            blocks: vec![(Vec::new(), None)],
            current: BlockId(0),
            loops: Vec::new(),
            unwinding: Unwinding::default(),
            item: None,
            line: 0,
            spot: 0,
            at: Pos::default(),
            errors: Vec::new(),
            call_line: 0,
            carried: Vec::new(),
            owned: Vec::new(),
            has_new: false,
        };
        if std::ptr::eq(source, &program.functions[0]) {
            if program.catches {
                lowering.runtime_void(&rt::CATCH_ERRORS, vec![]);
            }
            if plan.checkpoints != Checkpoints::None {
                lowering.runtime_void(&rt::USE_CHECKPOINTS, vec![]);
            }
            if with_classes {
                lowering.define_classes();
            }
            for (number, name) in files {
                let (number, name) = (lowering.int(*number as i64), lowering.string(name));
                lowering.runtime_void(&rt::FILE_NAME, vec![number, name]);
            }
            if !program.places.is_empty() {
                let places: Vec<String> = program.places.iter().map(|(first, last, name)| format!("{first} {last} {name}")).collect();
                let places = lowering.string(&places.join("\n"));
                lowering.runtime_void(&rt::PLACES, vec![places]);
            }
            for (number, path, hash) in sources.iter().filter(|_| program.catches || !program.places.is_empty()) {
                let (number, path, hash) = (lowering.int(*number as i64), lowering.string(path), lowering.int(*hash));
                lowering.runtime_void(&rt::TRACE_FILE, vec![number, path, hash]);
            }
        }
        let captures = source.params - source.captures..source.params;
        // Errors that nothing in the function catches.
        let unwind = program.catches.then(|| lowering.new_block());
        if let Some(unwind) = unwind {
            lowering.push_frame(unwind);
        }
        for (i, variable) in source.locals.iter().enumerate() {
            if variable.cell {
                let cell = if captures.contains(&i) {
                    // The parameter itself is the cell.
                    lowering.locals[i] = Ty::Ptr;
                    LocalId(i as u32)
                } else {
                    let cell = lowering.new_local(Ty::Ptr);
                    let value = if i < source.params { lowering.load(LocalId(i as u32)) } else { lowering.int(0) };
                    let new = lowering.new_cell(variable.ty, value, i < source.params);
                    lowering.store(cell, new);
                    cell
                };
                lowering.cells.push(Some(cell));
                lowering.flags.push(None);
                continue;
            }
            lowering.cells.push(None);
            if variable.ty.is_heap() && i >= source.params {
                let null = lowering.define(|dst| Instruction::ConstNull { dst });
                lowering.store(LocalId(i as u32), null);
            }
            let flag = variable.needs_flag.then(|| {
                let flag = lowering.new_local(Ty::Bool);
                let set = lowering.bool(i < source.params);
                lowering.emit(Instruction::StoreLocal { local: flag, src: set });
                flag
            });
            lowering.flags.push(flag);
        }
        if source.kind != FunctionKind::Plain {
            // It can be closed before it starts.
            lowering.check_raised();
        }
        lowering.block(&source.body);
        if !lowering.terminated() {
            // Functions that always return have no way to get here.
            let ret = source.result();
            if ret.can_be_none() {
                let none = lowering.none(ret);
                lowering.release_variables(false);
                lowering.finish_function(none);
            } else {
                lowering.terminate(Terminator::Unreachable);
            }
        }
        if let Some(unwind) = unwind {
            lowering.current = unwind;
            lowering.release_variables(true);
            lowering.fail_function();
        }
        if let Some(error) = lowering.errors.pop() {
            return Err(error);
        }
        Ok(Function {
            unwind,
            is_leaf: false,
            owned: lowering.owned,
            name: source.name.clone(),
            params: source.params,
            locals: lowering.locals,
            ret: machine_type(source.ret),
            registers: lowering.registers,
            blocks: lowering
                .blocks
                .into_iter()
                .map(|(instructions, terminator)| Block {
                    instructions,
                    // Only blocks that nothing jumps to are left open.
                    terminator: terminator.unwrap_or(Terminator::Unreachable),
                })
                .collect(),
        })
    }

    /// Tells the runtime what the objects of a class can be compared with in containers.
    fn define_equality(&mut self, id: Reg, equality: &Equality) {
        let (function, ty) = match equality {
            Equality::Asks(function, ty) => (*function, *ty),
            Equality::Never => return self.runtime_void(&rt::CLASS_EQUALITY_NEVER, vec![id]),
            Equality::Tuple(fields) => {
                self.runtime_void(&rt::CLASS_EQUALITY_TUPLE, vec![id]);
                for field in fields {
                    let field = self.int(*field as i64);
                    self.runtime_void(&rt::CLASS_EQUALITY_FIELD, vec![id, field]);
                }
                return;
            }
        };
        let function = FuncId(function as u32);
        let address = self.define(|dst| Instruction::FunctionAddress { dst, function });
        let is_mixed = self.int(ty.is_mixed() as i64);
        self.runtime_void(&rt::CLASS_EQUALITY, vec![id, address, is_mixed]);
        for ty in ty.members() {
            let details = match ty {
                // The numbers of the classes that it can have.
                Type::Class(class) => {
                    let classes = self.program.classes.iter().enumerate();
                    classes.filter(|(_, other)| other.info.is_a(class)).map(|(id, _)| id as i64).collect()
                }
                Type::Dict(..) => vec![dict_kind(ty)],
                Type::List(item) | Type::Set(item) | Type::Frozen(item) => vec![kind(*item)],
                _ => vec![0],
            };
            for detail in details {
                let (kind, detail) = (self.int(kind(ty)), self.int(detail));
                self.runtime_void(&rt::CLASS_EQUALITY_WITH, vec![id, kind, detail]);
            }
        }
    }

    /// Tells the runtime about the classes.
    fn define_classes(&mut self) {
        let program = self.program;
        let (circular, watched) = (&self.plan.circular, &self.plan.watched);
        for (number, class) in program.classes.iter().enumerate() {
            let info = class.info.0;
            let name = self.string(&with_module(&info.name));
            let id = self.int(number as i64);
            self.runtime_void(&rt::CLASS_DEFINE, vec![id, name]);
            for base in &info.order {
                let base = self.int(base.0.id as i64);
                self.runtime_void(&rt::CLASS_BASE, vec![id, base]);
            }
            let flags = self.int(!info.is_hashable as i64 + 2 * circular[number] as i64 + 4 * watched[number] as i64);
            self.runtime_void(&rt::CLASS_FLAGS, vec![id, flags]);
            for (name, field) in &info.fields {
                let is_owned = !name.is_empty() && !program.fields[*field].is_weak;
                let ty = if is_owned { program.fields[*field].ty } else { Type::Int };
                // The runtime also wants to know what the items are.
                let items = if name == "@args" { kind(ty.item()) << 8 } else { 0 };
                let kind = self.int(kind(ty) | items);
                self.runtime_void(&rt::CLASS_FIELD, vec![id, kind]);
            }
            if let (Some(_), Some(field)) = (info.value, info.fields.iter().position(|(name, _)| name == "value")) {
                let field = self.int(field as i64);
                self.runtime_void(&rt::CLASS_VALUE, vec![id, field]);
            }
            if [FILE, BINARY_FILE, ANY_FILE].contains(&&*info.name) {
                let handle = info.fields.iter().position(|(name, _)| name == "_handle");
                let handle = self.int(handle.map_or(-1, |place| place as i64));
                self.runtime_void(&rt::CLASS_FILE, vec![id, handle]);
            }
            for (index, function, owner) in &class.hooks {
                let (index, owner) = (self.int(*index as i64), self.int(*owner as i64));
                let function = FuncId(*function as u32);
                let address = self.define(|dst| Instruction::FunctionAddress { dst, function });
                self.runtime_void(&rt::CLASS_HOOK, vec![id, index, address, owner]);
            }
            if let Some(equality) = &class.equality {
                self.define_equality(id, equality);
            }
        }
        self.define_arguments();
        for (i, function) in program.values.iter().enumerate() {
            let (name, description) = (self.string(&plain(&function.info.name)), self.string(&plain(&function.info.description)));
            let id = self.function_class(i);
            self.runtime_void(&rt::FUNCTION_DEFINE, vec![id, name, description]);
            let number = program.classes.len() + i;
            if circular[number] || watched[number] {
                let flags = self.int(2 * circular[number] as i64 + 4 * watched[number] as i64);
                self.runtime_void(&rt::CLASS_FLAGS, vec![id, flags]);
            }
            for capture in &function.captures {
                let kind = self.int(if capture.cell { CELL_KIND } else { kind(capture.ty) });
                self.runtime_void(&rt::CLASS_FIELD, vec![id, kind]);
            }
        }
    }

    // ---- Functions as values ----

    /// The number that function values have in place of a class.
    fn function_class(&mut self, function: usize) -> Reg {
        self.int((self.program.classes.len() + function) as i64)
    }

    /// Makes a cell for a value, of which it takes ownership.
    fn new_cell(&mut self, ty: Type, value: Reg, assigned: bool) -> Reg {
        let (kinds, len) = (self.string(&tuple_kinds(&[(value, ty), (value, Type::Bool)])), self.int(2));
        let cell = self.runtime(&rt::TUPLE_NEW, vec![kinds, len]);
        let assigned = self.bool(assigned);
        for (index, src) in [value, assigned].into_iter().enumerate() {
            let address = self.define(|dst| Instruction::TupleItem { dst, tuple: cell, index });
            self.emit(Instruction::StoreItem { address, src });
        }
        cell
    }

    /// The address of the value in a cell, or of its flag.
    fn cell_address(&mut self, cell: LocalId, index: usize) -> Reg {
        let tuple = self.load(cell);
        self.define(|dst| Instruction::TupleItem { dst, tuple, index })
    }

    /// Whether a variable can be changed by any function that is called.
    fn is_shared(&self, var: VarRef) -> bool {
        match var {
            VarRef::Local(index) => self.cells[index].is_some(),
            VarRef::Global(_) => true,
        }
    }

    /// Gives the variables of a pattern new cells, so that functions which use
    /// the old ones do not see any more changes.
    fn renew_cells(&mut self, pattern: &Pattern) {
        match pattern {
            Pattern::Tuple(parts, _) | Pattern::Chain(parts) => parts.iter().for_each(|part| self.renew_cells(part)),
            Pattern::Starred(part) => self.renew_cells(part),
            Pattern::Var(var) => self.renew_cell(*var),
            _ => {}
        }
    }

    fn renew_cell(&mut self, var: VarRef) {
        let VarRef::Local(index) = var else { return };
        let Some(cell) = self.cells[index] else { return };
        let old = self.load(cell);
        let zero = self.int(0);
        let new = self.new_cell(self.source.locals[index].ty, zero, false);
        self.store(cell, new);
        self.runtime_void(&rt::TUPLE_RELEASE, vec![old]);
    }

    /// The type of a cell, which is a tuple to the runtime.
    fn cell_type(ty: Type) -> Type {
        Type::tuple(vec![ty, Type::Bool])
    }

    /// Evaluates what a function value captures. The results are held.
    fn captures(&mut self, captures: &[Expr], types: &[typed::Captured]) -> Vec<Reg> {
        let mut out = Vec::new();
        for (capture, wanted) in captures.iter().zip(types) {
            let value = match capture.kind {
                ExprKind::Cell(VarRef::Local(index)) => {
                    let cell = self.load(self.cells[index].expect("the variable has a cell"));
                    self.runtime_void(&rt::RETAIN, vec![cell]);
                    (cell, Self::cell_type(self.source.locals[index].ty))
                }
                _ => (self.expr_as(capture, wanted.ty), wanted.ty),
            };
            self.hold(value);
            out.push(value.0);
        }
        out
    }

    /// Calls a function with evaluated arguments and captures, which are held.
    /// It gets ownership of all of them.
    fn call_target(&mut self, target: &typed::Target, values: &[Reg], args: &[Expr], captures: Vec<Reg>, ty: Type) -> Reg {
        let mut all = self.pass(target.function, &target.passed, values, args, &captures);
        all.extend(captures);
        self.call(target.function, all, ty)
    }

    fn call_value(&mut self, expr: &Expr, callee: &Expr, targets: &[(Vec<usize>, typed::Target)], args: &[Expr]) -> Reg {
        if let (ExprKind::Function { function, captures }, [(_, target)]) = (&callee.kind, targets) {
            // The function is known, so no value of it is needed.
            let captures = self.captures(captures, &self.program.values[*function].captures);
            let values = self.exprs(args);
            self.call_line = expr.pos.line;
            return self.call_target(target, &values, args, captures, expr.ty);
        }
        let later: Vec<&Expr> = args.iter().collect();
        let callee = self.operand_before(callee, &later);
        let values = self.exprs(args);
        self.call_line = expr.pos.line;
        let (exists, missing) = (self.new_block(), self.new_block());
        let (lhs, rhs) = (callee.value.0, self.int(0));
        let condition = self.define(|dst| Instruction::IntCompare { dst, op: CompareOp::Ne, lhs, rhs });
        self.branch(condition, if targets.is_empty() { missing } else { exists }, missing);
        self.current = missing;
        let line = self.int(expr.pos.line as i64);
        self.runtime_void(&rt::NOT_CALLABLE, vec![line]);
        self.failed();
        self.current = exists;
        if targets.is_empty() {
            // Nothing jumps here.
            values.iter().for_each(|value| self.unhold(*value));
            self.unhold(callee.value.0);
            return self.zero(machine_type(expr.ty));
        }
        let first = self.program.classes.len();
        let numbered: Vec<_> = targets
            .iter()
            .map(|(functions, target)| (functions.iter().map(|f| f + first).collect(), (functions[0], target)))
            .collect();
        let call = |s: &mut Self, (function, target): &(usize, &typed::Target)| {
            let mut captures = Vec::new();
            for (index, capture) in s.program.values[*function].captures.iter().enumerate() {
                let address = s.define(|dst| Instruction::TupleItem { dst, tuple: callee.value.0, index });
                captures.push(if capture.cell {
                    let cell = s.define(|dst| Instruction::LoadItem { dst, address, ty: Ty::Ptr });
                    s.runtime_void(&rt::RETAIN, vec![cell]);
                    s.hold((cell, Self::cell_type(capture.ty)));
                    cell
                } else {
                    let value = s.load_item(address, capture.ty);
                    s.retain((value, capture.ty));
                    s.hold((value, capture.ty));
                    value
                });
            }
            s.call_target(target, &values, args, captures, expr.ty)
        };
        let result = self.by_class(callee.value.0, expr.ty, &numbered, true, call, "", expr.pos);
        values.iter().for_each(|value| self.unhold(*value));
        self.done(callee);
        result
    }

    // ---- Building blocks ----

    fn reg(&mut self) -> Reg {
        self.registers += 1;
        Reg(self.registers - 1)
    }

    fn new_local(&mut self, ty: Ty) -> LocalId {
        self.locals.push(ty);
        LocalId(self.locals.len() as u32 - 1)
    }

    fn new_block(&mut self) -> BlockId {
        self.blocks.push((Vec::new(), None));
        BlockId(self.blocks.len() as u32 - 1)
    }

    fn emit(&mut self, instruction: Instruction) {
        self.blocks[self.current.0 as usize].0.push(instruction);
    }

    /// Emits an instruction that defines a new register.
    fn define(&mut self, make: impl FnOnce(Reg) -> Instruction) -> Reg {
        let dst = self.reg();
        self.emit(make(dst));
        dst
    }

    fn terminated(&self) -> bool {
        self.blocks[self.current.0 as usize].1.is_some()
    }

    /// Ends the current block, unless `break` or the like already did.
    fn terminate(&mut self, terminator: Terminator) {
        self.blocks[self.current.0 as usize].1.get_or_insert(terminator);
    }

    fn branch(&mut self, condition: Reg, then_block: BlockId, else_block: BlockId) {
        self.terminate(Terminator::Branch { condition, then_block, else_block });
    }

    /// Falls through into `block` and continues there.
    fn enter(&mut self, block: BlockId) {
        self.terminate(Terminator::Jump(block));
        self.current = block;
    }

    fn int(&mut self, value: i64) -> Reg {
        self.define(|dst| Instruction::ConstInt { dst, value })
    }

    fn bool(&mut self, value: bool) -> Reg {
        self.define(|dst| Instruction::ConstBool { dst, value })
    }

    fn string(&mut self, text: &str) -> Reg {
        self.constant(Constant::Text(text.to_string()))
    }

    fn constant(&mut self, constant: Constant) -> Reg {
        let index = self.strings.iter().position(|s| *s == constant).unwrap_or_else(|| {
            self.strings.push(constant);
            self.strings.len() - 1
        });
        self.define(|dst| Instruction::ConstStr { dst, value: StringId(index as u32) })
    }

    fn load(&mut self, local: LocalId) -> Reg {
        self.define(|dst| Instruction::LoadLocal { dst, local })
    }

    fn store(&mut self, local: LocalId, src: Reg) {
        self.emit(Instruction::StoreLocal { local, src });
    }

    /// Any value of a type, where its contents do not matter.
    fn zero(&mut self, ty: Ty) -> Reg {
        match ty {
            Ty::I64 => self.int(0),
            Ty::F64 => self.define(|dst| Instruction::ConstFloat { dst, value: 0.0 }),
            Ty::Bool => self.bool(false),
            Ty::Ptr => self.define(|dst| Instruction::ConstNull { dst }),
        }
    }

    /// Calls a runtime function that returns a value.
    fn runtime(&mut self, function: &'static RuntimeFn, args: Vec<Reg>) -> Reg {
        let result = self.define(|dst| Instruction::CallRuntime { dst: Some(dst), function, args });
        if function.raises {
            self.check_raised();
        }
        result
    }

    fn runtime_void(&mut self, function: &'static RuntimeFn, args: Vec<Reg>) {
        self.emit(Instruction::CallRuntime { dst: None, function, args });
        if function.raises {
            self.check_raised();
        }
    }

    /// Notes the line of a call from the program to a library module, for the
    /// errors that happen there.
    fn enter_library(&mut self, function: usize, line: u32) {
        if self.program.functions[function].library && !self.source.library {
            let line = self.int(line as i64);
            self.runtime_void(&rt::LIBRARY_CALL, vec![line]);
        }
    }

    /// Calls a compiled function, which takes over the arguments. The result
    /// has the type `ty`.
    fn call(&mut self, function: usize, args: Vec<Reg>, ty: Type) -> Reg {
        self.checkpoint();
        args.iter().for_each(|arg| self.unhold(*arg));
        self.enter_library(function, self.call_line);
        let result = self.define(|dst| Instruction::Call { dst, function: FuncId(function as u32), args });
        self.check_raised();
        self.checkpoint();
        // A function that always raises an exception can stand for any other, and
        // seems to return None.
        self.convert((result, self.program.functions[function].ret), ty)
    }

    /// Evaluates expressions one after the other. Their values are owned, and
    /// held.
    fn exprs(&mut self, exprs: &[Expr]) -> Vec<Reg> {
        let mut values = Vec::new();
        for expr in exprs {
            let value = self.expr(expr);
            self.hold((value, expr.ty));
            values.push(value);
        }
        values
    }

    /// Like [`Self::runtime`], with the source line as an extra argument.
    fn runtime_line(&mut self, function: &'static RuntimeFn, mut args: Vec<Reg>, pos: Pos) -> Reg {
        args.push(self.int(pos.line as i64));
        self.runtime(function, args)
    }

    // ---- Reference counting ----

    fn release(&mut self, (value, ty): Value) {
        match ty.some() {
            Type::Big => self.runtime_void(&rt::BIG_RELEASE, vec![value]),
            Type::Str | Type::Bytes | Type::Complex => self.runtime_void(&rt::RELEASE, vec![value]),
            Type::List(_) => self.runtime_void(&rt::LIST_RELEASE, vec![value]),
            Type::Dict(..) => self.runtime_void(&rt::DICT_RELEASE, vec![value]),
            Type::Set(_) | Type::Frozen(_) => self.runtime_void(&rt::SET_RELEASE, vec![value]),
            Type::Tuple(_) | Type::Row(_) => self.runtime_void(&rt::TUPLE_RELEASE, vec![value]),
            Type::Class(_) | Type::Function(_) => self.runtime_void(&rt::OBJECT_RELEASE, vec![value]),
            Type::View(..) => self.runtime_void(&rt::DICT_RELEASE, vec![value]),
            Type::Iterator(_) | Type::Coroutine(_) => self.runtime_void(&rt::GENERATOR_RELEASE, vec![value]),
            Type::Task(_) => self.runtime_void(&rt::TASK_RELEASE, vec![value]),
            Type::Mixed(_) | Type::Json | Type::Nested(_) => self.runtime_void(&rt::MIXED_RELEASE, vec![value]),
            _ => {}
        }
    }

    fn retain(&mut self, (value, ty): Value) {
        if ty.is_nullable() {
            self.runtime_void(&rt::OBJECT_RETAIN, vec![value]);
        } else if ty.some() == Type::Big {
            self.runtime_void(&rt::BIG_RETAIN, vec![value]);
        } else if let (Type::Optional(_), true) = (ty, ty.is_heap()) {
            self.runtime_void(&rt::RETAIN_OR_NONE, vec![value]);
        } else if ty.is_heap() {
            self.runtime_void(&rt::RETAIN, vec![value]);
        }
    }

    /// Evaluates an expression whose value is only looked at.
    fn operand(&mut self, expr: &Expr) -> Operand {
        self.operand_before(expr, &[])
    }

    /// Like [`Self::operand`], for a value that is used only after the
    /// expressions in `later` have been evaluated.
    fn operand_before(&mut self, expr: &Expr, later: &[&Expr]) -> Operand {
        self.within(expr, |s| s.operand_value(expr, later))
    }

    fn operand_value(&mut self, expr: &Expr, later: &[&Expr]) -> Operand {
        self.operand_unless(false, expr, later)
    }

    /// Like [`Self::operand_before`]. If `hooks` is set, the use of the value may
    /// call methods of the program, which can change globals and lists.
    fn operand_unless(&mut self, hooks: bool, expr: &Expr, later: &[&Expr]) -> Operand {
        let operand = self.borrowed(hooks, expr, later);
        self.settle(expr, operand)
    }

    fn borrowed(&mut self, hooks: bool, expr: &Expr, later: &[&Expr]) -> Operand {
        let stable = !hooks && !later.iter().any(|e| self.has_effects(e));
        let (reg, owned) = match &expr.kind {
            ExprKind::Str(text) => (self.string(text), false),
            ExprKind::BigInt(digits) => (self.constant(Constant::Number(digits.clone())), false),
            ExprKind::Load { var, name, checked }
                if stable || (!self.is_shared(*var) && !later.iter().any(|e| reaches(e, *var, false))) =>
            {
                (self.load_variable(*var, name, *checked, expr.pos), false)
            }
            ExprKind::Index { base, index } if base.ty == Type::Str => {
                let text = self.operand_before(base, &[index]);
                let index = self.int_value(index);
                let result = self.runtime_line(&rt::STR_INDEX, vec![text.value.0, index], expr.pos);
                self.done(text);
                (result, true)
            }
            ExprKind::Index { base, index } if base.ty == Type::Bytes => {
                let data = self.operand_before(base, &[index]);
                let index = self.int_value(index);
                let result = self.runtime_line(&rt::BYTES_INDEX, vec![data.value.0, index], expr.pos);
                self.done(data);
                (result, false)
            }
            ExprKind::Index { base, index } => {
                let mut after_base: Vec<&Expr> = vec![index];
                after_base.extend(later);
                let calls = base.ty.key().has_hooks();
                let container = self.operand_unless(calls, base, &after_base);
                let at = self.key(base.ty, index, &[]);
                let address = self.item_address(container.value, at.value, false, expr.pos);
                let item = self.load_item(address, expr.ty);
                let owned = expr.ty.is_heap() && (container.owned || !stable);
                if owned {
                    self.retain((item, expr.ty));
                }
                self.done(at);
                self.done(container);
                (item, owned)
            }
            ExprKind::Attribute { object, field: Some(field), .. } if !self.program.fields[field.id].checked => {
                let object = self.operand_before(object, later);
                // It can be read together with class variables of another type.
                let field_type = self.program.fields[field.id].ty;
                let item = self.load_attribute(object.value.0, *field, field_type);
                if field_type.some() != expr.ty.some() && (field_type.is_mixed() || expr.ty.is_mixed()) {
                    // The converted value is a new object.
                    self.retain((item, field_type));
                    self.done(object);
                    let item = self.convert((item, field_type), expr.ty);
                    let owned = expr.ty.is_heap();
                    if owned {
                        self.hold((item, expr.ty));
                    }
                    return Operand { value: (item, expr.ty), owned };
                }
                let item = self.convert_simple((item, field_type), expr.ty);
                let owned = expr.ty.is_heap() && (object.owned || !stable);
                if owned {
                    self.retain((item, expr.ty));
                }
                self.done(object);
                (item, owned)
            }
            ExprKind::Attribute { object, .. } => {
                let object = self.operand(object);
                let result = self.read_attribute(object.value.0, expr);
                self.done(object);
                (result, expr.ty.is_heap())
            }
            ExprKind::Require { object, name, classes } => {
                let object = self.operand_unless(!stable, object, &[]);
                self.require(object.value.0, name, classes.as_deref(), expr.pos);
                (object.value.0, object.owned)
            }
            ExprKind::Unwrap { value, message } => {
                let operand = self.operand_unless(!stable, value, &[]);
                let inside = self.not_none(operand.value, message, expr.pos);
                (inside.0, operand.owned)
            }
            ExprKind::Cast { value, message } => {
                let operand = self.operand_unless(!stable, value, &[]);
                return self.cast(operand, expr.ty, message, expr.pos);
            }
            ExprKind::TupleItem { base, index } => {
                let tuple = self.operand_before(base, later);
                let address =
                    self.define(|dst| Instruction::TupleItem { dst, tuple: tuple.value.0, index: *index });
                let item = self.load_item(address, expr.ty);
                let owned = expr.ty.is_heap() && (tuple.owned || !stable);
                if owned {
                    self.retain((item, expr.ty));
                }
                self.done(tuple);
                (item, owned)
            }
            _ => (self.expr(expr), expr.ty.is_heap()),
        };
        if owned {
            self.hold((reg, expr.ty));
        }
        Operand { value: (reg, expr.ty), owned }
    }

    fn done(&mut self, operand: Operand) {
        if operand.owned {
            self.unhold(operand.value.0);
            self.release(operand.value);
        }
    }

    /// Releases what the function's variables own, just before it returns. The
    /// top-level code does the same for the globals.
    fn release_variables(&mut self, has_raised: bool) {
        let is_program = std::ptr::eq(self.source, &self.program.functions[0]) && !self.program.is_library;
        if is_program && self.plan.checkpoints == Checkpoints::All {
            let (first, last) = (self.int(0), self.int(1));
            self.runtime_void(&rt::FINISH, vec![first]);
            self.end_globals();
            self.runtime_void(&rt::FINISH, vec![last]);
        }
        let keeps = has_raised && !is_program && self.plan.checkpoints == Checkpoints::All;
        for (i, variable) in self.source.locals.iter().enumerate() {
            if let Some(cell) = self.cells[i] {
                let cell = self.load(cell);
                if keeps {
                    self.keep(cell, CELL_KIND);
                } else {
                    self.runtime_void(&rt::TUPLE_RELEASE, vec![cell]);
                }
            } else if variable.ty.is_heap() {
                let value = self.load(LocalId(i as u32));
                if keeps && finalizers::may_hold_objects(variable.ty) {
                    self.keep(value, kind(variable.ty));
                } else {
                    self.release((value, variable.ty));
                }
            }
        }
        if is_program {
            for (i, variable) in self.program.globals.iter().enumerate() {
                if variable.ty.is_heap() {
                    let value = self.read(VarRef::Global(i));
                    self.release((value, variable.ty));
                }
            }
        }
    }

    /// Compiles `var = var + a + b ...` for strings by moving the value out of
    /// the variable, so that it has one owner and can grow in place. Returns
    /// `None`, having emitted nothing, if the expression has another form.
    fn append_to(&mut self, var: VarRef, expr: &Expr) -> Option<Reg> {
        let mut parts: Vec<&Expr> = Vec::new();
        let mut first = expr;
        let (name, checked) = loop {
            match &first.kind {
                ExprKind::Load { var: loaded, name, checked }
                    if *loaded == var && !parts.is_empty() && matches!(first.ty, Type::Str | Type::Bytes) =>
                {
                    break (name, *checked);
                }
                ExprKind::Binary { left, op: BinaryOp::Add, right } if matches!(first.ty, Type::Str | Type::Bytes) && !touches(right, var) => {
                    parts.insert(0, right);
                    first = left;
                }
                _ => return None,
            }
        };
        if self.is_shared(var) && parts.iter().any(|part| self.has_effects(part)) {
            return None;
        }
        let mut target = self.load_variable(var, name, checked, first.pos);
        // Nothing can fail any more once the variable has lost its value.
        let operands: Vec<Operand> =
            (0..parts.len()).map(|i| self.operand_before(parts[i], &parts[i + 1..])).collect();
        for part in &operands {
            target = self.runtime(&rt::STR_APPEND, vec![target, part.value.0]);
        }
        for part in operands {
            self.done(part);
        }
        Some(target)
    }

    /// Appends to an owned string.
    fn append(&mut self, target: Reg, right: &Expr) -> Reg {
        self.hold((target, Type::Str));
        let right = self.operand(right);
        self.unhold(target);
        let result = self.runtime(&rt::STR_APPEND, vec![target, right.value.0]);
        self.done(right);
        result
    }

    // ---- Objects ----

    fn attribute_address(&mut self, object: Reg, field: Field) -> Reg {
        self.define(|dst| Instruction::TupleItem { dst, tuple: object, index: field.slot })
    }

    fn load_attribute(&mut self, object: Reg, field: Field, ty: Type) -> Reg {
        let address = self.attribute_address(object, field);
        self.load_item(address, ty)
    }

    /// Reads an attribute that the object may not have. The result is owned.
    fn read_attribute(&mut self, object: Reg, expr: &Expr) -> Reg {
        let ExprKind::Attribute { name, field, defaults, .. } = &expr.kind else { unreachable!("only for attributes") };
        let class_variable = |s: &mut Self| {
            let pick = |s: &mut Self, value: &Expr| s.expr_as(value, expr.ty);
            s.by_class(object, expr.ty, defaults, false, pick, name, expr.pos)
        };
        let Some(field) = *field else { return class_variable(self) };
        let own = |s: &mut Self| {
            let ty = s.program.fields[field.id].ty;
            let value = s.load_attribute(object, field, ty);
            s.retain((value, ty));
            s.convert((value, ty), expr.ty)
        };
        if !self.program.fields[field.id].checked {
            return own(self);
        }
        let slot = self.int(field.slot as i64);
        let has = self.runtime(&rt::OBJECT_HAS, vec![object, slot]);
        self.choose(has, expr.ty, own, class_variable)
    }

    /// Stores an owned value in an attribute.
    fn store_attribute(&mut self, object: Reg, field: Field, value: Value) {
        let (ty, checked) = (self.program.fields[field.id].ty, self.program.fields[field.id].checked);
        if self.program.fields[field.id].is_weak {
            return self.store_weakly(object, field, value);
        }
        let src = self.convert(value, ty);
        let address = self.attribute_address(object, field);
        let old = ty.is_heap().then(|| self.load_item(address, ty));
        self.emit(Instruction::StoreItem { address, src });
        if checked {
            let slot = self.int(field.slot as i64);
            self.runtime_void(&rt::OBJECT_MARK, vec![object, slot]);
        }
        self.note_order(&rt::OBJECT_ORDER, object, field);
        if let Some(old) = old {
            self.release((old, ty));
        }
    }

    /// Keeps the order of the attributes, if the program can ask for it.
    fn note_order(&mut self, function: &'static RuntimeFn, object: Reg, field: Field) {
        if let Some(slot) = self.program.fields[field.id].order {
            let (slot, mark) = (self.int(slot as i64), self.int(typed::order_mark(field.id) as i64));
            self.runtime_void(function, vec![object, slot, mark]);
        }
    }

    /// Reports that an object has no attribute or method `name`.
    fn no_attribute(&mut self, object: Reg, name: &str, pos: Pos) {
        let name = self.string(name);
        let line = self.int(pos.line as i64);
        self.runtime_void(&rt::NO_ATTRIBUTE, vec![object, name, line]);
        self.failed();
    }

    /// Goes to `then_block` if the object's class is one of `classes`, and
    /// otherwise on. The object must not be None.
    fn test_class(&mut self, class: Reg, classes: &[usize], then_block: BlockId) {
        for id in classes {
            let rhs = self.int(*id as i64);
            let found = self.define(|dst| Instruction::IntCompare { dst, op: CompareOp::Eq, lhs: class, rhs });
            let next = self.new_block();
            self.branch(found, then_block, next);
            self.current = next;
        }
    }

    /// Fails unless the object is not None and its class is one of `classes`.
    fn require(&mut self, object: Reg, name: &str, classes: Option<&[usize]>, pos: Pos) {
        let (fine, wrong) = (self.new_block(), self.new_block());
        let zero = self.int(0);
        let exists = self.define(|dst| Instruction::IntCompare { dst, op: CompareOp::Ne, lhs: object, rhs: zero });
        if let Some(classes) = classes {
            let test = self.new_block();
            self.branch(exists, test, wrong);
            self.current = test;
            let class = self.list_len(object);
            self.test_class(class, classes, fine);
            self.terminate(Terminator::Jump(wrong));
        } else {
            self.branch(exists, fine, wrong);
        }
        self.current = wrong;
        self.no_attribute(object, name, pos);
        self.current = fine;
    }

    /// Evaluates the case for the object's class into a common register. If the
    /// cases are not `complete`, other classes lack the attribute `name`.
    #[allow(clippy::too_many_arguments)]
    fn by_class<T>(
        &mut self,
        object: Reg,
        ty: Type,
        cases: &[(Vec<usize>, T)],
        complete: bool,
        pick: impl Fn(&mut Self, &T) -> Reg,
        name: &str,
        pos: Pos,
    ) -> Reg {
        let result = self.new_local(machine_type(ty));
        let end = self.new_block();
        let class = self.list_len(object);
        for (i, (classes, case)) in cases.iter().enumerate() {
            let body = self.new_block();
            let last = complete && i + 1 == cases.len();
            if last {
                self.terminate(Terminator::Jump(body));
            } else {
                self.test_class(class, classes, body);
            }
            let next = self.current;
            self.current = body;
            let value = self.branch_held(|s| pick(s, case));
            self.store(result, value);
            self.terminate(Terminator::Jump(end));
            self.current = next;
        }
        if !self.terminated() {
            self.no_attribute(object, name, pos);
        }
        self.current = end;
        self.load(result)
    }

    // ---- Lists ----

    fn list_item(&mut self, list: Reg, index: Reg, write: bool, pos: Pos) -> Reg {
        let target = self.noting_at(pos);
        self.define(|dst| Instruction::ListItem { dst, list, index, write, line: pos.line, target, positive: false, parts: None })
    }

    fn load_item(&mut self, address: Reg, ty: Type) -> Reg {
        self.define(|dst| Instruction::LoadItem { dst, address, ty: machine_type(ty) })
    }

    /// The address of a list item or dict value. Writing to a dict adds the key
    /// if necessary; the new value is then 0.
    fn item_address(&mut self, container: Value, at: Value, write: bool, pos: Pos) -> Reg {
        let Type::Dict(..) = container.1 else {
            let index = self.to_int(at);
            return self.list_item(container.0, index, write, pos);
        };
        // Tuples have been converted already, see `key`.
        let src = self.convert_simple(at, container.1.key());
        let key = self.define(|dst| Instruction::ToItem { dst, src });
        if write {
            let address = self.runtime(&rt::DICT_SLOT, vec![container.0, key]);
            self.check_key(container.1);
            address
        } else {
            self.runtime_line(&rt::DICT_ITEM, vec![container.0, key], pos)
        }
    }

    /// Follows calls that look for a key in a value of type `ty`. Only objects
    /// have methods that can fail.
    fn check_key(&mut self, ty: Type) {
        if ty.key().has_hooks() {
            self.check_raised();
        }
    }

    /// Raises an error if this is a copy of `object.__dict__`, which is about to change.
    /// Programs without such copies need no check.
    fn check_lock(&mut self, container: Value, pos: Pos) {
        if self.program.locks_dicts && matches!(container.1, Type::Dict(..)) {
            self.runtime_line(&rt::DICT_CHECK_LOCK, vec![container.0], pos);
        }
    }

    /// Puts an owned value into a list or dict in place of another.
    fn replace_item(&mut self, container: Value, at: Value, value: Value, pos: Pos) {
        self.at = pos;
        self.unhold(value.0);
        let value = (self.convert(value, container.1.item()), container.1.item());
        self.hold(value);
        let address = self.item_address(container, at, true, pos);
        self.unhold(value.0);
        let ty = container.1.item();
        let old = ty.is_heap().then(|| self.load_item(address, ty));
        self.emit(Instruction::StoreItem { address, src: value.0 });
        if let Some(old) = old {
            self.release((old, ty));
        }
    }

    /// A conversion that does not affect who owns a value.
    fn convert_simple(&mut self, value: Value, to: Type) -> Reg {
        if let (true, false) = (value.1.some().is_tuple(), value.1 == to) { value.0 } else { self.convert(value, to) }
    }

    /// Evaluates the index or key of a list, dict or string.
    fn key(&mut self, container: Type, index: &Expr, later: &[&Expr]) -> Operand {
        match container {
            Type::Dict(key, _) => self.operand_as(key.has_hooks(), index, *key, later),
            _ => self.operand_before(index, later),
        }
    }

    /// Adds an owned value to a list.
    fn push(&mut self, list: Reg, src: Reg) {
        let item = self.define(|dst| Instruction::ToItem { dst, src });
        self.runtime_void(&rt::LIST_APPEND, vec![list, item]);
    }

    fn list_len(&mut self, list: Reg) -> Reg {
        self.define(|dst| Instruction::ListLen { dst, list })
    }

    // ---- Statements ----

    fn block(&mut self, body: &'a [Stmt]) {
        // What came before could be a condition, or assign the variable of a loop.
        self.checkpoint();
        for stmt in body {
            if self.terminated() {
                return; // The rest cannot be reached.
            }
            self.statement(stmt);
            self.after_statement(stmt);
        }
    }

    fn statement(&mut self, stmt: &'a Stmt) {
        self.spot = 0;
        match stmt {
            Stmt::Expr(expr) => {
                let value = self.operand(expr);
                self.done(value);
            }
            Stmt::Assign { var, value } => {
                if let Some(value) = self.append_to(*var, value) {
                    self.assign(*var, value);
                    return;
                }
                let ty = self.variable_type(*var);
                self.renewed = ty.is_mixed().then_some(*var);
                let new = self.expr_as(value, ty);
                self.replace(*var, (new, ty));
            }
            Stmt::AssignIndex { base, index, value } => {
                // Python evaluates the value first.
                let new = self.expr(value);
                self.store_item(base, index, (new, value.ty));
            }
            Stmt::UpdateIndex { base, index, value } => {
                let hooks = base.ty.key().has_hooks();
                let container = self.operand_unless(hooks, base, &[index, value]);
                let at = self.key(base.ty, index, &[value]);
                self.check_lock(container.value, value.pos);
                let address = self.item_address(container.value, at.value, false, value.pos);
                let item = self.load_item(address, base.ty.item());
                self.retain((item, base.ty.item()));
                self.item = Some(item);
                let new = self.expr(value);
                // The item is looked up again: the container may have changed.
                self.replace_item(container.value, at.value, (new, value.ty), value.pos);
                self.done(at);
                self.done(container);
            }
            Stmt::AssignAttribute { object, field, value } => {
                let new = self.expr(value);
                self.hold((new, value.ty));
                let object = self.operand(object);
                self.unhold(new);
                self.at = value.pos;
                self.store_attribute(object.value.0, *field, (new, value.ty));
                self.done(object);
            }
            Stmt::UpdateAttribute { target, value } => {
                let ExprKind::Attribute { object, name, field: Some(field), .. } = &target.kind else {
                    unreachable!("only attributes that can be assigned are updated")
                };
                let object = self.operand_before(object, &[value]);
                let appended = match &value.kind {
                    ExprKind::Binary { left, op: BinaryOp::Add, right }
                        if matches!(left.kind, ExprKind::Item)
                            && matches!(target.ty, Type::Str | Type::Bytes)
                            && !self.program.fields[field.id].checked
                            && !self.has_effects(right)
                            && avoids_attribute(right, name) => Some(right),
                    _ => None,
                };
                if let Some(right) = appended {
                    // Take the string out of the object, so that it has one
                    // owner and can grow in place.
                    let right = self.operand(right);
                    let item = self.load_attribute(object.value.0, *field, target.ty);
                    let new = self.runtime(&rt::STR_APPEND, vec![item, right.value.0]);
                    let address = self.attribute_address(object.value.0, *field);
                    self.emit(Instruction::StoreItem { address, src: new });
                    self.done(right);
                    self.done(object);
                    return;
                }
                let item = self.read_attribute(object.value.0, target);
                self.item = Some(item);
                let new = self.expr(value);
                self.at = value.pos;
                self.store_attribute(object.value.0, *field, (new, value.ty));
                self.done(object);
            }
            Stmt::Extend { target, value }
                if !matches!(target.kind, ExprKind::Unwrap { .. })
                    && (self.has_effects(value) || matches!(target.kind, ExprKind::Attribute { .. })) =>
            {
                // Python assigns the extended list back to the target. That
                // shows if evaluating `value` has put another one there.
                let ty = target.ty;
                let extend = |s: &mut Self, list: Reg| {
                    s.hold((list, ty));
                    let other = s.operand(value);
                    s.unhold(list);
                    s.runtime_void(&rt::LIST_EXTEND, vec![list, other.value.0]);
                    s.done(other);
                };
                match &target.kind {
                    ExprKind::Load { var, .. } => {
                        let list = self.expr(target);
                        extend(self, list);
                        self.replace(*var, (list, ty));
                    }
                    ExprKind::Index { base, index } => {
                        let outer = self.operand_before(base, &[index, value]);
                        let at = self.key(base.ty, index, &[value]);
                        let address = self.item_address(outer.value, at.value, false, target.pos);
                        let list = self.load_item(address, ty);
                        self.retain((list, ty));
                        extend(self, list);
                        self.replace_item(outer.value, at.value, (list, ty), target.pos);
                        self.done(at);
                        self.done(outer);
                    }
                    ExprKind::Attribute { object, field: Some(field), .. } => {
                        let object = self.operand_before(object, &[value]);
                        let list = self.read_attribute(object.value.0, target);
                        extend(self, list);
                        self.store_attribute(object.value.0, *field, (list, ty));
                        self.done(object);
                    }
                    // The list in a value of several types stays where it is.
                    ExprKind::Cast { .. } | ExprKind::Unwrap { .. } => {
                        let list = self.expr(target);
                        extend(self, list);
                        self.release((list, ty));
                    }
                    _ => unreachable!("only variables, items and attributes are extended"),
                }
            }
            Stmt::Extend { target, value } => {
                let list = self.operand_before(target, &[value]);
                let other = self.operand(value);
                self.runtime_void(&rt::LIST_EXTEND, vec![list.value.0, other.value.0]);
                self.done(other);
                self.done(list);
            }
            Stmt::Return(value) => {
                let value = match value {
                    Some(value) => (self.expr(value), value.ty),
                    None => (self.int(0), Type::None),
                };
                self.return_value(value);
            }
            Stmt::Continue => {
                let target = *self.loops.last().unwrap();
                self.jump_out(target, target.next);
            }
            Stmt::Break => {
                let target = *self.loops.last().unwrap();
                self.jump_out(target, target.end);
            }
            Stmt::Raise { value, cause, pos } => self.raise(value.as_ref(), cause.as_ref(), *pos),
            Stmt::Try { body, handlers, else_body, finally_body } => {
                self.try_statement(body, handlers, else_body, finally_body);
            }
            Stmt::With { enter, body, exit, kind, error } => self.with_statement(enter, body, exit, *kind, *error),
            Stmt::If { condition, body, else_body } => {
                let condition = self.expr(condition);
                let (then_block, else_block, end) = (self.new_block(), self.new_block(), self.new_block());
                self.branch(condition, then_block, else_block);
                self.current = then_block;
                self.block(body);
                self.terminate(Terminator::Jump(end));
                self.current = else_block;
                self.block(else_body);
                self.enter(end);
            }
            Stmt::While { condition, body, else_body } => {
                let (header, body_block, else_block, end) =
                    (self.new_block(), self.new_block(), self.new_block(), self.new_block());
                self.enter(header);
                let condition = self.expr(condition);
                self.branch(condition, body_block, else_block);
                self.current = body_block;
                self.loop_body(body, header, end);
                self.current = else_block;
                self.block(else_body);
                self.enter(end);
            }
            Stmt::For { pattern, iterable, body, else_body } => {
                self.iterate(pattern, iterable, &mut |s| s.block(body), &mut |s| s.block(else_body));
            }
            Stmt::Delete { var, name, checked, pos } => {
                let old = self.load_variable(*var, name, *checked, *pos);
                self.unassign(*var);
                let ty = self.variable_type(*var);
                self.release((old, ty));
            }
            Stmt::DeleteAttribute { object, field, name, pos } => {
                let object = self.operand(object);
                let (slot, text, line) = (self.int(field.slot as i64), self.string(name), self.int(pos.line as i64));
                self.runtime_void(&rt::OBJECT_UNMARK, vec![object.value.0, slot, text, line]);
                self.note_order(&rt::OBJECT_UNORDER, object.value.0, *field);
                let ty = self.program.fields[field.id].ty;
                if ty.is_heap() {
                    let address = self.attribute_address(object.value.0, *field);
                    let old = self.load_item(address, ty);
                    let src = self.define(|dst| Instruction::ConstNull { dst });
                    self.emit(Instruction::StoreItem { address, src });
                    self.release((old, ty));
                }
                self.done(object);
            }
            Stmt::Unpack { pattern, value } => {
                let value = self.pending(pattern, value);
                self.store_pattern(pattern, value);
            }
        }
    }

    // ---- Tuples ----

    /// Loads items of a tuple with the given item types. They are owned.
    fn tuple_items(&mut self, tuple: Reg, types: &[Type], indexes: impl Iterator<Item = usize>) -> Vec<Value> {
        indexes
            .map(|index| {
                let address = self.define(|dst| Instruction::TupleItem { dst, tuple, index });
                let item = (self.load_item(address, types[index]), types[index]);
                self.retain(item);
                item
            })
            .collect()
    }

    /// Makes a list out of owned values.
    fn list(&mut self, items: Vec<Value>, item_type: Type) -> Reg {
        let (kind, len) = (self.int(kind(item_type)), self.int(items.len() as i64));
        let list = self.runtime(&rt::LIST_NEW, vec![kind, len]);
        for (item, _) in items {
            self.push(list, item);
        }
        list
    }

    /// Turns the evaluated arguments of a call into one value per parameter.
    /// `captures` are what the function value carries along.
    /// Both are held.
    fn pass(&mut self, function: usize, passed: &[Passed], values: &[Reg], args: &[Expr], captures: &[Reg]) -> Vec<Reg> {
        let callee = &self.program.functions[function];
        let count = passed.iter().filter(|passed| !matches!(passed, Passed::Check(_))).count();
        // What a method that is a value belongs to comes last, like captures.
        let captured = callee.captures.max(captures.len());
        // The object of a new object is not among the arguments.
        let first = callee.params - captured - count;
        let mut out = Vec::new();
        let has_defaults = passed.iter().any(|passed| matches!(passed, Passed::Default(_)));
        let mut carried = Vec::new();
        for (value, local) in captures.iter().zip(&callee.locals[callee.params - callee.captures..]).filter(|_| has_defaults) {
            let place = self.new_local(if local.cell { Ty::Ptr } else { machine_type(local.ty) });
            self.store(place, *value);
            carried.push(place);
        }
        let outer = std::mem::replace(&mut self.carried, carried);
        for passed in passed {
            let wanted = callee.locals.get(first + out.len()).map_or(Type::Unknown, |local| local.ty);
            out.push(match passed {
                Passed::Arg(i) => self.convert_held((values[*i], args[*i].ty), wanted, args[*i].pos),
                Passed::Default(value) => {
                    let reg = self.exprs(std::slice::from_ref(value))[0];
                    self.convert_held((reg, value.ty), wanted, value.pos)
                }
                Passed::Captured(i, ty) => {
                    // Two references are held then, which takes two registers.
                    let local = self.new_local(machine_type(*ty));
                    self.store(local, captures[*i]);
                    let value = self.load(local);
                    self.retain((value, *ty));
                    self.hold((value, *ty));
                    self.convert_held((value, *ty), wanted, Pos::default())
                }
                Passed::Tuple(items) => {
                    let items: Vec<Value> = items.iter().map(|i| (values[*i], args[*i].ty)).collect();
                    let ty = Type::tuple(items.iter().map(|item| item.1).collect());
                    items.iter().for_each(|item| self.unhold(item.0));
                    let tuple = self.tuple(items);
                    self.hold((tuple, ty));
                    self.convert_held((tuple, ty), wanted, args.first().map_or(Pos::default(), |arg| arg.pos))
                }
                Passed::Row { items, rest } => {
                    let reg = self.exprs(std::slice::from_ref(rest))[0];
                    let end = self.convert_held((reg, rest.ty), wanted, rest.pos);
                    if items.is_empty() {
                        out.push(end);
                        continue;
                    }
                    let item = wanted.item();
                    let start: Vec<Value> = items.iter().map(|i| (self.convert_held((values[*i], args[*i].ty), item, args[*i].pos), item)).collect();
                    start.iter().for_each(|item| self.unhold(item.0));
                    let ty = Type::tuple(vec![item; start.len()]);
                    let start = self.tuple(start);
                    let kind = self.int(kind(item));
                    let all = self.runtime_line(&rt::TUPLE_CONCAT, vec![start, end, kind], rest.pos);
                    self.unhold(end);
                    self.release((end, wanted));
                    self.release((start, ty));
                    self.hold((all, wanted));
                    all
                }
                Passed::Check(check) => {
                    self.expr(check);
                    continue;
                }
                Passed::Dict { items, value, rest } => {
                    let ty = Type::dict(Type::Str, *value);
                    let (kind, len) = (self.int(dict_kind(ty)), self.int(items.len() as i64));
                    let dict = self.runtime(&rt::DICT_NEW, vec![kind, len]);
                    self.hold((dict, ty));
                    for (name, i) in items {
                        let key = Expr { kind: ExprKind::Str(name.clone()), ty: Type::Str, pos: args[*i].pos };
                        let key = self.operand(&key);
                        self.replace_item((dict, ty), key.value, (values[*i], args[*i].ty), args[*i].pos);
                        self.done(key);
                    }
                    if let Some((rest, names)) = rest {
                        let rest = self.operand(rest);
                        let names = self.string(names);
                        self.runtime_void(&rt::DICT_ADD_REST, vec![dict, rest.value.0, names]);
                        self.done(rest);
                    }
                    dict
                }
            });
        }
        self.carried = outer;
        out
    }

    /// Converts an owned value that is held. The result is held too.
    fn convert_held(&mut self, value: Value, to: Type, pos: Pos) -> Reg {
        if value.1 == to {
            return value.0;
        }
        self.unhold(value.0);
        self.at = pos;
        let result = self.convert(value, to);
        self.hold((result, to));
        result
    }

    /// Makes a tuple out of owned values.
    fn tuple(&mut self, items: Vec<Value>) -> Reg {
        let (kinds, len) = (self.string(&tuple_kinds(&items)), self.int(items.len() as i64));
        let tuple = self.runtime(&rt::TUPLE_NEW, vec![kinds, len]);
        for (index, (src, _)) in items.into_iter().enumerate() {
            let address = self.define(|dst| Instruction::TupleItem { dst, tuple, index });
            self.emit(Instruction::StoreItem { address, src });
        }
        tuple
    }

    /// The quotient and the rest, which the caller owns.
    fn divmod(&mut self, expr: &Expr, left: &Expr, right: &Expr) -> [Value; 2] {
        if let Type::Tuple([Type::Big, _]) = expr.ty {
            return self.big_divmod(expr, left, right);
        }
        let after = |ty: Type| if ty == Type::Big { Type::Float } else { ty };
        let lhs = (self.number(left), after(left.ty));
        let rhs = (self.number(right), after(right.ty));
        let ints = left.ty != Type::Float && right.ty != Type::Float;
        let (lhs, rhs) = if ints {
            (self.to_int(lhs), self.to_int(rhs))
        } else {
            (self.to_float(lhs), self.to_float(rhs))
        };
        if let (true, ExprKind::Int(divisor @ 1..)) = (ints, &right.kind) {
            let quotient = self.define(|dst| Instruction::IntFloorDivConst { dst, lhs, divisor: *divisor });
            let rest = self.define(|dst| Instruction::IntModConst { dst, lhs, divisor: *divisor });
            return [(quotient, Type::Int), (rest, Type::Int)];
        }
        let (ty, functions) = if ints {
            (Type::Int, [&rt::INT_FLOOR_DIV, &rt::INT_MOD])
        } else {
            (Type::Float, [&rt::FLOAT_FLOOR_DIV, &rt::FLOAT_MOD])
        };
        functions.map(|function| (self.runtime_line(function, vec![lhs, rhs], expr.pos), ty))
    }

    /// Evaluates a value for a pattern, without making a tuple that would be
    /// taken apart at once, as in `a, b = b, a`.
    fn pending(&mut self, pattern: &Pattern, value: &Expr) -> Pending {
        match (pattern, &value.kind) {
            (Pattern::Tuple(parts, _), ExprKind::Tuple(items)) if !parts.iter().any(Pattern::is_starred) => {
                Pending::Tuple(parts.iter().zip(items).map(|(part, item)| self.pending(part, item)).collect())
            }
            (Pattern::Tuple(parts, _), ExprKind::DivMod { left, right }) if parts.len() == 2 && !parts.iter().any(Pattern::is_starred) => {
                let items = self.divmod(value, left, right);
                items.iter().for_each(|item| self.hold(*item));
                Pending::Tuple(items.map(Pending::Value).into())
            }
            _ => {
                let value = (self.expr(value), value.ty);
                self.hold(value);
                Pending::Value(value)
            }
        }
    }

    /// Makes errors release what is pending.
    fn hold_pending(&mut self, pending: &Pending) {
        match pending {
            Pending::Value(value) => self.hold(*value),
            Pending::Tuple(items) => items.iter().for_each(|item| self.hold_pending(item)),
        }
    }

    /// Turns a pending value into an ordinary one.
    fn finish(&mut self, pending: Pending) -> Value {
        match pending {
            Pending::Value(value) => {
                self.unhold(value.0);
                value
            }
            Pending::Tuple(items) => {
                let items: Vec<Value> = items.into_iter().map(|item| self.finish(item)).collect();
                let ty = Type::tuple(items.iter().map(|(_, ty)| *ty).collect());
                (self.tuple(items), ty)
            }
        }
    }

    /// Assigns to a pattern, from left to right.
    fn store_pattern(&mut self, pattern: &Pattern, pending: Pending) {
        self.hold_pending(&pending);
        match (pattern, pending) {
            (Pattern::Starred(pattern), pending) => self.store_pattern(pattern, pending),
            (Pattern::Chain(patterns), pending) => {
                let value = self.finish(pending);
                self.hold(value);
                let local = self.new_local(machine_type(value.1));
                self.store(local, value.0);
                for pattern in patterns {
                    self.retain(value);
                    // Two references are held now, which takes two registers.
                    let copy = self.load(local);
                    self.store_pattern(pattern, Pending::Value((copy, value.1)));
                }
                self.unhold(value.0);
                self.release(value);
            }
            (Pattern::Tuple(..), Pending::Value(value)) if matches!(value.1, Type::Optional(_)) => {
                let Pattern::Tuple(_, pos) = pattern else { unreachable!("just checked") };
                let inside = self.not_none(value, "TypeError: cannot unpack non-iterable NoneType object", *pos);
                self.store_pattern(pattern, Pending::Value(inside));
            }
            (Pattern::Tuple(_, pos), Pending::Value(value)) if matches!(value.1, Type::Row(_)) => {
                let (kind, line) = (self.int(kind(value.1.item())), self.int(pos.line as i64));
                let list = self.runtime(&rt::TUPLE_TO_LIST, vec![value.0, kind, line]);
                self.unhold(value.0);
                self.release(value);
                self.store_pattern(pattern, Pending::Value((list, value.1.item().list())));
            }
            (Pattern::Tuple(parts, pos), pending) if parts.iter().any(Pattern::is_starred) => {
                self.at = *pos;
                let value = self.finish(pending);
                let star = parts.iter().position(Pattern::is_starred).expect("checked");
                let items = self.unpack_rest(value, star, parts.len() - star - 1, *pos);
                items.iter().for_each(|item| self.hold(*item));
                for (part, item) in parts.iter().zip(items) {
                    self.store_pattern(part, Pending::Value(item));
                }
            }
            (Pattern::Tuple(parts, _), Pending::Tuple(items)) => {
                for (part, item) in parts.iter().zip(items) {
                    self.store_pattern(part, item);
                }
            }
            (Pattern::Tuple(parts, pos), Pending::Value(value)) => {
                let items = self.unpack(value, parts.len(), *pos);
                items.iter().for_each(|item| self.hold(*item));
                for (part, item) in parts.iter().zip(items) {
                    self.store_pattern(part, Pending::Value(item));
                }
            }
            (Pattern::Var(var), pending) => {
                let value = self.finish(pending);
                self.replace(*var, value);
            }
            (Pattern::Call { var, call }, pending) => {
                let value = self.finish(pending);
                self.replace(*var, value);
                let result = self.operand(call);
                self.done(result);
            }
            (Pattern::Item { base, index }, pending) => {
                let value = self.finish(pending);
                self.store_item(base, index, value);
            }
            (Pattern::Attribute { object, field }, pending) => {
                let value = self.finish(pending);
                self.hold(value);
                let object = self.operand(object);
                self.unhold(value.0);
                self.store_attribute(object.value.0, *field, value);
                self.done(object);
            }
        }
    }

    /// Turns a string or bytes that will be taken apart into a list.
    fn characters(&mut self, (object, ty): Value) -> Value {
        let function = match ty {
            Type::Str => &rt::STR_CHARS,
            Type::Bytes => &rt::BYTES_ITEMS,
            _ => return (object, ty),
        };
        let list = self.runtime(function, vec![object]);
        self.unhold(object);
        self.release((object, ty));
        let list = (list, ty.item().list());
        self.hold(list);
        list
    }

    /// Takes an owned tuple, list or string apart into owned items.
    fn unpack(&mut self, value: Value, count: usize, pos: Pos) -> Vec<Value> {
        let (object, ty) = self.characters(value);
        let types = match ty {
            Type::Tuple(types) => types.to_vec(),
            _ => vec![ty.item(); count],
        };
        if let Type::List(_) = ty {
            let (count, line) = (self.int(count as i64), self.int(pos.line as i64));
            self.runtime_void(&rt::LIST_UNPACK, vec![object, count, line]);
        }
        self.unhold(object);
        let mut items = Vec::new();
        for (index, item_type) in types.into_iter().enumerate() {
            let address = match ty {
                Type::Tuple(_) => self.define(|dst| Instruction::TupleItem { dst, tuple: object, index }),
                Type::List(_) => {
                    let index = self.int(index as i64);
                    self.list_item(object, index, false, pos)
                }
                // Only empty containers have items of unknown type.
                _ => {
                    items.push((self.int(0), Type::Unknown));
                    continue;
                }
            };
            let item = (self.load_item(address, item_type), item_type);
            self.retain(item);
            items.push(item);
        }
        self.release((object, ty));
        items
    }

    /// Like [`Self::unpack`], with a list of everything between the first
    /// `before` and the last `after` items.
    fn unpack_rest(&mut self, value: Value, before: usize, after: usize, pos: Pos) -> Vec<Value> {
        let (object, ty) = self.characters(value);
        let mut items = Vec::new();
        self.hold((object, ty));
        match ty {
            Type::Tuple(types) => {
                let end = types.len() - after;
                items = self.tuple_items(object, types, 0..types.len());
                let last = items.split_off(end);
                let rest = items.split_off(before);
                let item = rest.iter().try_fold(Type::Unknown, |common, (_, ty)| common.mix(*ty));
                let item = item.expect("the analyzer checks that the types agree");
                let rest = rest.into_iter().map(|value| (self.convert(value, item), item)).collect();
                items.push((self.list(rest, item), item.list()));
                items.extend(last);
            }
            Type::List(item) => {
                let (least, line) = (self.int((before + after) as i64), self.int(pos.line as i64));
                self.runtime_void(&rt::LIST_UNPACK_REST, vec![object, least, line]);
                // Negative indexes count from the end.
                let indexes = (0..before as i64).chain(-(after as i64)..0);
                for index in indexes {
                    let index = self.int(index);
                    let address = self.list_item(object, index, false, pos);
                    let value = (self.load_item(address, *item), *item);
                    self.retain(value);
                    items.push(value);
                }
                let lower = self.int(before as i64);
                let upper = self.int(if after == 0 { i64::MAX } else { -(after as i64) });
                let rest = self.runtime(&rt::LIST_SLICE, vec![object, lower, upper]);
                items.insert(before, (rest, ty));
            }
            // Only empty containers have items of unknown type.
            _ => items.extend((0..before + after + 1).map(|_| (self.int(0), Type::Unknown))),
        }
        self.unhold(object);
        self.release((object, ty));
        items
    }

    /// `base[index] = value`, for an owned value that is evaluated already.
    fn store_item(&mut self, base: &Expr, index: &Expr, value: Value) {
        self.hold(value);
        let hooks = base.ty.key().has_hooks();
        let container = self.operand_unless(hooks, base, &[index]);
        let at = self.key(base.ty, index, &[]);
        self.check_lock(container.value, base.pos);
        self.replace_item(container.value, at.value, value, base.pos);
        self.done(at);
        self.done(container);
    }

    // ---- Loops ----

    /// Compiles a loop, given what to put into its body and its `else`.
    fn iterate(
        &mut self,
        pattern: &Pattern,
        iterable: &Iterable,
        body: &mut dyn FnMut(&mut Self),
        else_body: &mut dyn FnMut(&mut Self),
    ) {
        let outer = self.unwinding.scopes.len();
        let mut cursor = self.cursor(iterable);
        let (header, else_block, end) = (self.new_block(), self.new_block(), self.new_block());
        self.enter(header);
        self.check(&mut cursor, else_block);
        let value = self.take(&cursor);
        self.store_pattern(pattern, value);
        self.enter_loop(header, end);
        body(self);
        self.loops.pop();
        self.terminate(Terminator::Jump(header));
        self.current = else_block;
        else_body(self);
        self.enter(end);
        for scope in self.unwinding.scopes.split_off(outer) {
            let Scope::Owned(local, ty) = scope else { unreachable!("other scopes are closed") };
            let object = self.load(local);
            self.release((object, ty));
        }
    }

    /// Prepares going through something. The loop owns the objects involved.
    fn cursor<'e>(&mut self, iterable: &'e Iterable) -> Cursor<'e> {
        // Where to continue: a number, an index, or a byte offset.
        let next = self.new_local(Ty::I64);
        let own = |s: &mut Self, object: &Expr| {
            let reg = s.expr(object);
            let local = s.new_local(Ty::Ptr);
            s.store(local, reg);
            s.unwinding.scopes.push(Scope::Owned(local, object.ty));
            reg
        };
        let (kind, start) = match iterable {
            Iterable::Range(range) => {
                // The number of iterations is computed first, so neither the
                // sign of the step nor overflow matters inside the loop.
                let start = self.int_value(&range.start);
                let stop = self.int_value(&range.stop);
                let step = self.int_value(&range.step);
                let count = self.runtime_line(&rt::RANGE_LEN, vec![start, stop, step], range.pos);
                let remaining = self.new_local(Ty::I64);
                self.store(remaining, count);
                let (start, step) = if range.reversed {
                    let last = self.runtime(&rt::RANGE_LAST, vec![start, step, count]);
                    // Wraps around like the additions of the step do.
                    let (ones, one) = (self.int(-1), self.int(1));
                    let inverted = self.define(|dst| Instruction::IntBits { dst, op: Bits::Xor, lhs: step, rhs: ones });
                    (last, self.define(|dst| Instruction::IntAddWrap { dst, lhs: inverted, rhs: one }))
                } else {
                    (start, step)
                };
                (CursorKind::Range { remaining, step }, start)
            }
            Iterable::Sequence(sequence) => {
                let object = own(self, sequence);
                (CursorKind::Sequence { object, ty: sequence.ty, pos: sequence.pos }, self.int(0))
            }
            Iterable::Iterator(iterator) => {
                let object = own(self, iterator);
                let item = iterator.ty.item();
                let latest = self.new_local(machine_type(item));
                let nothing = self.zero(machine_type(item));
                self.store(latest, nothing);
                if item.is_heap() {
                    self.unwinding.scopes.push(Scope::Owned(latest, item));
                }
                (CursorKind::Iterator { object, item, latest, waits: iterator.ty.is_async_iterator(), pos: iterator.pos }, self.int(0))
            }
            Iterable::Dict { dict, keys, values } => {
                let object = own(self, dict);
                let len = self.list_len(object);
                let (keys, values) = (*keys, *values);
                (CursorKind::Dict { object, ty: dict.ty, keys, values, len, pos: dict.pos }, self.int(0))
            }
            Iterable::Lines(file) => {
                let object = own(self, file);
                let line = self.new_local(Ty::Ptr);
                let null = self.define(|dst| Instruction::ConstNull { dst });
                self.store(line, null);
                // The line is released with the rest at the end of the loop.
                self.unwinding.scopes.push(Scope::Owned(line, Type::Str));
                (CursorKind::Lines { file: object, line, pos: file.pos }, self.int(0))
            }
            Iterable::Enumerate { inner, start } => {
                let inner = Box::new(self.cursor(inner));
                (CursorKind::Enumerate(inner), self.int_value(start))
            }
            Iterable::Zip(all) => (CursorKind::Zip(all.iter().map(|i| self.cursor(i)).collect()), self.int(0)),
            Iterable::Map { function, inner, pattern, call, result, filter } => {
                if let Some((var, value)) = function {
                    let new = self.expr(value);
                    self.replace(*var, (new, value.ty));
                }
                let inner = Box::new(self.cursor(inner));
                (CursorKind::Map { inner, pattern, call, result: *result, filter: *filter }, self.int(0))
            }
            Iterable::Object { setup, next, stop } => {
                for (var, value) in setup {
                    let new = self.expr(value);
                    self.replace(*var, (new, value.ty));
                }
                let ty = machine_type(next.ty);
                let (item, nothing) = (self.new_local(ty), self.zero(ty));
                self.store(item, nothing);
                if next.ty.is_heap() {
                    self.unwinding.scopes.push(Scope::Owned(item, next.ty));
                }
                (CursorKind::Object { next, stop: *stop, item }, self.int(0))
            }
        };
        self.store(next, start);
        Cursor { next, at: start, kind }
    }

    /// Goes to `finished` if nothing is left, and otherwise on.
    fn check(&mut self, cursor: &mut Cursor, finished: BlockId) {
        match &mut cursor.kind {
            CursorKind::Enumerate(inner) => return self.check(inner, finished),
            CursorKind::Zip(all) => return all.iter_mut().for_each(|inner| self.check(inner, finished)),
            CursorKind::Map { inner, pattern, call, result, filter } => {
                let next = self.new_block();
                self.enter(next);
                self.check(inner, finished);
                let items = self.take(inner);
                self.store_pattern(pattern, items);
                let value = self.expr(call);
                if *filter {
                    let found = self.new_block();
                    self.branch(value, found, next);
                    self.current = found;
                } else {
                    self.replace(*result, (value, call.ty));
                }
                return;
            }
            CursorKind::Object { next, stop, item } => {
                let value = self.catch(*stop, finished, |s| s.expr(next));
                // In zip(), the last one may not have been taken.
                let old = next.ty.is_heap().then(|| self.load(*item));
                self.store(*item, value);
                if let Some(old) = old {
                    self.release((old, next.ty));
                }
                return;
            }
            CursorKind::Iterator { object, item, latest, waits, pos } => {
                let (object, item, latest, pos) = (*object, *item, *latest, *pos);
                let more = if *waits {
                    let first = self.runtime_line(&rt::ASYNC_NEXT, vec![object], pos);
                    self.wait_for_step(object, first, &rt::ASYNC_RESUME, pos)
                } else {
                    self.advance(object, false, pos)
                };
                let go_on = self.new_block();
                self.branch(more, go_on, finished);
                self.current = go_on;
                // At once, because `zip` can get the same iterator twice.
                let value = self.take_value(object, item);
                return self.store(latest, value);
            }
            _ => {}
        }
        let zero = self.int(0);
        let compare =
            |s: &mut Self, op, lhs, rhs| s.define(|dst| Instruction::IntCompare { dst, op, lhs, rhs });
        let more = match cursor.kind {
            CursorKind::Range { remaining, .. } => {
                cursor.at = self.load(remaining);
                compare(self, CompareOp::Ne, cursor.at, zero)
            }
            CursorKind::Sequence { object, .. } => {
                cursor.at = self.load(cursor.next);
                // As in Python, a list may change size during the loop. For a
                // string, this is the number of bytes.
                let len = self.list_len(object);
                compare(self, CompareOp::Lt, cursor.at, len)
            }
            CursorKind::Dict { object, len, pos, ty, .. } => {
                let from = self.load(cursor.next);
                let next = if ty.is_set() { &rt::SET_NEXT } else { &rt::DICT_NEXT };
                cursor.at = self.runtime_line(next, vec![object, from, len], pos);
                compare(self, CompareOp::Ge, cursor.at, zero)
            }
            CursorKind::Lines { file, line, pos } => {
                let new = self.runtime_line(&rt::FILE_NEXT, vec![file], pos);
                let old = self.load(line);
                self.store(line, new);
                self.release((old, Type::Str));
                let len = self.list_len(new);
                compare(self, CompareOp::Ne, len, zero)
            }
            CursorKind::Enumerate(_) | CursorKind::Zip(_) | CursorKind::Map { .. } | CursorKind::Iterator { .. } | CursorKind::Object { .. } => {
                unreachable!("handled above")
            }
        };
        let go_on = self.new_block();
        self.branch(more, go_on, finished);
        self.current = go_on;
    }

    /// Returns the next value, which is owned, and advances the cursor.
    fn take(&mut self, cursor: &Cursor) -> Pending {
        let advance = |s: &mut Self, from, by| {
            let following = s.define(|dst| Instruction::IntAddWrap { dst, lhs: from, rhs: by });
            s.store(cursor.next, following);
        };
        match &cursor.kind {
            CursorKind::Range { remaining, step } => {
                let minus_one = self.int(-1);
                let left = self.define(|dst| Instruction::IntAddWrap { dst, lhs: cursor.at, rhs: minus_one });
                self.store(*remaining, left);
                let value = self.load(cursor.next);
                advance(self, value, *step);
                Pending::Value((value, Type::Int))
            }
            CursorKind::Sequence { object, ty: Type::Str, .. } => {
                let item = self.runtime(&rt::STR_CHAR, vec![*object, cursor.at]);
                let size = self.list_len(item);
                advance(self, cursor.at, size);
                Pending::Value((item, Type::Str))
            }
            CursorKind::Sequence { object, ty, pos } => {
                let address = self.list_item(*object, cursor.at, false, *pos);
                let item = (self.load_item(address, ty.item()), ty.item());
                self.retain(item);
                let one = self.int(1);
                advance(self, cursor.at, one);
                Pending::Value(item)
            }
            CursorKind::Dict { object, ty, keys, values, .. } => {
                let one = self.int(1);
                advance(self, cursor.at, one);
                let mut parts = Vec::new();
                let key = if ty.is_set() { &rt::SET_ENTRY } else { &rt::DICT_ENTRY_KEY };
                for (used, function, ty) in
                    [(*keys, key, ty.key()), (*values, &rt::DICT_ENTRY_VALUE, ty.item())]
                {
                    if used {
                        let src = self.runtime(function, vec![*object, cursor.at]);
                        let part = self.define(|dst| Instruction::FromItem { dst, src, ty: machine_type(ty) });
                        self.retain((part, ty));
                        parts.push(Pending::Value((part, ty)));
                    }
                }
                if parts.len() == 1 { parts.remove(0) } else { Pending::Tuple(parts) }
            }
            CursorKind::Lines { line, .. } => {
                let value = (self.load(*line), Type::Str);
                self.retain(value);
                Pending::Value(value)
            }
            CursorKind::Enumerate(inner) => {
                let count = self.load(cursor.next);
                let one = self.int(1);
                advance(self, count, one);
                Pending::Tuple(vec![Pending::Value((count, Type::Int)), self.take(inner)])
            }
            CursorKind::Object { next, item, .. } => {
                let value = self.load(*item);
                if next.ty.is_heap() {
                    let null = self.define(|dst| Instruction::ConstNull { dst });
                    self.store(*item, null);
                }
                Pending::Value((value, next.ty))
            }
            CursorKind::Zip(all) => Pending::Tuple(all.iter().map(|inner| self.take(inner)).collect()),
            CursorKind::Iterator { item, latest, .. } => {
                let value = self.load(*latest);
                let nothing = self.zero(machine_type(*item));
                self.store(*latest, nothing);
                Pending::Value((value, *item))
            }
            CursorKind::Map { result, .. } => {
                let VarRef::Local(index) = *result else { unreachable!("hidden variables are local") };
                let value = (self.read(*result), self.source.locals[index].ty);
                self.retain(value);
                Pending::Value(value)
            }
        }
    }

    /// Compiles the loops of a comprehension around `body`.
    fn clauses(&mut self, clauses: &[Clause], body: &mut dyn FnMut(&mut Self)) {
        let Some((clause, inner)) = clauses.split_first() else { return body(self) };
        let mut filtered = |s: &mut Self| {
            let skip = s.new_block();
            for condition in &clause.conditions {
                let holds = s.expr(condition);
                let next = s.new_block();
                s.branch(holds, next, skip);
                s.current = next;
            }
            s.clauses(inner, body);
            s.enter(skip);
        };
        self.iterate(&clause.pattern, &clause.iterable, &mut filtered, &mut |_| {});
    }

    fn loop_body(&mut self, body: &'a [Stmt], header: BlockId, end: BlockId) {
        self.enter_loop(header, end);
        self.block(body);
        self.loops.pop();
        self.terminate(Terminator::Jump(header));
    }

    // ---- Variables ----

    /// Assigns an owned value and releases the previous one.
    fn replace(&mut self, var: VarRef, value: Value) {
        let ty = self.variable_type(var);
        let new = self.convert(value, ty);
        // Release the old value last: the new one may depend on it.
        let old = ty.is_heap().then(|| self.read(var));
        self.assign(var, new);
        if let Some(old) = old {
            self.release((old, ty));
        }
    }

    fn variable_type(&self, var: VarRef) -> Type {
        match var {
            VarRef::Local(index) => self.source.locals[index].ty,
            VarRef::Global(index) => self.program.globals[index].ty,
        }
    }

    /// Makes a variable look as before its first assignment. The caller deals
    /// with the previous value.
    fn unassign(&mut self, var: VarRef) {
        let unset = self.bool(false);
        let null = self.variable_type(var).is_heap().then(|| self.define(|dst| Instruction::ConstNull { dst }));
        match var {
            VarRef::Local(index) => {
                if let Some(cell) = self.cells[index] {
                    if let Some(src) = null {
                        let address = self.cell_address(cell, 0);
                        self.emit(Instruction::StoreItem { address, src });
                    }
                    let address = self.cell_address(cell, 1);
                    return self.emit(Instruction::StoreItem { address, src: unset });
                }
                if let Some(null) = null {
                    self.store(LocalId(index as u32), null);
                }
                let flag = self.flags[index].expect("deleted variables have a flag");
                self.store(flag, unset);
            }
            VarRef::Global(index) => {
                let global = 2 * index as u32;
                if let Some(null) = null {
                    self.emit(Instruction::StoreGlobal { global: GlobalId(global), src: null });
                }
                self.emit(Instruction::StoreGlobal { global: GlobalId(global + 1), src: unset });
            }
        }
    }

    /// Overwrites a variable. The caller deals with the previous value.
    fn assign(&mut self, var: VarRef, src: Reg) {
        match var {
            VarRef::Local(index) => {
                if let Some(cell) = self.cells[index] {
                    let address = self.cell_address(cell, 0);
                    self.emit(Instruction::StoreItem { address, src });
                    let (address, src) = (self.cell_address(cell, 1), self.bool(true));
                    return self.emit(Instruction::StoreItem { address, src });
                }
                self.store(LocalId(index as u32), src);
                if let Some(flag) = self.flags[index] {
                    let set = self.bool(true);
                    self.store(flag, set);
                }
            }
            VarRef::Global(index) => {
                self.emit(Instruction::StoreGlobal { global: GlobalId(2 * index as u32), src });
                if self.program.globals[index].needs_flag {
                    let set = self.bool(true);
                    self.emit(Instruction::StoreGlobal { global: GlobalId(2 * index as u32 + 1), src: set });
                }
            }
        }
    }

    fn load_variable(&mut self, var: VarRef, name: &str, checked: bool, pos: Pos) -> Reg {
        let var = self.copies.iter().rev().find(|(copy, _)| *copy == var).map_or(var, |(_, source)| *source);
        if checked {
            let flag = match var {
                VarRef::Local(index) if self.cells[index].is_some() => {
                    let address = self.cell_address(self.cells[index].unwrap(), 1);
                    self.load_item(address, Type::Bool)
                }
                VarRef::Local(index) => {
                    let flag = self.flags[index].expect("checked variables have a flag");
                    self.load(flag)
                }
                VarRef::Global(index) => {
                    let global = GlobalId(2 * index as u32 + 1);
                    self.define(|dst| Instruction::LoadGlobal { dst, global })
                }
            };
            let (ok, unbound) = (self.new_block(), self.new_block());
            self.branch(flag, ok, unbound);
            self.current = unbound;
            let name = self.string(&plain(name));
            let line = self.int(pos.line as i64);
            let is_local = match var {
                VarRef::Local(index) => {
                    let source = self.source;
                    let captured = (source.params - source.captures..source.params).contains(&index);
                    !captured && source.name != "<module>"
                }
                VarRef::Global(_) => false,
            };
            let is_local = self.bool(is_local);
            self.runtime_void(&rt::UNBOUND, vec![name, is_local, line]);
            self.failed();
            self.current = ok;
        }
        self.read(var)
    }

    fn read(&mut self, var: VarRef) -> Reg {
        match var {
            VarRef::Local(index) => match self.cells[index] {
                Some(cell) => {
                    let address = self.cell_address(cell, 0);
                    self.load_item(address, self.source.locals[index].ty)
                }
                None => self.load(LocalId(index as u32)),
            },
            VarRef::Global(index) => {
                let global = GlobalId(2 * index as u32);
                self.define(|dst| Instruction::LoadGlobal { dst, global })
            }
        }
    }

    // ---- Expressions ----

    /// Evaluates an int or bool expression as an int.
    fn int_value(&mut self, expr: &Expr) -> Reg {
        let value = self.expr(expr);
        self.to_int((value, expr.ty))
    }

    fn int_or(&mut self, expr: &Option<Box<Expr>>, default: i64) -> Reg {
        match expr {
            Some(expr) if matches!(expr.ty, Type::Optional(_)) => {
                let value = (self.expr(expr), expr.ty);
                let result = self.if_none(value, Type::Int, |s| s.int(default), |s, inside| match inside.1 {
                    Type::Big => s.big_builtin(Builtin::Clamp, inside, expr.pos).expect("is for big integers"),
                    _ => s.to_int(inside),
                });
                self.release(value);
                result
            }
            Some(expr) => self.int_value(expr),
            None => self.int(default),
        }
    }

    fn to_int(&mut self, (src, ty): Value) -> Reg {
        match ty {
            Type::Bool => self.define(|dst| Instruction::BoolToInt { dst, src }),
            _ => src,
        }
    }

    fn to_float(&mut self, value: Value) -> Reg {
        if value.1 == Type::Float {
            return value.0;
        }
        let src = self.to_int(value);
        self.define(|dst| Instruction::IntToFloat { dst, src })
    }

    fn not(&mut self, src: Reg) -> Reg {
        self.define(|dst| Instruction::BoolNot { dst, src })
    }

    /// Whether an owned value is true. It stays owned.
    fn test_owned(&mut self, value: Value, pos: Pos) -> Reg {
        self.line = pos.line;
        self.hold(value);
        let result = self.truthy(value);
        self.unhold(value.0);
        result
    }

    /// Borrows its argument.
    fn truthy(&mut self, (value, ty): Value) -> Reg {
        match ty {
            Type::Optional(_) => self.if_none((value, ty), Type::Bool, |s| s.bool(false), |s, inside| s.truthy(inside)),
            Type::Bool => value,
            Type::None => self.bool(false),
            Type::Str | Type::Bytes => self.runtime(&rt::STR_TRUTHY, vec![value]),
            Type::Float => {
                let zero = self.define(|dst| Instruction::ConstFloat { dst, value: 0.0 });
                self.define(|dst| Instruction::FloatCompare { dst, op: CompareOp::Ne, lhs: value, rhs: zero })
            }
            Type::Class(_) if ty.has_hooks() => {
                let line = self.int(self.line as i64);
                self.runtime(&rt::OBJECT_TRUTHY, vec![value, line])
            }
            Type::Class(_) | Type::Function(_) => {
                let rhs = self.int(0);
                self.define(|dst| Instruction::IntCompare { dst, op: CompareOp::Ne, lhs: value, rhs })
            }
            Type::Iterator(_) | Type::Coroutine(_) | Type::Task(_) => self.bool(true),
            Type::Complex => self.runtime(&rt::COMPLEX_TRUTHY, vec![value]),
            Type::Mixed(_) | Type::Json | Type::Nested(_) => {
                let line = self.int(self.line as i64);
                self.runtime(&rt::MIXED_TRUTHY, vec![value, line])
            }
            Type::Big => {
                // This is how zero looks.
                let rhs = self.int(1);
                self.define(|dst| Instruction::IntCompare { dst, op: CompareOp::Ne, lhs: value, rhs })
            }
            Type::Int | Type::Unknown | Type::List(_) | Type::Dict(..) | Type::Set(_) | Type::Frozen(_) | Type::Tuple(_) | Type::Row(_) | Type::View(..) => {
                let lhs = if ty.is_heap() { self.list_len(value) } else { value };
                let rhs = self.int(0);
                self.define(|dst| Instruction::IntCompare { dst, op: CompareOp::Ne, lhs, rhs })
            }
        }
    }

    /// Evaluates one of two expressions into a common register.
    fn choose(
        &mut self,
        condition: Reg,
        ty: Type,
        then_value: impl FnOnce(&mut Self) -> Reg,
        else_value: impl FnOnce(&mut Self) -> Reg,
    ) -> Reg {
        let result = self.new_local(machine_type(ty));
        let (then_block, else_block, end) = (self.new_block(), self.new_block(), self.new_block());
        self.branch(condition, then_block, else_block);
        self.current = then_block;
        let value = self.branch_held(then_value);
        self.store(result, value);
        self.terminate(Terminator::Jump(end));
        self.current = else_block;
        let value = else_value(self);
        self.store(result, value);
        self.enter(end);
        self.load(result)
    }

    /// Evaluates an expression. The result is owned by the caller.
    fn expr(&mut self, expr: &Expr) -> Reg {
        self.within(expr, |s| {
            let value = s.expr_value(expr);
            if let ExprKind::Comprehension { clauses, .. } | ExprKind::Fold { clauses, .. } = &expr.kind {
                clauses.iter().for_each(|clause| s.end_pattern(&clause.pattern));
            }
            if s.frees_parts(expr) {
                s.checkpoint();
            }
            value
        })
    }

    /// Compiles something whose errors come from the line of an expression. After the
    /// outermost one, they still do, for what the statement does with the value.
    fn within<T>(&mut self, expr: &Expr, compile: impl FnOnce(&mut Self) -> T) -> T {
        let around = self.spot;
        if expr.pos.line != 0 {
            self.spot = expr.pos.line;
        }
        let result = compile(self);
        if around != 0 {
            self.spot = around;
        }
        result
    }

    fn expr_value(&mut self, expr: &Expr) -> Reg {
        // Only for what is evaluated last.
        let renewed = self.renewed.take();
        match &expr.kind {
            ExprKind::Int(value) => self.int(*value),
            ExprKind::BigInt(digits) => self.constant(Constant::Number(digits.clone())),
            ExprKind::Float(value) => self.define(|dst| Instruction::ConstFloat { dst, value: *value }),
            ExprKind::Bool(value) => self.bool(*value),
            ExprKind::Str(text) => self.string(text),
            ExprKind::None => self.int(0),
            ExprKind::Load { var, name, checked } => {
                let value = self.load_variable(*var, name, *checked, expr.pos);
                self.retain((value, expr.ty));
                value
            }
            ExprKind::Evaluated(reg) => Reg(*reg),
            ExprKind::Item => self.item.take().expect("only used in UpdateIndex"),
            ExprKind::Index { .. }
            | ExprKind::TupleItem { .. }
            | ExprKind::Attribute { .. }
            | ExprKind::Require { .. }
            | ExprKind::Cast { .. }
            | ExprKind::Unwrap { .. } => {
                let item = self.operand(expr);
                if !item.owned {
                    self.retain(item.value);
                }
                self.unhold(item.value.0);
                item.value.0
            }
            ExprKind::List(items) => {
                let (kind, len) = (self.int(kind(expr.ty.item())), self.int(items.len() as i64));
                let list = self.runtime(&rt::LIST_NEW, vec![kind, len]);
                self.hold((list, expr.ty));
                for item in items {
                    let item = self.expr_as(item, expr.ty.item());
                    self.push(list, item);
                }
                self.unhold(list);
                list
            }
            ExprKind::Tuple(items) => {
                let values = self.exprs(items);
                values.iter().for_each(|value| self.unhold(*value));
                let Type::Tuple(types) = expr.ty else { unreachable!("tuples have such a type") };
                let mut converted = Vec::new();
                for ((value, item), ty) in values.into_iter().zip(items).zip(types) {
                    self.at = item.pos;
                    converted.push((self.convert((value, item.ty), *ty), *ty));
                }
                self.tuple(converted)
            }
            ExprKind::Concat(parts) => match &parts[..] {
                [] => self.string(""),
                [part] => self.expr(part),
                _ => {
                    let size = |part: &Expr| if let ExprKind::Str(text) = &part.kind { text.len() } else { 8 };
                    let size = self.int(parts.iter().map(size).sum::<usize>() as i64);
                    let buffer = self.runtime(&rt::STR_BUFFER, vec![size]);
                    parts.iter().fold(buffer, |buffer, part| match &part.kind {
                        ExprKind::Builtin { builtin: Builtin::Str, arg } if arg.ty == Type::Int => {
                            self.hold((buffer, Type::Str));
                            let value = self.expr(arg);
                            self.unhold(buffer);
                            self.runtime(&rt::STR_APPEND_INT, vec![buffer, value])
                        }
                        _ => self.append(buffer, part),
                    })
                }
            },
            ExprKind::Format { value, spec } => {
                let value = self.operand_before(value, &[spec]);
                let spec = self.operand(spec);
                let function = match value.value.1 {
                    Type::Float => &rt::FORMAT_FLOAT,
                    Type::Big => &rt::FORMAT_BIG,
                    Type::Complex => &rt::FORMAT_COMPLEX,
                    Type::Bool => &rt::FORMAT_BOOL,
                    Type::Str => &rt::FORMAT_STR,
                    _ => &rt::FORMAT_INT,
                };
                let result = self.runtime_line(function, vec![value.value.0, spec.value.0], expr.pos);
                self.done(spec);
                self.done(value);
                result
            }
            ExprKind::Dict(items) => {
                let (kind, len) = (self.int(dict_kind(expr.ty)), self.int(items.len() as i64));
                let dict = self.runtime(&rt::DICT_NEW, vec![kind, len]);
                self.hold((dict, expr.ty));
                for (key, value) in items {
                    self.put((dict, expr.ty), key, value);
                }
                self.unhold(dict);
                dict
            }
            ExprKind::Comprehension { element, value, clauses } => {
                clauses.iter().for_each(|clause| self.renew_cells(&clause.pattern));
                let zero = self.int(0);
                match value {
                    Some(value) => {
                        let kind = self.int(dict_kind(expr.ty));
                        let dict = self.runtime(&rt::DICT_NEW, vec![kind, zero]);
                        self.hold((dict, expr.ty));
                        self.clauses(clauses, &mut |s| s.put((dict, expr.ty), element, value));
                        self.unhold(dict);
                        dict
                    }
                    None => {
                        let kind = self.int(kind(expr.ty.item()));
                        let list = self.runtime(&rt::LIST_NEW, vec![kind, zero]);
                        self.hold((list, expr.ty));
                        self.clauses(clauses, &mut |s| {
                            let item = s.expr_as(element, expr.ty.item());
                            s.push(list, item);
                        });
                        self.unhold(list);
                        list
                    }
                }
            }
            ExprKind::Fold { fold, element, clauses } => self.fold(*fold, element, clauses),
            ExprKind::Yield { .. }
            | ExprKind::YieldEach { .. }
            | ExprKind::Delegate(_)
            | ExprKind::Next { .. }
            | ExprKind::Send { .. }
            | ExprKind::Throw { .. }
            | ExprKind::Close(_)
            | ExprKind::Async { .. } => self.step(expr),
            ExprKind::Same(value) => self.expr(value),
            ExprKind::IsType { value, types } => {
                let operand = self.operand(value);
                let result = self.is_type(operand.value, types);
                self.done(operand);
                result
            }
            ExprKind::Fail(message) => {
                let certain = self.bool(true);
                self.fail_if(certain, message, expr.pos);
                self.none(expr.ty)
            }
            ExprKind::Method { method: Method::ListToTuple, object, .. }
                if matches!((&object.kind, object.ty), (ExprKind::Slice { step: None, .. }, Type::List(_))) =>
            {
                // Without a list for the slice.
                let ExprKind::Slice { base, lower, upper, .. } = &object.kind else { unreachable!("just checked") };
                let later: Vec<&Expr> = lower.iter().chain(upper).map(|e| &**e).collect();
                let list = self.operand_before(base, &later);
                let (lower, upper) = (self.int_or(lower, 0), self.int_or(upper, i64::MAX));
                let result = self.runtime(&rt::LIST_SLICE_TO_TUPLE, vec![list.value.0, lower, upper]);
                self.done(list);
                result
            }
            ExprKind::Method { method, object, args } => self.method(expr, *method, object, args),
            ExprKind::Extreme { args, max } => {
                self.line = expr.pos.line;
                let values = self.exprs(args);
                let op = if *max { CompareOp::Gt } else { CompareOp::Lt };
                let ty = expr.ty;
                let values: Vec<Reg> = values.into_iter().zip(args).map(|(v, arg)| self.convert_held((v, arg.ty), ty, arg.pos)).collect();
                let mut best = values[0];
                for value in &values[1..] {
                    let (old, new) = (best, *value);
                    let better = self.compare((new, ty), op, (old, ty));
                    self.unhold(old);
                    self.unhold(new);
                    let pick = |keep: Reg, drop: Reg| {
                        move |s: &mut Self| {
                            s.release((drop, ty));
                            keep
                        }
                    };
                    let (then_value, else_value) = (pick(new, old), pick(old, new));
                    best = self.choose(better, ty, then_value, else_value);
                    self.hold((best, ty));
                }
                self.unhold(best);
                best
            }
            ExprKind::Slice { base, lower, upper, step } => {
                let later: Vec<&Expr> = lower.iter().chain(upper).chain(step).map(|e| &**e).collect();
                let is_tuple = expr.ty.is_tuple();
                let list = if is_tuple { self.operand_as(false, base, expr.ty, &later) } else { self.operand_before(base, &later) };
                // Which end an omitted bound stands for depends on the step.
                let omitted = lower.is_none() as i64 + 2 * upper.is_none() as i64;
                let lower = self.int_or(lower, 0);
                let upper = self.int_or(upper, i64::MAX);
                let is_str = matches!(expr.ty, Type::Str | Type::Bytes);
                let result = if let Some(step) = step {
                    let step = self.int_value(step);
                    let omitted = self.int(omitted);
                    let function = if is_str { &rt::STR_SLICE_STEP } else { &rt::LIST_SLICE_STEP };
                    self.runtime_line(function, vec![list.value.0, lower, upper, step, omitted], expr.pos)
                } else if is_tuple {
                    let kind = self.int(kind(expr.ty.item()));
                    self.runtime_line(&rt::TUPLE_SLICE, vec![list.value.0, lower, upper, kind], expr.pos)
                } else {
                    let function = if is_str { &rt::STR_SLICE } else { &rt::LIST_SLICE };
                    self.runtime(function, vec![list.value.0, lower, upper])
                };
                self.done(list);
                result
            }
            ExprKind::TupleSlice { base, indexes } => {
                let Type::Tuple(types) = base.ty else { unreachable!("only for tuples") };
                let base = self.operand(base);
                let items = self.tuple_items(base.value.0, types, indexes.iter().copied());
                let result = self.tuple(items);
                self.done(base);
                result
            }
            ExprKind::DivMod { left, right } => {
                let items = self.divmod(expr, left, right);
                self.tuple(items.to_vec())
            }
            ExprKind::Append { list, value } => {
                let list = self.operand_before(list, &[value]);
                let value = self.expr_as(value, list.value.1.item());
                self.push(list.value.0, value);
                self.done(list);
                self.int(0)
            }
            ExprKind::Pop { list, index } => {
                let later: Vec<&Expr> = index.iter().map(|e| &**e).collect();
                let list = self.operand_before(list, &later);
                let index = self.int_or(index, -1);
                let src = self.runtime_line(&rt::LIST_POP, vec![list.value.0, index], expr.pos);
                self.done(list);
                self.define(|dst| Instruction::FromItem { dst, src, ty: machine_type(expr.ty) })
            }
            ExprKind::Contains { item, container, negated } => {
                let hooks = calls_hooks(expr);
                let wanted = match container.ty {
                    Type::Dict(key, _) | Type::Set(key) | Type::Frozen(key) => *key,
                    Type::List(item) => *item,
                    _ => item.ty,
                };
                let wanted = if wanted.is_mixed() { wanted.or_none() } else { wanted };
                let may_differ = wanted != Type::Unknown && !matches!(wanted, Type::Optional(_)) && !wanted.is_nullable();
                if may_differ && (item.ty == Type::None || matches!(item.ty, Type::Optional(_))) {
                    let result = self.contains_unless_none(item, container, wanted, hooks);
                    return if *negated { self.not(result) } else { result };
                }
                let item = self.operand_as(hooks, item, wanted, &[container]);
                let container = self.operand_unless(hooks, container, &[]);
                let result = if container.value.1 == Type::Str {
                    self.runtime(&rt::STR_CONTAINS, vec![container.value.0, item.value.0])
                } else {
                    let bits = self.define(|dst| Instruction::ToItem { dst, src: item.value.0 });
                    let result = self.runtime(contains_function(container.value.1), vec![container.value.0, bits]);
                    self.check_key(container.value.1);
                    result
                };
                self.done(container);
                self.done(item);
                if *negated { self.not(result) } else { result }
            }
            ExprKind::Neg(operand) if expr.ty == Type::Big => {
                let operand = self.operand(operand);
                let result = self.runtime(&rt::BIG_NEG, vec![operand.value.0]);
                self.done(operand);
                result
            }
            ExprKind::Neg(operand) => {
                let src = self.expr(operand);
                if expr.ty == Type::Float {
                    return self.define(|dst| Instruction::FloatNeg { dst, src });
                }
                let src = self.to_int((src, operand.ty));
                self.negate(src, expr.pos)
            }
            ExprKind::Not(operand) => {
                let value = self.expr(operand);
                self.not(value)
            }
            ExprKind::Truthy(operand) => {
                let operand = self.operand_unless(operand.ty.has_hooks(), operand, &[]);
                self.line = expr.pos.line;
                let result = self.truthy(operand.value);
                self.done(operand);
                result
            }
            ExprKind::Binary { left, op, right } => self.binary(expr, left, *op, right),
            ExprKind::Compare { first, rest } => {
                let later: Vec<&Expr> = rest.iter().map(|(_, e)| e).collect();
                let first = self.operand_unless(calls_hooks(expr), first, &later);
                self.line = expr.pos.line;
                self.comparison(first, rest)
            }
            ExprKind::And(left, right) => {
                let value = self.expr(left);
                let condition = self.test_owned((value, left.ty), expr.pos);
                let right = |s: &mut Self| {
                    s.release((value, left.ty));
                    s.expr_as(right, expr.ty)
                };
                self.choose(condition, expr.ty, right, |s| s.convert((value, left.ty), expr.ty))
            }
            ExprKind::Or(left, right) => {
                let value = self.expr(left);
                let condition = self.test_owned((value, left.ty), expr.pos);
                let right = |s: &mut Self| {
                    s.release((value, left.ty));
                    s.expr_as(right, expr.ty)
                };
                self.choose(condition, expr.ty, |s| s.convert((value, left.ty), expr.ty), right)
            }
            ExprKind::Conditional { condition, then_value, else_value } => {
                let condition = self.expr(condition);
                let branch = |value| {
                    move |s: &mut Self| {
                        s.renewed = renewed;
                        s.expr_as(value, expr.ty)
                    }
                };
                self.choose(condition, expr.ty, branch(then_value), branch(else_value))
            }
            ExprKind::CallValue { callee, targets, args } => self.call_value(expr, callee, targets, args),
            ExprKind::Function { function, captures } if captures.is_empty() => {
                let class = self.function_class(*function);
                self.runtime(&rt::FUNCTION_STATIC, vec![class])
            }
            ExprKind::Function { function, captures } => {
                let captures = self.captures(captures, &self.program.values[*function].captures);
                let class = self.function_class(*function);
                self.has_new = true;
                let object = self.runtime(&rt::OBJECT_NEW, vec![class]);
                for (slot, src) in captures.into_iter().enumerate() {
                    self.unhold(src);
                    let address = self.define(|dst| Instruction::TupleItem { dst, tuple: object, index: slot });
                    self.emit(Instruction::StoreItem { address, src });
                }
                object
            }
            ExprKind::Cell(_) => unreachable!("only used as a capture"),
            ExprKind::Renew(var) => {
                self.renew_cell(*var);
                self.int(0)
            }
            ExprKind::Carried(index) => {
                let value = self.load(self.carried[*index]);
                self.retain((value, expr.ty));
                value
            }
            ExprKind::FunctionName(function) => {
                let function = self.operand(function);
                let name = self.runtime_line(&rt::FUNCTION_NAME, vec![function.value.0], expr.pos);
                self.done(function);
                name
            }
            ExprKind::Let { var, value, body } => {
                if let ExprKind::Load { var: source, checked: false, .. } = value.kind {
                    let is_same = self.variable_type(source) == self.variable_type(*var) && value.ty == self.variable_type(source);
                    let changes = |var| self.is_shared(var) || reaches(body, var, false);
                    if is_same && !changes(source) && !changes(*var) {
                        // Which can be a copy itself.
                        let origin = self.copies.iter().rev().find(|(copy, _)| *copy == source).map_or(source, |(_, origin)| *origin);
                        self.copies.push((*var, origin));
                        self.renewed = renewed;
                        let result = self.expr(body);
                        self.copies.pop();
                        return result;
                    }
                }
                let new = self.expr(value);
                self.replace(*var, (new, value.ty));
                self.renewed = renewed;
                let result = self.expr(body);
                if value.ty.is_heap() {
                    let null = self.define(|dst| Instruction::ConstNull { dst });
                    self.replace(*var, (null, value.ty));
                }
                result
            }
            ExprKind::Store { var, value } => {
                let value = (self.expr(value), value.ty);
                self.replace(*var, value);
                self.int(0)
            }
            ExprKind::Check { values, rule } => {
                let operands: Vec<Operand> = values.iter().map(|value| self.operand(value)).collect();
                let check = match &values[..] {
                    [_, _] => &rt::CHECK_BOTH,
                    [Expr { ty: Type::Dict(..), .. }] => &rt::CHECK_OPTIONS,
                    _ => &rt::CHECK_ITEMS,
                };
                let (rule, line) = (self.string(rule), self.int(expr.pos.line as i64));
                let args = operands.iter().map(|operand| operand.value.0).chain([rule, line]).collect();
                self.runtime_void(check, args);
                operands.into_iter().rev().for_each(|operand| self.done(operand));
                self.int(0)
            }
            ExprKind::Keep { var, value } => {
                let value = (self.expr(value), value.ty);
                self.retain(value);
                self.replace(*var, value);
                value.0
            }
            ExprKind::Call { function, args, passed } => {
                let values = self.exprs(args);
                let args = self.pass(*function, passed, &values, args, &[]);
                self.call_line = expr.pos.line;
                self.call(*function, args, expr.ty)
            }
            ExprKind::New { class, init, args, positional, captures, rest } => {
                let values = self.exprs(args);
                let class = self.int(*class as i64);
                self.has_new = true;
                let object = self.runtime(&rt::OBJECT_NEW, vec![class]);
                self.hold((object, expr.ty));
                for (field, value) in captures {
                    let given = self.expr(value);
                    self.store_attribute(object, *field, (given, value.ty));
                }
                let class = exception_class(expr.ty);
                if class.0.is_exception {
                    let given: Vec<Value> = values.iter().zip(args).map(|(value, arg)| (*value, arg.ty)).collect();
                    // As in Python, an OSError whose `__init__` is replaced does not
                    // look at the arguments before that calls the builtin one.
                    let waits = init.is_some() && class.ancestors().any(|class| class.0.name.trim_start_matches('@') == "OSError");
                    let (first, rest) = if waits { (&given[..0], None) } else { (&given[..*positional], *rest) };
                    self.init_exception(object, first, rest, expr.pos);
                    if init.is_none() {
                        for value in given {
                            self.unhold(value.0);
                            self.release(value);
                        }
                    }
                }
                if let Some((init, passed)) = init {
                    let mut all = self.pass(*init, passed, &values, args, &[]);
                    all.iter().for_each(|arg| self.unhold(*arg));
                    // The arguments belong to the call. The object is one of them,
                    // but also the result.
                    self.retain((object, expr.ty));
                    all.insert(0, object);
                    self.enter_library(*init, expr.pos.line);
                    let function = FuncId(*init as u32);
                    self.define(|dst| Instruction::Call { dst, function, args: all });
                    self.check_raised();
                }
                self.unhold(object);
                object
            }
            ExprKind::InitException { object, args, rest } => {
                let object = self.operand_before(object, &args.iter().collect::<Vec<_>>());
                let values: Vec<Value> = self.exprs(args).into_iter().zip(args).map(|(v, arg)| (v, arg.ty)).collect();
                let given = &values[..values.len() - rest.is_some() as usize];
                self.init_exception(object.value.0, given, *rest, expr.pos);
                for value in values {
                    self.unhold(value.0);
                    self.release(value);
                }
                self.done(object);
                self.int(0)
            }
            ExprKind::Invoke { name, targets, complete, args, object } => {
                let values = self.exprs(args);
                self.call_line = expr.pos.line;
                let call = |s: &mut Self, target: &typed::Target| {
                    let regs = s.pass(target.function, &target.passed, &values, args, &[]);
                    let result = s.call(target.function, regs, expr.ty);
                    // Static methods and class methods do not get the object.
                    if !target.passed.iter().any(|passed| matches!(passed, Passed::Arg(i) if i == object)) {
                        s.unhold(values[*object]);
                        s.release((values[*object], args[*object].ty));
                    }
                    result
                };
                match &targets[..] {
                    [(_, target)] if *complete => call(self, target),
                    _ => {
                        let result = self.by_class(values[*object], expr.ty, targets, *complete, call, name, expr.pos);
                        values.iter().for_each(|value| self.unhold(*value));
                        result
                    }
                }
            }
            ExprKind::Catch { value, class, otherwise } => {
                let result = self.new_local(machine_type(expr.ty));
                let (stop, end) = (self.new_block(), self.new_block());
                let found = self.branch_held(|s| s.catch(*class, stop, |s| s.expr_as(value, expr.ty)));
                self.store(result, found);
                self.terminate(Terminator::Jump(end));
                self.current = stop;
                let found = self.expr_as(otherwise, expr.ty);
                self.store(result, found);
                self.enter(end);
                self.load(result)
            }
            ExprKind::IsInstance { object, classes, otherwise } => {
                let operand = self.operand(object);
                let result = if let Type::Class(_) = object.ty {
                    let result = self.new_local(Ty::Bool);
                    let (test, found, missing, end) =
                        (self.new_block(), self.new_block(), self.new_block(), self.new_block());
                    let zero = self.int(0);
                    let lhs = operand.value.0;
                    let exists = self.define(|dst| Instruction::IntCompare { dst, op: CompareOp::Ne, lhs, rhs: zero });
                    self.branch(exists, test, missing);
                    self.current = test;
                    let class = self.list_len(lhs);
                    self.test_class(class, classes, found);
                    self.terminate(Terminator::Jump(missing));
                    for (block, value) in [(found, true), (missing, false)] {
                        self.current = block;
                        let value = self.bool(value);
                        self.store(result, value);
                        self.terminate(Terminator::Jump(end));
                    }
                    self.current = end;
                    self.load(result)
                } else if let (Type::Optional(_), true) = (object.ty, *otherwise) {
                    let missing = self.is_none(operand.value);
                    self.not(missing)
                } else {
                    self.bool(*otherwise)
                };
                self.done(operand);
                result
            }
            ExprKind::Is { left, right, negated } => {
                let left = self.operand_before(left, &[right]);
                let right = self.operand(right);
                let result = self.same_object(left.value, right.value);
                self.done(right);
                self.done(left);
                if *negated { self.not(result) } else { result }
            }
            ExprKind::Native { native, args } => {
                let operands: Vec<Operand> =
                    (0..args.len()).map(|i| self.operand_before(&args[i], &args[i + 1..].iter().collect::<Vec<_>>())).collect();
                let mut regs: Vec<Reg> = operands.iter().map(|operand| operand.value.0).collect();
                regs.push(self.int(expr.pos.line as i64));
                let result = if native.function.ret.is_some() {
                    self.runtime(&native.function, regs)
                } else {
                    self.runtime_void(&native.function, regs);
                    self.int(0)
                };
                operands.into_iter().for_each(|operand| self.done(operand));
                result
            }
            ExprKind::Builtin { builtin: Builtin::Str, arg } if arg.ty == Type::Str => self.expr(arg),
            ExprKind::Builtin { builtin, arg } => {
                let arg = self.operand_unless(arg.ty.has_hooks(), arg, &[]);
                let result = self.builtin(*builtin, arg.value, expr.pos);
                self.done(arg);
                result
            }
            ExprKind::Print { args, sep, end } => {
                // Everything is evaluated before anything is printed.
                let hooks = calls_hooks(expr) || self.plan.checkpoints == Checkpoints::All;
                let values: Vec<Operand> = (0..args.len())
                    .map(|i| {
                        let options = sep.iter().chain(end).map(|e| &**e);
                        let later: Vec<&Expr> = args[i + 1..].iter().chain(options).collect();
                        self.operand_unless(hooks, &args[i], &later)
                    })
                    .collect();
                let later: Vec<&Expr> = end.iter().map(|e| &**e).collect();
                let sep_value = sep.as_ref().map(|s| self.operand_unless(hooks, s, &later));
                let end_value = end.as_ref().map(|e| self.operand_unless(hooks, e, &[]));
                let (sep, end) = (sep_value.map(|s| s.value.0), end_value.map(|e| e.value.0));
                self.checkpoint();
                for (i, operand) in values.iter().enumerate() {
                    if i > 0 {
                        let sep = sep.unwrap_or_else(|| self.string(" "));
                        self.runtime_void(&rt::PRINT_STR, vec![sep]);
                    }
                    self.print(operand.value);
                }
                let end = end.unwrap_or_else(|| self.string("\n"));
                self.runtime_void(&rt::PRINT_STR, vec![end]);
                for operand in values.into_iter().chain(sep_value).chain(end_value) {
                    self.done(operand);
                }
                self.int(0)
            }
        }
    }

    /// `item in container`, where the container holds no None, but the item can be.
    fn contains_unless_none(&mut self, item: &Expr, container: &Expr, wanted: Type, hooks: bool) -> Reg {
        let item = self.operand_unless(hooks, item, &[container]);
        let container = self.operand_unless(hooks, container, &[]);
        let result = self.if_none(item.value, Type::Bool, |s| s.bool(false), |s, inside| {
            if inside.1 == Type::None {
                return s.bool(false);
            }
            let src = s.convert_simple(inside, wanted);
            let bits = s.define(|dst| Instruction::ToItem { dst, src });
            let result = s.runtime(contains_function(container.value.1), vec![container.value.0, bits]);
            s.check_key(container.value.1);
            result
        });
        self.done(container);
        self.done(item);
        result
    }

    /// Evaluates a key and a value, and puts them into a dict.
    fn put(&mut self, dict: Value, key: &Expr, value: &Expr) {
        let at = self.key(dict.1, key, &[value]);
        let new = self.expr(value);
        self.replace_item(dict, at.value, (new, value.ty), key.pos);
        self.done(at);
    }

    /// Calls the runtime function for a method. It borrows its arguments.
    fn method(&mut self, expr: &Expr, method: Method, object: &Expr, args: &[Expr]) -> Reg {
        let (function, needs_line) = method_function(method);
        let hooks = calls_hooks(expr);
        let all: Vec<&Expr> = std::iter::once(object).chain(args).collect();
        let types = argument_types(method, object.ty, expr.ty);
        let mut operands = Vec::new();
        for (i, arg) in all.iter().enumerate() {
            let ty = types.get(i).copied().filter(|ty| *ty != Type::Unknown).unwrap_or(arg.ty);
            operands.push(self.operand_as(hooks, arg, ty, &all[i + 1..]));
        }
        if method.mutates() {
            self.check_lock(operands[0].value, expr.pos);
        }
        let mut regs = Vec::new();
        for (operand, ty) in operands.iter().zip(function.params) {
            let (src, from) = (operand.value.0, machine_type(operand.value.1));
            let as_item = *ty == Ty::I64 && from != Ty::I64;
            regs.push(if as_item { self.define(|dst| Instruction::ToItem { dst, src }) } else { src });
        }
        match method {
            Method::TupleIndex => regs.push(self.int(kind(expr.ty))),
            Method::DictPopItem => {
                let kinds = [object.ty.key(), object.ty.item()].map(|ty| (regs[0], ty));
                regs.push(self.string(&tuple_kinds(&kinds)));
            }
            Method::TupleConcat | Method::TupleToList => regs.push(self.int(kind(expr.ty.item()))),
            _ => {}
        }
        if needs_line {
            regs.push(self.int(expr.pos.line as i64));
        }
        let ty = machine_type(expr.ty);
        let searched = if method == Method::SetNew { expr.ty } else { object.ty };
        let result = match function.ret {
            None => {
                self.runtime_void(function, regs);
                self.check_key(searched);
                self.int(0)
            }
            Some(ret) => {
                let src = self.runtime(function, regs);
                self.check_key(searched);
                if ret == ty { src } else { self.define(|dst| Instruction::FromItem { dst, src, ty }) }
            }
        };
        for operand in operands {
            self.done(operand);
        }
        result
    }

    fn print(&mut self, (value, ty): Value) {
        if let Type::Optional(_) = ty {
            let (none, some, end) = (self.new_block(), self.new_block(), self.new_block());
            let missing = self.is_none((value, ty));
            self.branch(missing, none, some);
            self.current = none;
            self.print((value, Type::None));
            self.terminate(Terminator::Jump(end));
            self.current = some;
            let inside = self.inside((value, ty));
            self.print(inside);
            return self.enter(end);
        }
        if let Type::Iterator(_) | Type::Coroutine(_) | Type::Task(_) | Type::View(..) | Type::Bytes | Type::Big | Type::Complex | Type::Frozen(_) | Type::Mixed(_) | Type::Json | Type::Nested(_) = ty {
            let text = self.builtin(Builtin::Str, (value, ty), Pos::default());
            self.runtime_void(&rt::PRINT_STR, vec![text]);
            return self.release((text, Type::Str));
        }
        let (function, value) = match ty {
            Type::Optional(_) => unreachable!("handled above"),
            Type::Int | Type::Unknown => (&rt::PRINT_INT, value),
            Type::Float => (&rt::PRINT_FLOAT, value),
            Type::Bool => (&rt::PRINT_BOOL, value),
            Type::Str => (&rt::PRINT_STR, value),
            Type::List(_) => (&rt::LIST_PRINT, value),
            Type::Dict(..) => (&rt::DICT_PRINT, value),
            Type::Set(_) => (&rt::SET_PRINT, value),
            Type::Tuple(_) | Type::Row(_) => (&rt::TUPLE_PRINT, value),
            Type::Class(_) | Type::Function(_) => (&rt::OBJECT_PRINT, value),
            Type::None => (&rt::PRINT_STR, self.string("None")),
            _ => unreachable!("handled above"),
        };
        self.runtime_void(function, vec![value]);
    }

    /// Whether an operator works with big integers. Both operands are numbers.
    fn is_big(&self, left: &Expr, right: &Expr) -> bool {
        let numbers = left.ty.is_numeric() && right.ty.is_numeric() && left.ty != Type::Float && right.ty != Type::Float;
        numbers && (left.ty == Type::Big || right.ty == Type::Big)
    }

    /// Evaluates the operand of an operator with floats. Big integers become
    /// floats at once.
    fn number(&mut self, expr: &Expr) -> Reg {
        if expr.ty != Type::Big {
            return self.expr(expr);
        }
        let operand = self.operand(expr);
        let result = self.runtime_line(&rt::BIG_TO_FLOAT, vec![operand.value.0], expr.pos);
        self.done(operand);
        result
    }

    fn negate(&mut self, src: Reg, pos: Pos) -> Reg {
        let zero = self.int(0);
        let target = self.noting_at(pos);
        self.define(|dst| Instruction::IntChecked { dst, op: Arith::Sub, lhs: zero, rhs: src, line: pos.line, target })
    }

    fn builtin(&mut self, builtin: Builtin, value: Value, pos: Pos) -> Reg {
        if let Some(result) = self.big_builtin(builtin, value, pos) {
            return result;
        }
        match (builtin, value.1) {
            (Builtin::Str | Builtin::Repr | Builtin::TypeName, Type::Optional(_)) => {
                let name = if builtin == Builtin::TypeName { "NoneType" } else { "None" };
                self.if_none(value, Type::Str, |s| s.string(name), |s, inside| {
                    if (builtin, inside.1) == (Builtin::Str, Type::Str) {
                        s.retain(inside);
                        return inside.0;
                    }
                    s.builtin(builtin, inside, pos)
                })
            }
            (Builtin::Hash, ty) => {
                let kind = self.int(kind(ty));
                let item = self.define(|dst| Instruction::ToItem { dst, src: value.0 });
                self.runtime(&rt::HASH, vec![kind, item])
            }
            (Builtin::Id, ty) => {
                let kind = self.int(kind(ty));
                let item = self.define(|dst| Instruction::ToItem { dst, src: value.0 });
                self.runtime(&rt::ID, vec![kind, item])
            }
            (Builtin::GeneratorName | Builtin::GeneratorQualname, _) => {
                let whole = self.int((builtin == Builtin::GeneratorQualname) as i64);
                self.runtime_line(&rt::GENERATOR_NAME, vec![value.0, whole], pos)
            }
            (Builtin::GeneratorState, _) => self.runtime_line(&rt::GENERATOR_STATE, vec![value.0], pos),
            (Builtin::Str, Type::Mixed(_) | Type::Json | Type::Nested(_)) => self.runtime(&rt::MIXED_TO_STR, vec![value.0]),
            (Builtin::Repr, Type::Mixed(_) | Type::Json | Type::Nested(_)) => {
                let kind = self.int(kind(value.1));
                self.runtime(&rt::VALUE_REPR, vec![value.0, kind])
            }
            (Builtin::TypeName, Type::Mixed(_) | Type::Json | Type::Nested(_)) => self.runtime(&rt::MIXED_TYPE_NAME, vec![value.0]),
            (Builtin::TypeName, Type::Class(_)) => self.runtime(&rt::OBJECT_TYPE_NAME, vec![value.0]),
            (Builtin::TypeName, Type::Iterator(_)) => self.runtime(&rt::GENERATOR_TYPE_NAME, vec![value.0]),
            (Builtin::Len, Type::View(..)) => self.list_len(value.0),
            (Builtin::Str | Builtin::Repr, Type::Complex | Type::Frozen(_) | Type::Iterator(_) | Type::Coroutine(_) | Type::Task(_) | Type::View(..)) => {
                let kind = self.int(kind(value.1));
                self.runtime(&rt::VALUE_REPR, vec![value.0, kind])
            }
            (Builtin::TypeName, ty) => {
                let name = ty.to_string();
                let name = name.split('[').next().expect("there is always a first part");
                self.string(if ty == Type::None { "NoneType" } else { name })
            }
            (Builtin::Int, Type::Float) => self.runtime_line(&rt::FLOAT_TO_INT, vec![value.0], pos),
            (Builtin::Int, _) => self.to_int(value),
            (Builtin::Big | Builtin::Narrow | Builtin::Clamp | Builtin::Index | Builtin::Repeat, _) => unreachable!("handled above"),
            (Builtin::Float, _) => self.to_float(value),
            (Builtin::Str | Builtin::Repr, Type::Bytes) => self.runtime(&rt::BYTES_REPR, vec![value.0]),
            (Builtin::Len, Type::Bytes | Type::List(_) | Type::Dict(..) | Type::Set(_) | Type::Frozen(_) | Type::Tuple(_) | Type::Row(_)) => self.list_len(value.0),
            (Builtin::Repr, Type::Str) => self.runtime(&rt::STR_REPR, vec![value.0]),
            (Builtin::Repr, Type::Class(_) | Type::Function(_)) => self.runtime(&rt::OBJECT_REPR, vec![value.0]),
            (Builtin::Str, Type::Class(_) | Type::Function(_)) => self.runtime(&rt::OBJECT_TO_STR, vec![value.0]),
            (Builtin::Len, Type::Class(_)) => self.runtime_line(&rt::OBJECT_LEN, vec![value.0], pos),
            (Builtin::Repr, _) => self.builtin(Builtin::Str, value, pos),
            (Builtin::Str, Type::Tuple(_) | Type::Row(_)) => self.runtime(&rt::TUPLE_TO_STR, vec![value.0]),
            (Builtin::Str, Type::List(_)) => self.runtime(&rt::LIST_TO_STR, vec![value.0]),
            (Builtin::Str, Type::Dict(..)) => self.runtime(&rt::DICT_TO_STR, vec![value.0]),
            (Builtin::Str, Type::Set(_)) => self.runtime(&rt::SET_TO_STR, vec![value.0]),
            (Builtin::Len, _) => self.runtime(&rt::STR_LEN, vec![value.0]),
            (Builtin::Str, Type::None) => self.string("None"),
            (Builtin::Str, Type::Float) => self.runtime(&rt::FLOAT_TO_STR, vec![value.0]),
            (Builtin::Str, Type::Bool) => self.runtime(&rt::BOOL_TO_STR, vec![value.0]),
            (Builtin::Str, _) => self.runtime(&rt::INT_TO_STR, vec![value.0]),
            (Builtin::Abs, Type::Float) => self.define(|dst| Instruction::FloatAbs { dst, src: value.0 }),
            (Builtin::Abs, _) => {
                let value = self.to_int(value);
                let zero = self.int(0);
                let negative =
                    self.define(|dst| Instruction::IntCompare { dst, op: CompareOp::Lt, lhs: value, rhs: zero });
                self.choose(negative, Type::Int, |s| s.negate(value, pos), |_| value)
            }
        }
    }

    fn binary(&mut self, expr: &Expr, left: &Expr, op: BinaryOp, right: &Expr) -> Reg {
        let pos = expr.pos;
        if matches!(left.ty, Type::Optional(_)) || matches!(right.ty, Type::Optional(_)) {
            return self.binary_with_none(expr, left, op, right);
        }
        if let (Type::Tuple(first), Type::Tuple(second)) = (left.ty, right.ty) {
            let lhs = self.operand_before(left, &[right]);
            let rhs = self.operand(right);
            let mut items = self.tuple_items(lhs.value.0, first, 0..first.len());
            items.extend(self.tuple_items(rhs.value.0, second, 0..second.len()));
            let result = self.tuple(items);
            self.done(rhs);
            self.done(lhs);
            return result;
        }
        if expr.ty == Type::Big || (expr.ty != Type::Float || op == BinaryOp::Div) && self.is_big(left, right) {
            return self.big_binary(expr, left, op, right);
        }
        if expr.ty.is_heap() {
            let is_list = !matches!(expr.ty, Type::Str | Type::Bytes);
            if is_list && op == BinaryOp::Add {
                self.at = pos;
                // Reports lists that look different.
                self.needs_conversion(left.ty, expr.ty);
                self.needs_conversion(right.ty, expr.ty);
                let lhs = self.operand_before(left, &[right]);
                let rhs = self.operand(right);
                let result = self.runtime(&rt::LIST_CONCAT, vec![lhs.value.0, rhs.value.0]);
                self.done(rhs);
                self.done(lhs);
                return result;
            }
            if op == BinaryOp::Add {
                let target = self.expr(left);
                return self.append(target, right);
            }
            let (lhs, rhs) = (self.operand_before(left, &[right]), self.operand(right));
            let (sequence, count) = if left.ty.is_heap() { (lhs, rhs) } else { (rhs, lhs) };
            let count = self.to_int(count.value);
            let function = if is_list { &rt::LIST_REPEAT } else { &rt::STR_REPEAT };
            let line = self.int(pos.line as i64);
            let result = self.runtime(function, vec![sequence.value.0, count, line]);
            self.done(sequence);
            return result;
        }
        let lhs = (self.number(left), if left.ty == Type::Big { Type::Float } else { left.ty });
        let rhs = (self.number(right), if right.ty == Type::Big { Type::Float } else { right.ty });
        let bits = match (op, &right.kind) {
            (BinaryOp::BitAnd, _) => Some(Bits::And),
            (BinaryOp::BitOr, _) => Some(Bits::Or),
            (BinaryOp::BitXor, _) => Some(Bits::Xor),
            (BinaryOp::Shr, ExprKind::Int(0..=63)) => Some(Bits::Shr),
            _ => None,
        };
        if let Some(op) = bits {
            let (lhs, rhs) = if expr.ty == Type::Bool { (lhs.0, rhs.0) } else { (self.to_int(lhs), self.to_int(rhs)) };
            return self.define(|dst| Instruction::IntBits { dst, op, lhs, rhs });
        }
        let simple = match op {
            BinaryOp::Add => Some(Arith::Add),
            BinaryOp::Sub => Some(Arith::Sub),
            BinaryOp::Mul => Some(Arith::Mul),
            _ => None,
        };
        let ints = left.ty != Type::Float && right.ty != Type::Float;
        // int / int has its own division, because it must round only once.
        if expr.ty == Type::Int || (ints && op == BinaryOp::Div) {
            let (lhs, rhs) = (self.to_int(lhs), self.to_int(rhs));
            if let Some(op) = simple {
                let target = self.noting_at(expr.pos);
                return self.define(|dst| Instruction::IntChecked { dst, op, lhs, rhs, line: pos.line, target });
            }
            let function = match (op, &right.kind) {
                (BinaryOp::FloorDiv, ExprKind::Int(divisor @ 1..)) => {
                    return self.define(|dst| Instruction::IntFloorDivConst { dst, lhs, divisor: *divisor });
                }
                (BinaryOp::Mod, ExprKind::Int(divisor @ 1..)) => {
                    return self.define(|dst| Instruction::IntModConst { dst, lhs, divisor: *divisor });
                }
                (BinaryOp::FloorDiv, _) => &rt::INT_FLOOR_DIV,
                (BinaryOp::Mod, _) => &rt::INT_MOD,
                (BinaryOp::Pow, _) => &rt::INT_POW,
                (BinaryOp::Shl, _) => &rt::INT_SHL,
                (BinaryOp::Shr, _) => &rt::INT_SHR,
                _ => &rt::INT_DIV,
            };
            return self.runtime_line(function, vec![lhs, rhs], pos);
        }
        let (lhs, rhs) = (self.to_float(lhs), self.to_float(rhs));
        if let Some(op) = simple {
            return self.define(|dst| Instruction::FloatArith { dst, op, lhs, rhs });
        }
        let function = match op {
            BinaryOp::FloorDiv => &rt::FLOAT_FLOOR_DIV,
            BinaryOp::Mod => &rt::FLOAT_MOD,
            BinaryOp::Pow => &rt::FLOAT_POW,
            _ => &rt::FLOAT_DIV,
        };
        self.runtime_line(function, vec![lhs, rhs], pos)
    }

    /// `a < b < c` is `a < b and b < c`, with `b` evaluated once. Finishes with
    /// `left`.
    fn comparison(&mut self, left: Operand, rest: &[(CompareOp, Expr)]) -> Reg {
        let (op, right) = &rest[0];
        let later: Vec<&Expr> = rest[1..].iter().map(|(_, e)| e).collect();
        let hooks = left.value.1.has_hooks() || right.ty.has_hooks() || later.iter().any(|e| e.ty.has_hooks());
        let right = self.operand_unless(hooks, right, &later);
        let result = self.compare(left.value, *op, right.value);
        self.done(left);
        if rest.len() == 1 {
            self.done(right);
            return result;
        }
        let otherwise = |s: &mut Self| {
            s.done(right);
            result
        };
        self.choose(result, Type::Bool, |s| s.comparison(right, &rest[1..]), otherwise)
    }

    /// Whether two values are the same object. None is only the same as None.
    fn same_object(&mut self, left: Value, right: Value) -> Reg {
        let nullable = |ty: Type| ty == Type::None || ty.is_nullable();
        match (left.1, right.1) {
            (Type::None, Type::Optional(_)) => return self.is_none(right),
            (Type::Optional(_), Type::None) => return self.is_none(left),
            _ => {}
        }
        if (left.1.is_heap() && right.1.is_heap()) || (nullable(left.1) && nullable(right.1)) {
            // None is a zero, whether it is known to be None or not.
            return self.define(|dst| Instruction::IntCompare { dst, op: CompareOp::Eq, lhs: left.0, rhs: right.0 });
        }
        self.bool(false)
    }

    fn compare(&mut self, left: Value, op: CompareOp, right: Value) -> Reg {
        let known = |ty: Type| !matches!(ty, Type::None | Type::Unknown | Type::Optional(_));
        let equality = matches!(op, CompareOp::Eq | CompareOp::Ne);
        if equality && known(left.1) && known(right.1) && left.1.is_unlike(right.1) && !left.1.is_mixed() && !right.1.is_mixed() {
            return self.bool(op == CompareOp::Ne);
        }
        match (left.1, right.1) {
            (a, b) if a.is_mixed() || b.is_mixed() => self.compare_kinds(left, op, right),
            (Type::Optional(_), _) | (_, Type::Optional(_)) => self.compare_with_none(left, op, right),
            (Type::None, other) | (other, Type::None) => {
                let same = if other == Type::None || other.is_nullable() {
                    self.same_object(left, right)
                } else {
                    self.bool(false)
                };
                if op == CompareOp::Ne { self.not(same) } else { same }
            }
            (Type::Class(_), _) if left.1.has_hooks() || right.1.has_hooks() => {
                let (op, line) = (self.int(op as i64), self.int(self.line as i64));
                self.runtime(&rt::OBJECT_COMPARE, vec![left.0, right.0, op, line])
            }
            (Type::Function(_), Type::Function(_)) => {
                // Two values of `object.method` can be equal.
                let (op, line) = (self.int(op as i64), self.int(self.line as i64));
                self.runtime(&rt::OBJECT_COMPARE, vec![left.0, right.0, op, line])
            }
            (Type::Class(_) | Type::Function(_) | Type::Task(_) | Type::Iterator(_) | Type::Coroutine(_), _) => {
                let same = self.same_object(left, right);
                if op == CompareOp::Ne { self.not(same) } else { same }
            }
            (Type::List(_) | Type::Tuple(_) | Type::Row(_), _) if !matches!(op, CompareOp::Eq | CompareOp::Ne) => {
                let is_tuple = left.1.is_tuple();
                let function = if is_tuple { &rt::TUPLE_COMPARE } else { &rt::LIST_COMPARE };
                let (op, line) = (self.int(op as i64), self.int(self.line as i64));
                self.runtime(function, vec![left.0, right.0, op, line])
            }
            (Type::Set(_) | Type::Frozen(_), _) => {
                let code = match op {
                    CompareOp::Eq | CompareOp::Ne => 5,
                    CompareOp::Le => 0,
                    CompareOp::Lt => 1,
                    CompareOp::Ge => 2,
                    CompareOp::Gt => 3,
                };
                let code = self.int(code);
                let result = self.runtime(&rt::SET_COMPARE, vec![left.0, right.0, code]);
                self.check_key(left.1);
                if op == CompareOp::Ne { self.not(result) } else { result }
            }
            (Type::List(_) | Type::Dict(..) | Type::Tuple(_) | Type::Row(_), _) => {
                let function = match left.1 {
                    Type::Dict(..) => &rt::DICT_EQUAL,
                    Type::Tuple(_) | Type::Row(_) => &rt::TUPLE_EQUAL,
                    _ => &rt::LIST_EQUAL,
                };
                let equal = self.runtime(function, vec![left.0, right.0]);
                if op == CompareOp::Ne { self.not(equal) } else { equal }
            }
            (Type::Str | Type::Bytes, _) => {
                let lhs = self.runtime(&rt::STR_COMPARE, vec![left.0, right.0]);
                let rhs = self.int(0);
                self.define(|dst| Instruction::IntCompare { dst, op, lhs, rhs })
            }
            (Type::Complex, _) | (_, Type::Complex) => {
                let mut args = Vec::new();
                for (src, ty) in [left, right] {
                    args.push(self.int(kind(ty)));
                    args.push(self.define(|dst| Instruction::ToItem { dst, src }));
                }
                let equal = self.runtime(&rt::KINDS_EQUAL, args);
                if op == CompareOp::Ne { self.not(equal) } else { equal }
            }
            (Type::Big, _) => self.big_compare(left.0, op, right),
            (Type::Float, Type::Float) => {
                self.define(|dst| Instruction::FloatCompare { dst, op, lhs: left.0, rhs: right.0 })
            }
            (Type::Float, _) | (_, Type::Big) => {
                let mirrored = match op {
                    CompareOp::Eq | CompareOp::Ne => op,
                    CompareOp::Lt => CompareOp::Gt,
                    CompareOp::Le => CompareOp::Ge,
                    CompareOp::Gt => CompareOp::Lt,
                    CompareOp::Ge => CompareOp::Le,
                };
                self.compare(right, mirrored, left)
            }
            (_, Type::Float) => {
                let int = self.to_int(left);
                let op = self.int(op as i64);
                self.runtime(&rt::INT_FLOAT_COMPARE, vec![int, right.0, op])
            }
            _ => {
                let (lhs, rhs) = (self.to_int(left), self.to_int(right));
                self.define(|dst| Instruction::IntCompare { dst, op, lhs, rhs })
            }
        }
    }
}
