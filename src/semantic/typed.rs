//! The typed tree: names are resolved and every expression has a static type.

use super::nested::{self, Nested};
use super::Equality;
use crate::copies;
use crate::runtime::Native;
use crate::error::Pos;
use crate::parser::ast::{BinaryOp, CompareOp};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Type {
    /// An integer with 64 bits.
    Int,
    /// An integer of any size.
    Big,
    Float,
    Complex,
    Bool,
    Str,
    Bytes,
    None,
    /// A list whose items all have the given type.
    List(&'static Type),
    /// A dict's key and value types.
    Dict(&'static Type, &'static Type),
    /// The type of a set's items.
    Set(&'static Type),
    /// The same for a `frozenset`.
    Frozen(&'static Type),
    /// The types of a tuple's items.
    Tuple(&'static [Type]),
    /// A tuple with any number of items, which all have the given type. In
    /// memory it looks like any other tuple.
    Row(&'static Type),
    /// An object of a class or one of its subclasses, or `None`.
    Class(Class),
    /// One of some functions, or `None`.
    Function(Functions),
    /// A number, text or container, or `None`.
    Optional(&'static Type),
    /// One of several types, which each value knows itself. They are in a fixed
    /// order, and values of any two of them can be told apart, see
    /// [`Type::is_like`]. None is not one of them.
    Mixed(&'static [Type]),
    /// What `json.loads` returns: a bool, number or text, or a list or dict of such
    /// values, each of which can also be None. It is like a [`Type::Mixed`] that
    /// contains itself, see [`Type::members`].
    Json,
    /// The same for other values, which programs put into each other.
    Nested(Nested),
    /// A generator, or what `iter`, `enumerate` and the like return.
    Iterator(&'static Steps),
    /// What calling an `async` function returns, with the type of its result.
    Coroutine(&'static Type),
    /// What `asyncio` runs or waits for, with the type of its result.
    Task(&'static Type),
    /// `d.keys()` and the like. The value is the dict, whose key and value types
    /// follow.
    View(View, &'static Type, &'static Type),
    /// Not inferred yet. In a finished [`Program`] it only appears as the item
    /// type of lists and dicts that are always empty.
    Unknown,
}

/// The types of what goes in and out of an iterator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Steps {
    pub item: Type,
    /// What `send` passes, which is then the value of `yield`.
    pub sent: Type,
    /// What the generator returns, which is the value of `yield from`.
    pub result: Type,
    /// Whether it is an asynchronous generator, which can wait before each item.
    pub waits: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum View {
    Keys,
    Values,
    Items,
}

impl View {
    pub fn keys(self) -> bool {
        self != View::Values
    }

    pub fn values(self) -> bool {
        self != View::Keys
    }

    pub fn name(self) -> &'static str {
        match self {
            View::Keys => "keys",
            View::Values => "values",
            View::Items => "items",
        }
    }
}

/// What is known about a class before types are inferred. Lives as long as the
/// compiler runs, like types.
#[derive(Debug)]
pub struct ClassInfo {
    pub id: usize,
    /// With those of the classes around it, as in `Outer.Inner`.
    pub name: String,
    /// The classes it derives from, in the order of a search.
    pub order: Vec<Class>,
    /// The same for all classes that have a common base class or subclass.
    pub group: usize,
    /// The attributes of its objects with their indexes in
    /// [`Program::fields`]. The position is where the attribute is stored.
    /// Unused positions have an empty name.
    pub fields: Vec<(String, usize)>,
    /// Whether the class, or any class it is related to, defines methods that
    /// printing or comparing calls, such as `__eq__`.
    pub has_hooks: bool,
    /// Whether objects of exactly this class can be dict keys.
    pub is_hashable: bool,
    /// Whether objects of this class or some subclass can.
    pub can_hash: bool,
    /// Whether objects can be compared with `<`.
    pub is_ordered: bool,
    /// Whether `namedtuple` makes the class, or one that it derives from.
    pub is_named_tuple: bool,
    /// The type of the values of an `IntEnum` or `StrEnum`, if comparing its members
    /// compares these.
    pub value: Option<Type>,
    /// Whether the class derives from `BaseException`.
    pub is_exception: bool,
}

#[derive(Clone, Copy)]
pub struct Class(pub &'static ClassInfo);

impl PartialEq for Class {
    fn eq(&self, other: &Class) -> bool {
        self.0.id == other.0.id
    }
}

impl Eq for Class {}

impl std::hash::Hash for Class {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.id.hash(state);
    }
}

impl fmt::Debug for Class {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.name)
    }
}

/// What is known about a function that is used as a value.
#[derive(Debug)]
pub struct FunctionInfo {
    /// The index in [`Program::values`].
    pub id: usize,
    pub name: String,
    /// How it is printed, without the address and what it is bound to.
    pub description: String,
}

/// Functions that a value can be, ordered by `id`. Knowing them all, a call can
/// be compiled for each one. Functions that capture variables also stand for
/// one particular specialization of the function around them.
#[derive(Clone, Copy)]
pub struct Functions(pub &'static [&'static FunctionInfo]);

impl PartialEq for Functions {
    fn eq(&self, other: &Functions) -> bool {
        self.0.iter().map(|f| f.id).eq(other.0.iter().map(|f| f.id))
    }
}

impl Eq for Functions {}

impl std::hash::Hash for Functions {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.iter().for_each(|f| f.id.hash(state));
    }
}

impl fmt::Debug for Functions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.0.iter().map(|f| &f.name)).finish()
    }
}

impl Functions {
    fn union(self, other: Functions) -> Functions {
        let mut all = self.0.to_vec();
        all.extend(other.0.iter().filter(|f| self.0.iter().all(|known| known.id != f.id)));
        if all.len() == self.0.len() {
            return self;
        }
        all.sort_by_key(|f| f.id);
        Functions(all.leak())
    }
}

impl Class {
    /// The class itself and those it derives from, in the order in which they
    /// are searched for methods.
    pub fn ancestors(self) -> impl Iterator<Item = Class> {
        std::iter::once(self).chain(self.0.order.iter().copied())
    }

    pub fn is_a(self, other: Class) -> bool {
        self.ancestors().any(|class| class == other)
    }

    /// Where an attribute is, if objects of the class can have it.
    pub fn field(self, name: &str) -> Option<Field> {
        let slot = self.0.fields.iter().position(|(n, _)| !n.is_empty() && n == name)?;
        Some(Field { slot, id: self.0.fields[slot].1 })
    }
}

/// An attribute: its position in objects and in [`Program::fields`].
#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub slot: usize,
    pub id: usize,
}

/// Bounds types like that of `x` in `x = [x]`, which would grow for ever.
pub const MAX_DEPTH: u32 = 8;

thread_local! {
    /// Whether the program uses the module `json`.
    pub static USES_JSON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// What else can be in JSON values, because a function such as `object_hook` makes it.
    pub static JSON_EXTRAS: std::cell::Cell<&'static [Type]> = const { std::cell::Cell::new(&[]) };
}

/// Tuples with more lengths than this in one place have a [`Type::Row`].
const MAX_LENGTHS: usize = 4;

impl Type {
    pub fn is_numeric(self) -> bool {
        matches!(self, Type::Int | Type::Big | Type::Float | Type::Bool)
    }

    /// Whether values are pointers to reference-counted objects.
    pub fn is_heap(self) -> bool {
        matches!(self, Type::Big | Type::Complex | Type::Str | Type::Bytes | Type::List(_) | Type::Dict(..) | Type::Set(_) | Type::Frozen(_) | Type::Tuple(_) | Type::Row(_))
            || matches!(self, Type::Iterator(_) | Type::Coroutine(_) | Type::Task(_) | Type::View(..) | Type::Mixed(_) | Type::Json | Type::Nested(_))
            || self.is_nullable()
            || matches!(self, Type::Optional(inner) if inner.is_heap())
    }

    /// The type of the values other than `None`. Classes keep their type.
    pub fn some(self) -> Type {
        if let Type::Optional(inner) = self { *inner } else { self }
    }

    /// The type of values that can also be `None`.
    pub fn or_none(self) -> Type {
        match self {
            Type::Unknown | Type::None => Type::None,
            Type::Class(_) | Type::Function(_) | Type::Optional(_) => self,
            _ => Type::Optional(self.leak()),
        }
    }

    /// Whether `None` is a value of the type.
    pub fn can_be_none(self) -> bool {
        matches!(self, Type::None | Type::Optional(_)) || self.is_nullable()
    }

    /// Whether values are objects or functions, or else `None`, which is then a
    /// null pointer.
    pub fn is_nullable(self) -> bool {
        matches!(self, Type::Class(_) | Type::Function(_))
    }

    /// Types live as long as the compiler runs.
    pub(super) fn leak(self) -> &'static Type {
        match self {
            Type::Int => &Type::Int,
            Type::Big => &Type::Big,
            Type::Float => &Type::Float,
            Type::Complex => &Type::Complex,
            Type::Bool => &Type::Bool,
            Type::Str => &Type::Str,
            Type::Bytes => &Type::Bytes,
            Type::None => &Type::None,
            Type::Unknown => &Type::Unknown,
            Type::Json => &Type::Json,
            _ => {
                Box::leak(Box::new(self))
            }
        }
    }

    /// The type of a list of `self`.
    pub fn list(self) -> Type {
        Type::List(self.leak())
    }

    /// The type of a set of `self`.
    pub fn set(self) -> Type {
        Type::Set(self.leak())
    }

    /// The type of a frozenset of `self`.
    pub fn frozen(self) -> Type {
        Type::Frozen(self.leak())
    }

    /// The type of a tuple with any number of items of type `self`.
    pub fn row(self) -> Type {
        Type::Row(self.leak())
    }

    /// Whether this is the type of sets or frozensets.
    pub fn is_set(self) -> bool {
        matches!(self, Type::Set(_) | Type::Frozen(_))
    }

    /// The same type of set with other items.
    pub fn set_of(self, item: Type) -> Type {
        if let Type::Frozen(_) = self { item.frozen() } else { item.set() }
    }

    pub fn is_tuple(self) -> bool {
        matches!(self, Type::Tuple(_) | Type::Row(_))
    }

    /// The types of the first `count` items of a tuple.
    pub fn tuple_types(self, count: usize) -> Vec<Type> {
        match self {
            Type::Tuple(items) => items.to_vec(),
            ty => vec![ty.item(); count],
        }
    }

    pub fn dict(key: Type, value: Type) -> Type {
        Type::Dict(key.leak(), value.leak())
    }

    pub fn tuple(items: Vec<Type>) -> Type {
        Type::Tuple(items.leak())
    }

    pub fn iterator(item: Type, sent: Type, result: Type) -> Type {
        Type::Iterator(Box::leak(Box::new(Steps { item, sent, result, waits: false })))
    }

    /// The same as one that can wait, if `waits` is set.
    fn waiting(self, waits: bool) -> Type {
        match self {
            Type::Iterator(steps) if waits => Type::Iterator(Box::leak(Box::new(Steps { waits, ..*steps }))),
            ty => ty,
        }
    }

    /// An asynchronous generator.
    pub fn async_iterator(item: Type, sent: Type) -> Type {
        Type::iterator(item, sent, Type::None).waiting(true)
    }

    pub fn is_async_iterator(self) -> bool {
        matches!(self, Type::Iterator(steps) if steps.waits)
    }

    /// An iterator of which only the items matter.
    pub fn yields(item: Type) -> Type {
        Type::iterator(item, Type::Unknown, Type::Unknown)
    }

    pub fn coroutine(result: Type) -> Type {
        Type::Coroutine(result.leak())
    }

    pub fn task(result: Type) -> Type {
        Type::Task(result.leak())
    }

    /// A view of a dict with the given type.
    pub fn view(view: View, dict: Type) -> Type {
        Type::View(view, dict.key().leak(), dict.item().leak())
    }

    /// The type of the dict of a view.
    pub fn viewed(self) -> Type {
        if let Type::View(_, key, value) = self { Type::Dict(key, value) } else { self }
    }

    /// The types in one of the types for iterators, tasks and views. The flags
    /// say which of them can stay unknown.
    pub fn parts(self) -> Option<Vec<(Type, bool)>> {
        Some(match self {
            Type::Iterator(steps) => vec![(steps.item, false), (steps.sent, true), (steps.result, true)],
            Type::Coroutine(result) | Type::Task(result) => vec![(*result, false)],
            Type::View(_, key, value) => vec![(*key, false), (*value, false)],
            _ => return None,
        })
    }

    /// Joins the parts of two types of the same form.
    fn join_parts(self, other: Type, join: fn(Type, Type) -> Option<Type>) -> Option<Type> {
        Some(match (self, other) {
            (Type::List(a), Type::List(b)) => join(*a, *b)?.list(),
            (Type::Set(a), Type::Set(b)) => join(*a, *b)?.set(),
            (Type::Frozen(a), Type::Frozen(b)) => join(*a, *b)?.frozen(),
            (Type::Row(a), Type::Row(b)) => join(*a, *b)?.row(),
            (Type::Tuple(items), Type::Row(item)) | (Type::Row(item), Type::Tuple(items)) => {
                items.iter().try_fold(*item, |all, item| join(all, *item))?.row()
            }
            (Type::Dict(k, v), Type::Dict(l, w)) => Type::dict(join(*k, *l)?, join(*v, *w)?),
            (Type::Tuple(a), Type::Tuple(b)) if a.len() == b.len() => {
                Type::tuple(a.iter().zip(b).map(|(a, b)| join(*a, *b)).collect::<Option<_>>()?)
            }
            (Type::Iterator(a), Type::Iterator(b)) => {
                Type::iterator(join(a.item, b.item)?, join(a.sent, b.sent)?, join(a.result, b.result)?).waiting(a.waits || b.waits)
            }
            (Type::Coroutine(a), Type::Coroutine(b)) => Type::coroutine(join(*a, *b)?),
            (Type::Task(a), Type::Task(b)) => Type::task(join(*a, *b)?),
            (Type::View(view, k, v), Type::View(other, l, w)) if view == other => {
                Type::View(view, join(*k, *l)?.leak(), join(*v, *w)?.leak())
            }
            _ => return None,
        })
    }

    /// Whether two types have the same form, and `test` holds for their parts.
    fn same_form(self, other: Type, test: fn(Type, Type) -> bool) -> bool {
        let same = std::mem::discriminant(&self) == std::mem::discriminant(&other);
        let view = |ty| if let Type::View(view, ..) = ty { Some(view) } else { None };
        let (Some(a), Some(b)) = (self.parts(), other.parts()) else { return false };
        same && view(self) == view(other)
            && a.into_iter().zip(b).all(|((a, optional), (b, _))| {
                (optional && (a == Type::Unknown || b == Type::Unknown)) || test(a, b)
            })
    }

    /// The common type of a tuple's items, if there is one.
    pub fn common_item(self) -> Option<Type> {
        if let Type::Row(item) = self {
            return Some(*item);
        }
        let Type::Tuple(items) = self else { return None };
        items.iter().try_fold(Type::Unknown, |common, item| common.mix(*item))
    }

    /// Whether values can be dict keys: what they are equal to must never change.
    pub fn is_hashable(self) -> bool {
        match self {
            Type::List(_) | Type::Dict(..) | Type::Set(_) | Type::View(..) => false,
            Type::Tuple(items) | Type::Mixed(items) => items.iter().all(|item| item.is_hashable()),
            Type::Row(item) => item.is_hashable(),
            Type::Optional(inner) => inner.is_hashable(),
            Type::Class(class) => class.0.can_hash,
            // The program finds out whether it is a list.
            Type::Nested(nest) => nest.leaves().iter().all(|ty| ty.is_hashable()),
            _ => true,
        }
    }

    /// Why values cannot be dict keys, if so.
    pub fn unhashable(self) -> Option<&'static str> {
        let reason = if let Type::Class(_) = self.some() { "its class defines __eq__ but not __hash__" } else { "it can change" };
        (!self.is_hashable()).then_some(reason)
    }

    /// Whether values can be compared with `<`.
    pub fn is_ordered(self) -> bool {
        match self {
            Type::None | Type::Complex | Type::Dict(..) | Type::Set(_) | Type::Frozen(_) | Type::Function(_) => false,
            Type::Iterator(_) | Type::Coroutine(_) | Type::Task(_) | Type::View(..) => false,
            Type::List(item) | Type::Row(item) => item.is_ordered(),
            // Items that are both None are equal, so the others can decide.
            Type::Tuple(items) => items.iter().all(|item| *item == Type::None || item.is_ordered()),
            // Fails when it meets None.
            Type::Optional(inner) => inner.is_ordered(),
            // So does this if two values do not go together.
            Type::Mixed(all) => all.iter().any(|ty| ty.is_ordered()),
            Type::Class(class) => class.0.is_ordered,
            _ => true,
        }
    }

    /// Whether printing or comparing values can call methods of the program.
    pub fn has_hooks(self) -> bool {
        match self {
            Type::Class(class) => class.0.has_hooks,
            // It can be a list where a key is needed, or contain itself.
            Type::Json | Type::Nested(_) => true,
            Type::List(item) | Type::Set(item) | Type::Frozen(item) | Type::Row(item) => item.has_hooks(),
            Type::Dict(key, value) => key.has_hooks() || value.has_hooks(),
            Type::Tuple(items) | Type::Mixed(items) => items.iter().any(|item| item.has_hooks()),
            Type::Optional(inner) => inner.has_hooks(),
            Type::View(_, key, value) => key.has_hooks() || value.has_hooks(),
            _ => false,
        }
    }

    /// The type of `x[...]` if `x` has this type.
    pub fn item(self) -> Type {
        match self {
            Type::List(item) | Type::Set(item) | Type::Frozen(item) | Type::Row(item) | Type::Dict(_, item) => *item,
            Type::Str => Type::Str,
            Type::Bytes => Type::Int,
            Type::Iterator(steps) => steps.item,
            _ => Type::Unknown,
        }
    }

    /// The key type of a dict, or the type of a set's items.
    pub fn key(self) -> Type {
        if let Type::Dict(key, _) | Type::Set(key) | Type::Frozen(key) = self { *key } else { Type::Unknown }
    }

    pub fn has_unknown(self) -> bool {
        match self {
            Type::Unknown => true,
            Type::List(item) | Type::Set(item) | Type::Frozen(item) | Type::Row(item) => item.has_unknown(),
            Type::Dict(key, value) => key.has_unknown() || value.has_unknown(),
            Type::Tuple(items) | Type::Mixed(items) => items.iter().any(|item| item.has_unknown()),
            Type::Optional(inner) => inner.has_unknown(),
            Type::Nested(nest) => nest.keys().is_some_and(|keys| keys.has_unknown()),
            _ => self.parts().is_some_and(|parts| parts.iter().any(|(ty, optional)| !optional && ty.has_unknown())),
        }
    }

    /// Containers of which nothing is known hold integers then.
    pub fn filled(self) -> Type {
        let item = |ty: Type| if ty == Type::Unknown { Type::Int } else { ty.filled() };
        match self {
            Type::List(ty) => item(*ty).list(),
            Type::Row(ty) => item(*ty).row(),
            Type::Set(ty) | Type::Frozen(ty) => self.set_of(item(*ty)),
            Type::Dict(key, value) => Type::dict(item(*key), item(*value)),
            Type::Tuple(items) => Type::tuple(items.iter().map(|ty| item(*ty)).collect()),
            Type::Optional(inner) => inner.filled().or_none(),
            Type::Nested(nest) if nest.keys() == Some(Type::Unknown) => nested::join(self, Type::dict(Type::Big, Type::None)).unwrap_or(self),
            // Futures that never get a result
            Type::Task(Type::Unknown) => Type::task(Type::None),
            _ => self,
        }
    }

    pub fn depth(self) -> u32 {
        match self {
            Type::Tuple(items) => 1 + items.iter().map(|item| item.depth()).max().unwrap_or(0),
            Type::List(item) | Type::Set(item) | Type::Frozen(item) | Type::Row(item) | Type::Dict(_, item) => 1 + item.depth(),
            Type::Optional(inner) => inner.depth(),
            Type::Mixed(all) => all.iter().map(|ty| ty.depth()).max().unwrap_or(0),
            _ => self.parts().map_or(0, |parts| 1 + parts.iter().map(|(ty, _)| ty.depth()).max().unwrap_or(0)),
        }
    }

    /// Combines what is known about one type from two places. `None` if they
    /// contradict each other, unless values are known to have several types.
    pub fn merge(self, other: Type) -> Option<Type> {
        let merged = match (self, other) {
            (a, b) if a == b => a,
            (Type::Unknown, known) | (known, Type::Unknown) => known,
            (Type::Int, Type::Big) | (Type::Big, Type::Int) => Type::Big,
            // These types include None.
            (Type::None, ty) | (ty, Type::None) if ty.is_nullable() => ty,
            (Type::Function(a), Type::Function(b)) => Type::Function(a.union(b)),
            (Type::Class(a), Type::Class(b)) => {
                for (a, b) in a.ancestors().flat_map(|a| b.ancestors().map(move |b| (a, b))) {
                    if copies::are_copies(&a.0.name, &b.0.name) {
                        // The program is typed again, so this does not matter.
                        copies::meet(&a.0.name, &b.0.name);
                        return Some(Type::Class(if a.0.id < b.0.id { a } else { b }));
                    }
                }
                // The last one is the most special one.
                Type::Class(a.ancestors().filter(|class| b.is_a(*class)).max_by_key(|class| class.0.id)?)
            }
            (Type::None, ty) | (ty, Type::None) => ty.or_none(),
            (Type::Optional(a), Type::Optional(b)) => a.merge(*b)?.or_none(),
            (Type::Optional(a), b) | (b, Type::Optional(a)) => a.merge(b)?.or_none(),
            (Type::Mixed(_) | Type::Json | Type::Nested(_), _) | (_, Type::Mixed(_) | Type::Json | Type::Nested(_)) => self.mix(other)?,
            (a, b) => a.join_parts(b, Type::merge)?,
        };
        merged.limited()
    }

    /// Whether this is an object of a class that `namedtuple` makes.
    pub fn is_named_tuple(self) -> bool {
        matches!(self, Type::Class(class) if class.0.is_named_tuple)
    }

    /// Whether this is an object of a library class that is a dict in Python.
    pub fn is_dict_object(self) -> bool {
        let Type::Class(class) = self else { return false };
        class.ancestors().any(|class| copies::original(&class.0.name) == Some(copies::DICT))
    }

    /// Notes that values of the two types are compared. Copies of a class must
    /// be the same one for that, see [`copies`].
    pub fn meet(self, other: Type) {
        let _ = self.mix(other);
    }

    // ---- Values of several types ----

    /// The type of what can have one type or the other. Where `merge` finds no
    /// common type, values have to say which type they have. `None` if the type
    /// would be nested too deeply, or if values could not be told apart.
    pub fn mix(self, other: Type) -> Option<Type> {
        let mixed = match (self, other) {
            (a, b) if a == b => a,
            (Type::Unknown, known) | (known, Type::Unknown) => known,
            (Type::None, ty) | (ty, Type::None) => ty.or_none(),
            (Type::Optional(a), b) | (b, Type::Optional(a)) => a.mix(b.some())?.or_none(),
            (Type::Json, ty) | (ty, Type::Json) if ty.is_json() => Type::Json,
            // The leaves are joined, and everything in containers looks the same already.
            (Type::Json | Type::Nested(_), _) | (_, Type::Json | Type::Nested(_)) => return nested::join(self, other),
            (a, b) if a.is_like(b) && !matches!(a, Type::Mixed(_)) => match a.join_parts(b, Type::mix) {
                Some(ty) => ty,
                None => a.merge(b)?,
            },
            _ => {
                let mut all = self.members();
                for ty in other.members() {
                    let mut ty = ty;
                    // Two classes can both have something in common with a third.
                    while let Some(at) = all.iter().position(|known| known.is_like(ty)) {
                        ty = all.remove(at).mix(ty)?;
                    }
                    all.push(ty);
                }
                let has = |test: fn(&Type) -> bool| all.iter().any(test);
                if has(|ty| matches!(ty, Type::Iterator(_))) && has(|ty| matches!(ty, Type::Coroutine(_))) {
                    return None;
                }
                // Where a tuple gets longer in a loop, there is no end to the
                // number of types.
                let is_fixed = |ty: &Type| matches!(ty, Type::Tuple(_));
                if all.iter().filter(|ty| is_fixed(ty)).count() > MAX_LENGTHS {
                    let (tuples, others): (Vec<Type>, Vec<Type>) = all.into_iter().partition(is_fixed);
                    let row = tuples.into_iter().try_fold(Type::Unknown.row(), |row, ty| row.mix(ty))?;
                    all = others;
                    all.push(row);
                }
                Type::one_of(all)
            }
        };
        mixed.limited()
    }

    /// The type of values that have one of these types.
    pub fn one_of(mut all: Vec<Type>) -> Type {
        if all.len() == 1 {
            return all[0];
        }
        all.sort_by_key(|ty| ty.form());
        if all == Type::Json.members() {
            return Type::Json;
        }
        let can_be_none = all.iter().any(|ty| ty.is_nullable());
        let mixed = Type::Mixed(all.leak());
        if can_be_none { mixed.or_none() } else { mixed }
    }

    /// The types that a value other than None can have.
    pub fn members(self) -> Vec<Type> {
        match self.some() {
            Type::Mixed(all) => all.to_vec(),
            Type::Json => {
                const VALUE: Type = Type::Optional(&Type::Json);
                let mut all = vec![Type::Big, Type::Bool, Type::Float, Type::Str, Type::List(&VALUE), Type::Dict(&Type::Str, &VALUE)];
                let extras = JSON_EXTRAS.get();
                if !extras.is_empty() {
                    all.extend(extras);
                    all.sort_by_key(|ty| ty.form());
                }
                all
            }
            Type::Nested(nest) => nest.members().to_vec(),
            Type::None | Type::Unknown => Vec::new(),
            ty => vec![ty],
        }
    }

    pub fn is_mixed(self) -> bool {
        matches!(self.some(), Type::Mixed(_) | Type::Json | Type::Nested(_))
    }

    /// Fails if a type contains others without an end, as with a list in itself.
    /// The part that repeats becomes a [`Type::Nested`] then, or in programs that use JSON,
    /// all of it a [`Type::Json`].
    fn limited(self) -> Option<Type> {
        if self.depth() <= MAX_DEPTH {
            return Some(self);
        }
        if USES_JSON.get() && self.is_json() {
            return Some(Type::Json.or_none());
        }
        nested::folded(self)
    }

    /// The type with JSON values in containers of which nothing is known.
    pub fn filled_with_json(self) -> Type {
        let item = |ty: Type| if ty == Type::Unknown { Type::Json.or_none() } else { ty.filled_with_json() };
        match self {
            Type::List(ty) => item(*ty).list(),
            Type::Dict(key, value) => Type::dict(if *key == Type::Unknown { Type::Str } else { *key }, item(*value)),
            Type::Tuple(all) => Type::tuple(all.iter().map(|ty| item(*ty)).collect()),
            Type::Row(ty) => item(*ty).row(),
            Type::Optional(ty) => ty.filled_with_json().or_none(),
            Type::Mixed(all) => Type::one_of(all.iter().map(|ty| ty.filled_with_json()).collect()),
            ty => ty,
        }
    }

    /// Whether every value can be part of a [`Type::Json`]. Containers then get
    /// items that say which type they have.
    pub fn is_json(self) -> bool {
        match self {
            Type::Bool | Type::Int | Type::Big | Type::Float | Type::Str | Type::None | Type::Unknown | Type::Json => true,
            Type::List(item) | Type::Optional(item) => item.is_json(),
            Type::Dict(key, value) => matches!(key, Type::Str | Type::Unknown) && value.is_json(),
            Type::Mixed(all) => all.iter().all(|ty| ty.is_json()),
            _ => JSON_EXTRAS.get().iter().any(|extra| match (self, extra) {
                (Type::Class(a), Type::Class(b)) => a.is_a(*b),
                _ => self == *extra,
            }),
        }
    }

    /// Lets JSON values have this type too. Returns whether that is new, or `None` if they
    /// cannot.
    pub fn add_to_json(self) -> Option<bool> {
        let mut is_new = false;
        for mut ty in self.members() {
            if ty.is_json() {
                continue;
            }
            if matches!(ty, Type::List(_) | Type::Dict(..) | Type::Iterator(_) | Type::Coroutine(_)) {
                return None;
            }
            let mut all = JSON_EXTRAS.get().to_vec();
            while let Some(at) = all.iter().position(|known| known.is_like(ty)) {
                ty = all.remove(at).mix(ty)?;
            }
            all.push(ty);
            is_new = JSON_EXTRAS.get() != all;
            JSON_EXTRAS.set(all.leak());
        }
        Some(is_new)
    }

    /// Whether the type of a value itself, or that of something in it, is mixed.
    pub fn has_mixed(self) -> bool {
        match self {
            Type::Mixed(_) | Type::Json | Type::Nested(_) => true,
            Type::List(item) | Type::Set(item) | Type::Frozen(item) | Type::Row(item) | Type::Optional(item) => item.has_mixed(),
            Type::Dict(key, value) => key.has_mixed() || value.has_mixed(),
            Type::Tuple(items) => items.iter().any(|item| item.has_mixed()),
            _ => self.parts().is_some_and(|parts| parts.iter().any(|(ty, _)| ty.has_mixed())),
        }
    }

    /// What tells types apart when the program runs, as far as it does not
    /// depend on classes.
    pub fn form(self) -> (u8, usize) {
        match self {
            Type::Int | Type::Big => (0, 0),
            Type::Bool => (1, 0),
            Type::Float => (2, 0),
            Type::Complex => (3, 0),
            Type::Str => (4, 0),
            Type::Bytes => (5, 0),
            Type::List(_) => (6, 0),
            Type::Dict(..) => (7, 0),
            Type::Set(_) => (8, 0),
            Type::Frozen(_) => (8, 1),
            Type::Tuple(items) => (9, items.len()),
            Type::Row(_) => (9, usize::MAX),
            Type::Class(class) => (10, class.0.id),
            Type::Function(_) => (11, 0),
            Type::Iterator(_) => (12, 0),
            Type::Coroutine(_) => (13, 0),
            Type::Task(_) => (14, 0),
            Type::View(view, ..) => (15, view as usize),
            Type::None | Type::Unknown | Type::Optional(_) | Type::Mixed(_) | Type::Json | Type::Nested(_) => (16, 0),
        }
    }

    /// Whether values of the types cannot be told apart, so that a mixed type
    /// has at most one of them.
    pub fn is_like(self, other: Type) -> bool {
        match (self, other) {
            (Type::Class(_), Type::Class(_)) => self.merge(other).is_some(),
            (Type::Row(_), other) | (other, Type::Row(_)) => other.is_tuple(),
            _ => self.form() == other.form(),
        }
    }

    /// What a type that includes this one says about the contents of values. A
    /// value itself keeps its type, as it can be converted.
    pub fn shaped(self, whole: Type) -> Type {
        let shaped = match (self.some(), whole.some()) {
            (Type::Mixed(all), whole) => {
                let shape = |ty: &Type| if whole.is_mixed() || ty.is_like(whole) { ty.shaped(whole) } else { *ty };
                Type::one_of(all.iter().map(shape).collect())
            }
            (Type::Json | Type::Nested(_), whole @ Type::Nested(_)) => whole,
            // If its lists hold more types than it knew, it has all of them.
            (ty @ (Type::Json | Type::Nested(_)), whole) => nested::held(whole).filter(|held| *held != ty).and_then(|held| nested::join(ty, held)).unwrap_or(ty),
            (ty, whole @ (Type::Json | Type::Nested(_))) => whole.members().into_iter().find(|other| ty.is_like(*other)).map_or(ty, |other| ty.shaped(other)),
            (ty, Type::Mixed(all)) => all.iter().find(|other| ty.is_like(**other)).map_or(ty, |other| ty.shaped(*other)),
            (Type::Tuple(a), Type::Tuple(b)) if a.len() == b.len() && whole.has_mixed() => {
                let items = a.iter().zip(b).map(|(a, b)| if *a == Type::Unknown { *b } else { a.shaped(*b) });
                let ty = Type::tuple(items.collect());
                return if matches!(whole, Type::Optional(_)) { ty.or_none() } else { ty };
            }
            // The items can be converted one by one, and their number is known.
            (Type::Tuple(items), Type::Row(whole)) => {
                Type::tuple(items.iter().map(|ty| if *ty == Type::Unknown { *whole } else { ty.shaped(*whole) }).collect())
            }
            _ => return whole,
        };
        if matches!(self, Type::Optional(_)) { shaped.or_none() } else { shaped }
    }

    /// Whether this has the type wanted, or could still turn out to have it.
    pub fn suits(self, wanted: Type) -> bool {
        self.merge(wanted).is_some() && self.has_mixed() == wanted.has_mixed()
    }

    /// Whether no value of one type can be equal to one of the other.
    pub fn is_unlike(self, other: Type) -> bool {
        let is_number = |ty: &Type| ty.is_numeric() || *ty == Type::Complex;
        let unlike = |a: &Type, b: &Type| {
            let hooks = a.has_hooks() || b.has_hooks();
            let (a, b) = (&a.counts_as(), &b.counts_as());
            !hooks && !(is_number(a) && is_number(b)) && !(a.is_set() && b.is_set()) && !a.is_like(*b)
        };
        let known = self != Type::Unknown && other != Type::Unknown;
        let others = other.members();
        known && !(self.can_be_none() && other.can_be_none())
            && self.members().iter().all(|a| others.iter().all(|b| unlike(a, b)))
    }

    /// Whether these are two builtin types whose values are never equal, such as a
    /// tuple and a number, also if methods of the program compare what is in them.
    pub fn is_other_kind(self, other: Type) -> bool {
        let is_plain = |ty: Type| !ty.is_mixed() && !matches!(ty, Type::Unknown | Type::None | Type::Optional(_) | Type::Class(_));
        let is_number = |ty: Type| ty.is_numeric() || ty == Type::Complex;
        is_plain(self) && is_plain(other)
            && !(is_number(self) && is_number(other)) && !(self.is_set() && other.is_set()) && !self.is_like(other)
    }
}

