//! Types that contain themselves, such as that of a parser's nested lists.
//!
//! A type grows from round to round if a program puts containers of one kind into each other
//! without an end. Where it gets too deep, the part that repeats becomes a [`Nested`]: values
//! that are one of some other types, or else a list, dict or tuple of such values again. As
//! with any mixed type, each value says what it is.

use super::typed::{Type, MAX_DEPTH};
use std::cell::RefCell;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;

/// What the values of a [`Type::Nested`] can be.
pub struct Nest {
    /// Tells it apart from all others.
    id: usize,
    /// The types that are not lists, dicts or tuples, in the order of [`Type::form`].
    leaves: Vec<Type>,
    lists: bool,
    tuples: bool,
    /// The keys, if there are dicts.
    keys: Option<Type>,
    members: OnceLock<Vec<Type>>,
}

/// There is only one [`Nest`] with the same contents.
#[derive(Clone, Copy)]
pub struct Nested(&'static Nest);

impl PartialEq for Nested {
    fn eq(&self, other: &Nested) -> bool {
        self.0.id == other.0.id
    }
}

impl Eq for Nested {}

impl Hash for Nested {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.id.hash(state);
    }
}

impl fmt::Debug for Nested {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Nested({self})")
    }
}

impl fmt::Display for Nested {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut all: Vec<String> = self.0.leaves.iter().map(Type::to_string).collect();
        all.extend(self.0.lists.then(|| "list[...]".into()));
        all.extend(self.0.keys.map(|key| format!("dict[{key}, ...]")));
        all.extend(self.0.tuples.then(|| "tuple[...]".into()));
        f.write_str(&all.join(" or "))
    }
}

thread_local! {
    static KNOWN: RefCell<Vec<Nested>> = const { RefCell::new(Vec::new()) };
}

impl Nested {
    /// All types that a value other than None can have.
    pub fn members(self) -> &'static [Type] {
        self.0.members.get_or_init(|| {
            let value: &'static Type = Box::leak(Box::new(Type::Nested(self).or_none()));
            let mut all = self.0.leaves.clone();
            all.extend(self.0.lists.then_some(Type::List(value)));
            all.extend(self.0.keys.map(|key| Type::Dict(key.leak(), value)));
            all.extend(self.0.tuples.then_some(Type::Row(value)));
            all.sort_by_key(|ty| ty.form());
            all
        })
    }

    pub fn leaves(self) -> &'static [Type] {
        &self.0.leaves
    }

    pub fn keys(self) -> Option<Type> {
        self.0.keys
    }
}

/// Collects what a [`Nest`] consists of.
#[derive(Default)]
struct Parts {
    leaves: Vec<Type>,
    lists: bool,
    tuples: bool,
    keys: Option<Type>,
    /// Whether something comes from JSON, where the keys of dicts are always strings.
    loaded: bool,
}

impl Parts {
    /// Adds what a type and everything in it can be. `None` if that is not supported.
    fn add(&mut self, ty: Type) -> Option<()> {
        match ty {
            Type::None | Type::Unknown => {}
            Type::Optional(inner) => self.add(*inner)?,
            Type::Mixed(all) => all.iter().try_for_each(|ty| self.add(*ty))?,
            Type::List(item) => {
                self.lists = true;
                self.add(*item)?;
            }
            Type::Row(item) => {
                self.tuples = true;
                self.add(*item)?;
            }
            Type::Tuple(items) => {
                self.tuples = true;
                items.iter().try_for_each(|item| self.add(*item))?;
            }
            Type::Dict(key, value) => {
                self.add_keys(*key)?;
                self.add(*value)?;
            }
            Type::Json => {
                self.loaded = true;
                self.lists = true;
                self.add_keys(Type::Str)?;
                [Type::Big, Type::Bool, Type::Float, Type::Str].into_iter().try_for_each(|ty| self.add(ty))?;
            }
            Type::Nested(nest) => {
                self.lists |= nest.0.lists;
                self.tuples |= nest.0.tuples;
                nest.0.keys.map_or(Some(()), |keys| self.add_keys(keys))?;
                nest.0.leaves.iter().try_for_each(|ty| self.add(*ty))?;
            }
            Type::Coroutine(_) | Type::Task(_) | Type::Iterator(_) | Type::View(..) => return None,
            leaf => {
                let mut leaf = if leaf == Type::Int { Type::Big } else { leaf };
                while let Some(at) = self.leaves.iter().position(|known| known.is_like(leaf)) {
                    leaf = self.leaves.remove(at).mix(leaf)?;
                }
                self.leaves.push(leaf);
            }
        }
        Some(())
    }