impl Type {
    /// The type of the values if this is an `IntEnum` or `StrEnum`, or else itself.
    pub fn counts_as(self) -> Type {
        match self {
            Type::Class(class) => class.0.value.unwrap_or(self),
            _ => self,
        }
    }

    /// What Python calls the type of a value that is not None.
    pub fn python_name(self) -> String {
        let name = self.some().to_string();
        let name = name.split('[').next().expect("there is always a first part");
        match name {
            "None" => "NoneType".into(),
            "big int" => "int".into(),
            name => name.into(),
        }
    }

    /// Whether `merge` would only have to widen object types, so that values of
    /// both types look the same to compiled code. Function types must be the
    /// same, so that every function gets its own copy of what it is passed to.
    pub fn is_compatible(self, other: Type) -> bool {
        match (self, other) {
            // Functions are compiled for each copy, so that these do not have to meet.
            (Type::Class(a), Type::Class(b)) if a.ancestors().any(|a| b.ancestors().any(|b| copies::are_copies(&a.0.name, &b.0.name))) => false,
            (Type::None | Type::Class(_), Type::None | Type::Class(_)) => self.merge(other).is_some(),
            (Type::List(a), Type::List(b)) | (Type::Set(a), Type::Set(b)) | (Type::Frozen(a), Type::Frozen(b)) | (Type::Row(a), Type::Row(b)) => a.is_compatible(*b),
            (Type::Dict(k, v), Type::Dict(l, w)) => k.is_compatible(*l) && v.is_compatible(*w),
            (Type::Tuple(a), Type::Tuple(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.is_compatible(*b)),
            (Type::Optional(a), Type::Optional(b)) => a.is_compatible(*b),
            (Type::Mixed(a), Type::Mixed(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.is_compatible(*b)),
            _ => self == other || self.same_form(other, Type::is_compatible),
        }
    }

    /// Whether a parameter of this type can take an argument of the other type
    /// as it is. Unlike above, a function can be one of several, and None can be
    /// passed where a function is expected.
    pub fn accepts(self, other: Type) -> bool {
        match (self, other) {
            (Type::Function(all), Type::Function(some)) => {
                some.0.iter().all(|info| all.0.iter().any(|known| known.id == info.id))
            }
            (Type::Function(_), Type::None) => true,
            (Type::List(a), Type::List(b)) | (Type::Set(a), Type::Set(b)) | (Type::Frozen(a), Type::Frozen(b)) | (Type::Row(a), Type::Row(b)) => a.accepts(*b),
            (Type::Dict(k, v), Type::Dict(l, w)) => k.accepts(*l) && v.accepts(*w),
            (Type::Tuple(a), Type::Tuple(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.accepts(*b)),
            (Type::Optional(a), Type::Optional(b)) => a.accepts(*b),
            (Type::Mixed(a), Type::Mixed(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.accepts(*b)),
            _ => self.is_compatible(other) || self.same_form(other, Type::accepts),
        }
    }
}

impl Type {
    /// Its name without the contents of what is in it.
    fn outline(self) -> String {
        match self {
            Type::Mixed(all) => all.iter().map(|ty| ty.outline()).collect::<Vec<_>>().join(" or "),
            Type::Optional(inner) => format!("{} or None", inner.outline()),
            Type::List(_) => "list[...]".into(),
            Type::Set(_) => "set[...]".into(),
            Type::Frozen(_) => "frozenset[...]".into(),
            Type::Row(_) => "tuple[...]".into(),
            Type::Dict(..) => "dict[...]".into(),
            Type::Tuple(_) => "tuple[...]".into(),
            ty => ty.to_string(),
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.depth() > 4 {
            match self {
                Type::List(item) => return write!(f, "list[{}]", item.outline()),
                Type::Set(item) => return write!(f, "set[{}]", item.outline()),
                Type::Frozen(item) => return write!(f, "frozenset[{}]", item.outline()),
                Type::Row(item) => return write!(f, "tuple[{}, ...]", item.outline()),
                Type::Dict(key, value) => return write!(f, "dict[{key}, {}]", value.outline()),
                Type::Tuple(items) => {
                    let items: Vec<String> = items.iter().map(|item| item.outline()).collect();
                    return write!(f, "tuple[{}]", items.join(", "));
                }
                _ => {}
            }
        }
        f.write_str(match self {
            Type::List(item) => return write!(f, "list[{item}]"),
            Type::Set(item) => return write!(f, "set[{item}]"),
            Type::Frozen(item) => return write!(f, "frozenset[{item}]"),
            Type::Row(item) => return write!(f, "tuple[{item}, ...]"),
            Type::Dict(key, value) => return write!(f, "dict[{key}, {value}]"),
            Type::Tuple(items) => {
                let items: Vec<String> = items.iter().map(Type::to_string).collect();
                return write!(f, "tuple[{}]", items.join(", "));
            }
            Type::Optional(inner) => return write!(f, "{inner} or None"),
            Type::Mixed(all) => {
                let all: Vec<String> = all.iter().map(Type::to_string).collect();
                return f.write_str(&all.join(" or "));
            }
            Type::Class(class) => class.0.name.trim_start_matches('@'),
            Type::Function(_) => "function",
            Type::Iterator(steps) => return write!(f, "{}iterator[{}]", if steps.waits { "async " } else { "" }, steps.item),
            Type::Coroutine(result) => return write!(f, "coroutine[{result}]"),
            Type::Task(result) => return write!(f, "Task[{result}]"),
            Type::View(view, key, value) => return write!(f, "dict_{}[{key}, {value}]", view.name()),
            Type::Int => "int",
            Type::Big => "big int",
            Type::Float => "float",
            Type::Complex => "complex",
            Type::Bool => "bool",
            Type::Str => "str",
            Type::Bytes => "bytes",
            Type::None => "None",
            Type::Unknown => "unknown",
            Type::Json => "JSON value",
            Type::Nested(nest) => return write!(f, "{nest}"),
        })
    }
}

#[derive(Debug)]
pub struct Program {
    /// `functions[0]` is the module's top-level code.
    pub functions: Vec<Function>,
    pub globals: Vec<Variable>,
    /// The names of the variables of the main program in the order of their assignments.
    pub order: Vec<String>,
    pub classes: Vec<ClassLayout>,
    /// The functions that are used as values.
    pub values: Vec<FunctionValue>,
    /// All attributes of all classes.
    pub fields: Vec<FieldInfo>,
    /// Whether errors can be caught, so that compiled code must check for them.
    pub catches: bool,
    /// The first and last lines and the names of functions, if the program needs them.
    pub places: Vec<(u32, u32, String)>,
    /// Whether functions can still be called when the top-level code has ended.
    pub is_library: bool,
    /// Whether dicts can be copies of `object.__dict__`, so that changes must check that.
    pub locks_dicts: bool,
    /// The types of what exceptions are created with.
    pub raised: Vec<Type>,
    /// The types of arguments that the runtime makes, by `Origin` in the runtime,
    /// if the program reads them.
    pub origins: [Option<Vec<Type>>; 3],
}

/// Added to the class that a comparison method accepts, if the method can also get None.
pub const TAKES_NONE: usize = 1 << 30;

/// What the runtime must know about a class.
#[derive(Debug)]
pub struct ClassLayout {
    pub info: Class,
    /// The methods that the runtime calls: index in [`HOOKS`], function, and the
    /// class that a second operand must have.
    pub hooks: Vec<(usize, usize, usize)>,
    /// What `__eq__` does with other values inside containers, if that is known.
    pub equality: Option<Equality>,
}

/// What the runtime must know about a function that is used as a value.
#[derive(Debug)]
pub struct FunctionValue {
    pub info: &'static FunctionInfo,
    /// What such a value carries along. Calls pass it on after the arguments.
    pub captures: Vec<Captured>,
}

/// A captured value, or a cell that holds it if the variable can change.
#[derive(Debug, Clone, Copy)]
pub struct Captured {
    pub ty: Type,
    pub cell: bool,
}

#[derive(Debug, Clone)]
pub struct FieldInfo {
    pub ty: Type,
    /// Objects may exist without the attribute, so reading it needs a check.
    pub checked: bool,
    /// Where objects keep the order in which they got their attributes, see [`ORDER`].
    pub order: Option<usize>,
    /// Whether the attribute does not own its value, see `src/library/weakref.py`.
    pub is_weak: bool,
}

/// A hidden attribute of classes whose objects are asked for their whole `__dict__`: text
/// with one character for each attribute, in the order in which the object got them.
pub const ORDER: &str = "order@";

/// The character for an attribute in [`ORDER`]. Some numbers are not characters.
pub fn order_mark(field: usize) -> char {
    let number = field as u32 + 1;
    char::from_u32(if number < 0xD800 { number } else { number + 0x800 }).expect("programs have fewer attributes")
}

/// Methods that the runtime calls, with their results. All take the object,
/// and the comparisons a second one. The runtime knows them by position.
pub const HOOKS: [(&str, Type); 12] = [
    ("__repr__", Type::Str),
    ("__str__", Type::Str),
    ("__eq__", Type::Bool),
    ("__lt__", Type::Bool),
    ("__le__", Type::Bool),
    ("__gt__", Type::Bool),
    ("__ge__", Type::Bool),
    ("__len__", Type::Int),
    ("__bool__", Type::Bool),
    ("__hash__", Type::Int),
    ("__del__", Type::None),
    // Of the classes in `weakref`, for when the object is gone.
    ("_weakref_lost", Type::None),
];

/// The attribute of weak references that does not own its value.
pub const WEAK: &str = "_weakref_to";

/// The position of the first hook that runs when an object is freed.
pub const FREEING: usize = 10;

/// One specialization of a source function for particular argument types.
#[derive(Debug)]
pub struct Function {
    pub name: String,
    pub kind: FunctionKind,
    /// How its generators or coroutines are printed, without the address.
    pub description: String,
    /// Whether it belongs to a module that comes with the compiler.
    pub library: bool,
    /// The first `params` locals are the parameters. The last `captures` of
    /// these are the variables captured from functions around this one.
    pub params: usize,
    pub captures: usize,
    pub locals: Vec<Variable>,
    pub ret: Type,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionKind {
    Plain,
    /// Calls return an iterator, which runs the body.
    Generator,
    /// Calls return a coroutine.
    Async,
    /// Calls return an iterator that can wait.
    AsyncGenerator,
}

impl Function {
    /// The type of what `return` returns, which is not that of calls if the
    /// function is a generator.
    pub fn result(&self) -> Type {
        match (self.kind, self.ret) {
            (FunctionKind::Generator | FunctionKind::AsyncGenerator, Type::Iterator(steps)) => steps.result,
            (FunctionKind::Async, Type::Coroutine(result)) => *result,
            _ => self.ret,
        }
    }

    /// The type of what its `yield` can receive.
    pub fn sent(&self) -> Type {
        if let (FunctionKind::Generator | FunctionKind::AsyncGenerator, Type::Iterator(steps)) = (self.kind, self.ret) { steps.sent } else { Type::None }
    }
}

#[derive(Debug, Clone)]
pub struct Variable {
    pub name: String,
    pub ty: Type,
    /// Some read may happen before the first assignment, so the variable needs
    /// a run-time "is assigned" flag.
    pub needs_flag: bool,
    /// The variable is shared with nested functions while it can change, so it
    /// is kept in a cell on the heap, together with its flag.
    pub cell: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarRef {
    Local(usize),
    /// A module variable that some function uses, kept in memory.
    Global(usize),
}

#[derive(Debug)]
pub enum Stmt {
    Expr(Expr),
    Assign { var: VarRef, value: Expr },
    If { condition: Expr, body: Vec<Stmt>, else_body: Vec<Stmt> },
    While { condition: Expr, body: Vec<Stmt>, else_body: Vec<Stmt> },
    AssignIndex { base: Expr, index: Expr, value: Expr },
    /// `base[index] op= ...`; `value` contains one [`ExprKind::Item`].
    UpdateIndex { base: Expr, index: Expr, value: Expr },
    AssignAttribute { object: Expr, field: Field, value: Expr },
    /// `object.name op= ...`; the target is an [`ExprKind::Attribute`] and
    /// `value` contains one [`ExprKind::Item`].
    UpdateAttribute { target: Expr, value: Expr },
    /// `target += value` for lists, which changes the list itself.
    Extend { target: Expr, value: Expr },
    Unpack { pattern: Pattern, value: Expr },
    /// `del name`
    Delete { var: VarRef, name: String, checked: bool, pos: Pos },
    DeleteAttribute { object: Expr, field: Field, name: String, pos: Pos },
    For { pattern: Pattern, iterable: Iterable, body: Vec<Stmt>, else_body: Vec<Stmt> },
    Return(Option<Expr>),
    Break,
    Continue,
    /// Raises an exception with its cause, or without one, the one being handled
    /// again.
    Raise { value: Option<Expr>, cause: Option<Expr>, pos: Pos },
    Try { body: Vec<Stmt>, handlers: Vec<Handler>, else_body: Vec<Stmt>, finally_body: Vec<Stmt> },
    /// After `enter`, `exit` is evaluated however the body ends. If that is by
    /// an exception, `error` holds it and `kind` its type; the exception goes on
    /// unless `exit` is true. Otherwise they are None.
    With { enter: Vec<Stmt>, body: Vec<Stmt>, exit: Expr, kind: VarRef, error: VarRef },
}

/// An `except` block.
#[derive(Debug)]
pub struct Handler {
    /// What it handles, including subclasses; `None` for everything.
    pub classes: Option<Vec<usize>>,
    /// Another way to find out whether it handles an exception, which is in the
    /// variable meanwhile.
    pub test: Option<(VarRef, Expr)>,
    pub var: Option<VarRef>,
    pub body: Vec<Stmt>,
}

/// What values are assigned to.
#[derive(Debug)]
pub enum Pattern {
    Var(VarRef),
    Item { base: Expr, index: Expr },
    Attribute { object: Expr, field: Field },
    /// Takes a tuple or list apart. One of the parts can be starred.
    Tuple(Vec<Pattern>, Pos),
    /// Gets a list of what the other parts of a tuple leave over.
    Starred(Box<Pattern>),
    /// Assigns one value to several targets.
    Chain(Vec<Pattern>),
    /// Assigns a hidden variable, and then calls a method that uses it, such as
    /// the setter of a property.
    Call { var: VarRef, call: Expr },
}

impl Pattern {
    pub fn is_starred(&self) -> bool {
        matches!(self, Pattern::Starred(_))
    }
}

/// What a loop goes through.
#[derive(Debug)]
pub enum Iterable {
    Range(Box<Range>),
    /// The items of a list, or the characters of a string.
    Sequence(Expr),
    /// The keys or values of a dict, or tuples of both. Or the items of a set,
    /// which count as keys.
    Dict { dict: Expr, keys: bool, values: bool },
    Enumerate { inner: Box<Iterable>, start: Expr },
    Zip(Vec<Iterable>),
    /// What `next` gives until it raises the exception class `stop`. The
    /// variables that it needs are assigned first.
    Object { setup: Vec<(VarRef, Expr)>, next: Box<Expr>, stop: usize },
    /// What is left in an iterator.
    Iterator(Expr),
    /// The lines of a file, which are read one by one.
    Lines(Expr),
    /// `map`, or `filter` if `filter` is set. The items go to `pattern`, then
    /// `call` gives the result, or whether to keep the item.
    Map { function: Option<(VarRef, Expr)>, inner: Box<Iterable>, pattern: Pattern, call: Expr, result: VarRef, filter: bool },
}

#[derive(Debug)]
pub struct Clause {
    pub pattern: Pattern,
    pub iterable: Iterable,
    pub conditions: Vec<Expr>,
}

#[derive(Debug)]
pub struct Range {
    pub start: Expr,
    pub stop: Expr,
    pub step: Expr,
    /// Whether to go through it backwards.
    pub reversed: bool,
    pub pos: Pos,
}

#[derive(Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub ty: Type,
    pub pos: Pos,
}

/// A function and what its parameters get.
#[derive(Debug)]
pub struct Target {
    pub function: usize,
    pub passed: Vec<Passed>,
}

/// What a parameter gets. The numbers are indexes into the arguments of the
/// call, which are evaluated in the order of the source. Every argument is
/// passed exactly once, except for an [`ExprKind::Store`].
#[derive(Debug)]
pub enum Passed {
    Arg(usize),
    Default(Expr),
    /// A default that the function value carries along: its index in the
    /// captures.
    Captured(usize, Type),
    /// For `*args`.
    Tuple(Vec<usize>),
    /// For `*args`, with the items of an unpacked list at the end.
    Row { items: Vec<usize>, rest: Expr },
    /// For `**kwargs`.
    Dict {
        items: Vec<(String, usize)>,
        /// The type of the values.
        value: Type,
        /// A dict whose items are added, except for those with the names given,
        /// separated by commas.
        rest: Option<(Expr, String)>,
    },
    /// Not for a parameter, but an [`ExprKind::Check`] to run first.
    Check(Expr),
}

#[derive(Debug)]
pub enum ExprKind {
    Int(i64),
    /// Digits in base 2^64, starting with the lowest one.
    BigInt(Vec<u64>),
    Float(f64),
    Bool(bool),
    Str(String),
    None,
    /// Gives a variable a new cell, without a value. Functions that have the old
    /// one keep it.
    Renew(VarRef),
    /// What the function value that is being called carries along, by index.
    Carried(usize),
    /// `checked` loads must test the variable's "is assigned" flag.
    Load { var: VarRef, name: String, checked: bool },
    Neg(Box<Expr>),
    Not(Box<Expr>),
    /// Converts any value to the bool that `if` would see.
    Truthy(Box<Expr>),
    /// Operands keep their own types; the result type decides the operation.
    Binary { left: Box<Expr>, op: BinaryOp, right: Box<Expr> },
    Compare { first: Box<Expr>, rest: Vec<(CompareOp, Expr)> },
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Conditional { condition: Box<Expr>, then_value: Box<Expr>, else_value: Box<Expr> },
    Call { function: usize, args: Vec<Expr>, passed: Vec<Passed> },
    /// Calls one of several functions, selected by the value of `callee`.
    CallValue { callee: Box<Expr>, targets: Vec<(Vec<usize>, Target)>, args: Vec<Expr> },
    /// A function as a value: its index in [`Program::values`].
    Function { function: usize, captures: Vec<Expr> },
    /// The cell of a variable. Only used as a capture.
    Cell(VarRef),
    /// The `__name__` of a function.
    FunctionName(Box<Expr>),
    /// Assigns a hidden variable for the time that `body` is evaluated.
    Let { var: VarRef, value: Box<Expr>, body: Box<Expr> },
    /// Creates an object, and calls the function `init` for it. The first
    /// `positional` arguments have no names. Before that, the object gets some
    /// variables in hidden attributes. For an exception, a list can follow that is
    /// unpacked. It is in the variable then.
    New {
        class: usize,
        init: Option<(usize, Vec<Passed>)>,
        args: Vec<Expr>,
        positional: usize,
        captures: Vec<(Field, Expr)>,
        rest: Option<VarRef>,
    },
    /// The constructor of the builtin exceptions, for an existing object.
    InitException { object: Box<Expr>, args: Vec<Expr>, rest: Option<VarRef> },
    /// Calls a method of the argument with index `object`, whose class selects
    /// the target.
    Invoke { name: String, targets: Vec<(Vec<usize>, Target)>, complete: bool, args: Vec<Expr>, object: usize },
    /// Assigns a value to a variable, and is that value.
    Keep { var: VarRef, value: Box<Expr> },
    /// Assigns a value to a variable, and is None.
    Store { var: VarRef, value: Box<Expr> },
    /// The value of an `Optional` type, as the type without `None`. If it is None
    /// after all, that is an error with this text.
    Unwrap { value: Box<Expr>, message: String },
    /// A value of a mixed type, as one or some of its types. If it is none of
    /// them, that is an error with this text, in which `{}` stands for the name
    /// of the type. Without a text, the type is certain.
    Cast { value: Box<Expr>, message: Option<String> },
    /// Whether a value of a mixed type has one of these types.
    IsType { value: Box<Expr>, types: Vec<Type> },
    /// Fails with this text.
    Fail(String),
    /// A value that is evaluated already. Only the lowering makes these.
    Evaluated(u32),
    /// Fails if a list or dict cannot be unpacked into the parameters of a
    /// function. The rule is described at `py_check_items` in the runtime.
    Check { values: Vec<Expr>, rule: String },
    /// `value`, or `otherwise` if that raises an exception of the class.
    Catch { value: Box<Expr>, class: usize, otherwise: Box<Expr> },
    /// Reads an attribute. Without a `field`, or if the object does not have the
    /// attribute, the class of the object selects a class variable.
    Attribute { object: Box<Expr>, name: String, field: Option<Field>, defaults: Vec<(Vec<usize>, Expr)> },
    /// Passes on an object if its class is in the list, or if there is no list,
    /// if it is not None. `name` is what is needed from it.
    Require { object: Box<Expr>, name: String, classes: Option<Vec<usize>> },
    /// For values that are not objects, the answer is `otherwise`.
    IsInstance { object: Box<Expr>, classes: Vec<usize>, otherwise: bool },
    Is { left: Box<Expr>, right: Box<Expr>, negated: bool },
    Builtin { builtin: Builtin, arg: Box<Expr> },
    List(Vec<Expr>),
    Dict(Vec<(Expr, Expr)>),
    Tuple(Vec<Expr>),
    /// An item of a tuple whose position is known.
    TupleItem { base: Box<Expr>, index: usize },
    /// Joins strings.
    Concat(Vec<Expr>),
    /// Formats an int, float, bool or string.
    Format { value: Box<Expr>, spec: Box<Expr> },
    /// Builds a list, or a dict if there is a `value`.
    Comprehension { element: Box<Expr>, value: Option<Box<Expr>>, clauses: Vec<Clause> },
    /// `sum`, `any` or `all` of what the loops yield.
    Fold { fold: Fold, element: Box<Expr>, clauses: Vec<Clause> },
    /// `used` tells whether the program looks at what is sent.
    Yield { value: Box<Expr>, used: bool },
    /// Yields every item of something that is not an iterator. The loop assigns
    /// the item to a variable, which `item` reads.
    YieldEach { clause: Box<Clause>, item: Box<Expr> },
    /// Runs an iterator, coroutine or task to the end, and passes on what it
    /// yields. The value is what it returns.
    Delegate(Box<Expr>),
    /// The next item of an iterator, or if there is none, the default.
    Next { iterator: Box<Expr>, default: Option<Box<Expr>> },
    /// `iterator.send(value)`
    Send { iterator: Box<Expr>, value: Box<Expr> },
    /// `iterator.throw(exception)`
    Throw { iterator: Box<Expr>, exception: Box<Expr> },
    /// `iterator.close()`
    Close(Box<Expr>),
    /// The same value with another type that looks the same to compiled code: a
    /// dict and its views.
    Same(Box<Expr>),
    /// Some operations have two operands.
    Async { operation: AsyncOp, arg: Box<Expr>, other: Option<Box<Expr>> },
    /// An operation that one runtime function carries out.
    Method { method: Method, object: Box<Expr>, args: Vec<Expr> },
    /// Calls a function of the runtime for a library module.
    Native { native: &'static Native, args: Vec<Expr> },
    /// `min` or `max` of several arguments.
    Extreme { args: Vec<Expr>, max: bool },
    Index { base: Box<Expr>, index: Box<Expr> },
    Slice { base: Box<Expr>, lower: Option<Box<Expr>>, upper: Option<Box<Expr>>, step: Option<Box<Expr>> },
    /// A tuple of some items of another one.
    TupleSlice { base: Box<Expr>, indexes: Vec<usize> },
    DivMod { left: Box<Expr>, right: Box<Expr> },
    /// The previous value of what [`Stmt::UpdateIndex`] or
    /// [`Stmt::UpdateAttribute`] updates.
    Item,
    Append { list: Box<Expr>, value: Box<Expr> },
    Pop { list: Box<Expr>, index: Option<Box<Expr>> },
    Contains { item: Box<Expr>, container: Box<Expr>, negated: bool },
    Print { args: Vec<Expr>, sep: Option<Box<Expr>>, end: Option<Box<Expr>> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fold {
    Sum,
    Any,
    All,
}

/// What `asyncio` consists of, as far as the types depend on the arguments. The library
/// calls these as `__async_run` and so on. All else is in the table of natives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsyncOp {
    /// Runs a coroutine, and everything that it starts.
    Run,
    /// Makes a task for a coroutine.
    Start,
    /// Makes a task that does not run until something else tells it to, and that the
    /// program does not see.
    Hidden,
    /// Makes a future. The operand does not matter.
    Future,
    /// Takes a list of tasks, and whether exceptions are results. The result is a list or
    /// tuple.
    Gather,
    /// Gives a future its result.
    Finish,
    /// The result of a task or future that is done.
    Result,
    /// The next value of an asynchronous generator. Waits for it, like those below.
    Next,
    Send,
    Throw,
    Close,
}

/// Methods and builtins on containers, with their arguments in brackets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// (reverse)
    ListSort,
    /// (keys, reverse)
    ListSortBy,
    ListReverse,
    /// (index, item)
    ListInsert,
    ListRemove,
    ListIndex,
    ListCount,
    ListExtend,
    ListClear,
    ListCopy,
    ListReversed,
    /// Whether any item, or all items, count as true.
    ListAny,
    ListAll,
    /// `del list[index]`
    ListDelete,
    /// (reverse)
    ListSorted,
    ListSumInt,
    ListSumFloat,
    ListSumMixed,
    /// (whether to find the maximum)
    ListExtreme,
    /// (keys, whether to find the maximum)
    ListExtremeBy,
    /// (keys, reverse)
    ListSortedBy,
    /// (key, default)
    DictGet,
    DictPop,
    /// The last key and its value as a tuple.
    DictPopItem,
    /// (key, default)
    DictPopOr,
    /// (key, default)
    DictSetDefault,
    DictUpdate,
    DictClear,
    /// Marks a copy of `object.__dict__`, which must not be changed from then on.
    DictLock,
    DictCopy,
    DictKeys,
    DictValues,
    /// A set of a list's items. (where they are from, see `py_set_new`)
    SetNew,
    SetAdd,
    SetDiscard,
    SetRemove,
    SetPop,
    SetClear,
    SetCopy,
    /// The items as a list.
    SetItems,
    /// (other set or list, what to do, see `UNION` and so on in the runtime)
    SetUpdate,
    SetCombine,
    /// (other set or list, what to ask, see `SUBSET` in the runtime)
    SetCompare,
    StrUpper,
    StrLower,
    /// (which one, see `py_str_case` in the runtime)
    StrCase,
    /// (which question, see `py_str_is` in the runtime)
    StrIs,
    /// (1 for the left side, 2 for the right side, 3 for both)
    StrStrip,
    /// (characters, sides as above)
    StrStripOf,
    /// (most splits or -1, whether to start on the right)
    StrSplit,
    /// (separator, most splits or -1, whether to start on the right)
    StrSplitOn,
    /// (whether to keep the line ends)
    StrLines,
    /// (separator, whether to start on the right)
    StrPartition,
    StrJoin,
    /// (old, new, most replacements or -1)
    StrReplace,
    StrStartsWith,
    StrEndsWith,
    /// (tuple of parts, start, end, whether they are suffixes)
    StrMatches,
    /// (size)
    StrExpandTabs,
    StrCasefold,
    /// (dict)
    StrTranslate,
    /// (tuple of values, what they are, see `Template` in the runtime, whether it
    /// is `format_map`)
    StrFormat,
    /// (prefix or suffix, whether it is a suffix)
    StrRemove,
    /// (part, start, end, 1 to start on the right plus 2 to fail if missing)
    StrFind,
    /// (part, start, end)
    StrCount,
    /// (width, fill character, sides to pad)
    StrPad,
    /// (width)
    StrZeros,
    /// `%`, with a tuple of the values
    StrPercent,
    BytesPercent,
    /// (base)
    StrToFloat,
    Ord,
    /// These take a number in place of an object.
    Chr,
    /// (exponent, modulus)
    RoundFloat,
    /// One part of `as_integer_ratio()`. The argument is whether it is the second.
    FloatRatio,
    FloatIsInteger,
    /// (digits)
    RoundFloatTo,
    /// (digits)
    RoundInt,
    /// Takes the prompt.
    Input,
    StrChars,
    /// The text that stands for bytes. (whether for `splitlines`)
    BytesToText,
    BytesFromText,
    /// Converts a list or a tuple of three items.
    BytesList,
    BytesSomeList,
    BytesTuple,
    /// The bytes as a list of numbers.
    BytesItems,
    /// These take a list, a number, and a string.
    BytesOfList,
    BytesZeros,
    BytesFromHex,
    /// One byte as text.
    BytesOfInt,
    StrToBig,
    BigPowMod,
    BigBits,
    BigToBytes,
    BigFromBytes,
    ListSumBig,
    ComplexNew,
    ComplexOp,
    ComplexPart,
    ComplexNeg,
    StrToComplex,
    ListSumComplex,
    BytesHex,
    BytesIsAscii,
    /// (encoding, what to do with errors)
    BytesDecode,
    StrEncode,
    /// (index)
    TupleIndex,
    TupleToList,
    /// A [`Type::Row`] of a list's items.
    ListToTuple,
    /// A tuple of the items at one place of all lists in a list. None if one is too short.
    ListsRow,
    /// (other tuple) `a + b` where the result is a [`Type::Row`]
    TupleConcat,
    /// (value) `tuple.index`, for a list of its items
    TupleFind,
}

impl Method {
    /// Whether the method changes its object.
    pub fn mutates(self) -> bool {
        use Method::*;
        matches!(
            self,
            ListSort | ListSortBy | ListReverse | ListInsert | ListRemove | ListExtend | ListClear | ListDelete
                | DictPop | DictPopItem | DictPopOr | DictSetDefault | DictUpdate | DictClear
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    Int,
    /// To [`Type::Big`].
    Big,
    /// From [`Type::Big`] to an int, which must fit.
    Narrow,
    /// The same, or the nearest number that fits.
    Clamp,
    /// The same, with the error for an index.
    Index,
    /// The same, with the error for repeating a sequence.
    Repeat,
    Float,
    Str,
    Repr,
    Abs,
    Len,
    /// `type(x).__name__`
    TypeName,
    /// `id(x)`
    Id,
    /// Whether a generator has not started (0), runs (1), has ended (2) or waits (3).
    GeneratorState,
    GeneratorName,
    GeneratorQualname,
    Hash,
}