    fn add_keys(&mut self, keys: Type) -> Option<()> {
        let keys = self.keys.unwrap_or(Type::Unknown).mix(keys)?;
        self.keys = Some(if keys == Type::Int { Type::Big } else { keys });
        Some(())
    }

    fn finish(mut self) -> Option<Type> {
        if self.loaded && self.keys != Some(Type::Str) {
            return None;
        }
        self.leaves.sort_by_key(|ty| ty.form());
        let can_be_none = self.leaves.iter().any(|ty| ty.is_nullable());
        let nested = KNOWN.with_borrow_mut(|known| {
            let same = |nest: &&Nested| {
                nest.0.leaves == self.leaves && nest.0.lists == self.lists && nest.0.tuples == self.tuples && nest.0.keys == self.keys
            };
            if let Some(found) = known.iter().find(same) {
                return *found;
            }
            let Parts { leaves, lists, tuples, keys, .. } = self;
            let nest = Nest { id: known.len(), leaves, lists, tuples, keys, members: OnceLock::new() };
            known.push(Nested(Box::leak(Box::new(nest))));
            known[known.len() - 1]
        });
        let ty = Type::Nested(nested);
        Some(if can_be_none { ty.or_none() } else { ty })
    }
}

/// The type of values that can be in either of two types, one of which contains itself.
pub(super) fn join(a: Type, b: Type) -> Option<Type> {
    let mut parts = Parts::default();
    parts.add(a)?;
    parts.add(b)?;
    let joined = parts.finish()?;
    Some(if a.can_be_none() || b.can_be_none() { joined.or_none() } else { joined })
}

/// The type that contains itself which the items of a container have.
pub(super) fn held(container: Type) -> Option<Type> {
    contents(container).into_iter().map(Type::some).find(|item| matches!(item, Type::Nested(_)))
}

/// Replaces the part of a type that repeats, if it is nested too deeply.
pub(super) fn folded(ty: Type) -> Option<Type> {
    fold(ty).filter(|ty| ty.depth() <= MAX_DEPTH)
}

fn is_container(ty: Type) -> bool {
    matches!(ty, Type::List(_) | Type::Dict(..)) || ty.is_tuple()
}

/// The types of what is directly in a value.
fn contents(ty: Type) -> Vec<Type> {
    match ty {
        Type::List(item) | Type::Row(item) | Type::Dict(_, item) => vec![*item],
        Type::Tuple(items) => items.to_vec(),
        _ => Vec::new(),
    }
}

/// Whether a container can have others of its kind somewhere inside.
fn repeats(ty: Type) -> bool {
    fn has(ty: Type, form: (u8, usize)) -> bool {
        ty.members().into_iter().any(|ty| !matches!(ty, Type::Nested(_) | Type::Json) && is_container(ty) && (ty.form() == form || contents(ty).into_iter().any(|ty| has(ty, form))))
    }
    contents(ty).into_iter().any(|inner| !matches!(inner.some(), Type::Nested(_) | Type::Json) && has(inner, ty.form()))
}

fn fold(ty: Type) -> Option<Type> {
    if ty.depth() <= 1 {
        return Some(ty);
    }
    let nest = || {
        let mut parts = Parts::default();
        parts.add(ty)?;
        Some(parts.finish()?.or_none())
    };
    Some(match ty {
        Type::Optional(inner) => fold(*inner)?.or_none(),
        Type::Mixed(all) if all.iter().any(|ty| repeats(*ty)) => nest()?,
        Type::Mixed(all) => Type::one_of(all.iter().map(|ty| fold(*ty)).collect::<Option<_>>()?),
        Type::List(_) if repeats(ty) => nest()?.list(),
        Type::Row(_) if repeats(ty) => nest()?.row(),
        Type::Dict(..) if repeats(ty) => {
            let nest = nest()?;
            nest.members().into_iter().find(|ty| matches!(ty, Type::Dict(..)))?
        }
        Type::Tuple(items) if repeats(ty) => {
            // The number of items stays known, and so do the types of plain ones.
            let nest = nest()?;
            Type::tuple(items.iter().map(|item| if item.members().into_iter().any(is_container) { nest } else { *item }).collect())
        }
        Type::List(item) => fold(*item)?.list(),
        Type::Row(item) => fold(*item)?.row(),
        Type::Dict(key, value) => Type::dict(*key, fold(*value)?),
        Type::Tuple(items) => Type::tuple(items.iter().map(|item| fold(*item)).collect::<Option<_>>()?),
        Type::Iterator(steps) => Type::iterator(fold(steps.item)?, fold(steps.sent)?, fold(steps.result)?),
        Type::Coroutine(result) => Type::coroutine(fold(*result)?),
        Type::Task(result) => Type::task(fold(*result)?),
        Type::View(view, key, value) => Type::View(view, key, fold(*value)?.leak()),
        _ => return None,
    })
}
