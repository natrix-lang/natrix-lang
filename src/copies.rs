//! Copies of library classes such as `deque`.
//!
//! An attribute has one type for all objects of a class, so a deque of numbers
//! and one of tuples would get in each other's way. Therefore each place in the
//! program that names such a class gets a copy of its own, for example
//! `deque¦collections#12_5` in line 12. If one variable can hold objects of two
//! copies, the type checker notes that they meet. Then the program is loaded
//! again with one copy for both places, until no more of them meet.

use crate::error::{Pos, MODULE_MARK};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};

const COPIED: &[&str] = &[
    "deque¦collections",
    "_Dict¦collections",
    "Counter¦collections",
    "OrderedDict¦collections",
    "defaultdict¦collections",
    "ChainMap¦collections",
    "_ChainKeys¦collections",
    "_ChainValues¦collections",
    "_ChainItems¦collections",
    "UserDict¦collections",
    "UserList¦collections",
    "cache¦functools",
    "closing¦contextlib",
    "aclosing¦contextlib",
    "_AsyncManager¦contextlib",
    "nullcontext¦contextlib",
    "redirect_stderr¦contextlib",
    "redirect_stdout¦contextlib",
    "Struct¦struct",
    "Popen¦subprocess",
    "Queue¦queue",
    "LifoQueue¦queue",
    "PriorityQueue¦queue",
    "SimpleQueue¦queue",
    "ref¦weakref",
    "_ValueRef¦weakref",
    "_KeyRef¦weakref",
    "WeakValueDictionary¦weakref",
    "WeakKeyDictionary¦weakref",
    "WeakSet¦weakref",
    "finalize¦weakref",
    "Queue¦asyncio",
    "LifoQueue¦asyncio",
    "PriorityQueue¦asyncio",
];

/// The base class of those that are also dicts in Python.
pub const DICT: &str = "_Dict¦collections";

/// Between the full name of a class and the place of a copy.
pub const COPY_MARK: char = '#';

thread_local! {
    static MET: RefCell<BTreeSet<(String, String)>> = const { RefCell::new(BTreeSet::new()) };
}

pub fn is_copied(name: &str) -> bool {
    COPIED.contains(&name)
}

/// The class that a copy comes from, if it is one.
pub fn original(name: &str) -> Option<&str> {
    name.split_once(COPY_MARK).map(|(name, _)| name)
}

/// Whether two classes are different copies of one.
pub fn are_copies(a: &str, b: &str) -> bool {
    a != b && original(a).is_some() && original(a) == original(b)
}

/// Notes that a value can be an object of either copy.
pub fn meet(a: &str, b: &str) {
    MET.with_borrow_mut(|met| met.insert((a.into(), b.into())));
}

/// Which copies are one because they have met.
#[derive(Default)]
pub struct Copies(HashMap<String, String>);

impl Copies {
    /// The name of the copy for a place inside another copy, or outside of all.
    pub fn name(&self, class: &str, pos: Pos, inside: Option<&str>) -> String {
        let around = inside.and_then(|copy| copy.split_once(COPY_MARK)).map_or(String::new(), |(_, place)| format!("_{place}"));
        self.find(&format!("{class}{COPY_MARK}{}_{}{around}", pos.line, pos.col))
    }

    fn find(&self, name: &str) -> String {
        let mut name = name;
        while let Some(other) = self.0.get(name) {
            name = other;
        }
        name.into()
    }

    /// Joins the copies that have met since the last call. Returns false if
    /// there were none.
    pub fn join(&mut self) -> bool {
        let mut joined = false;
        for (a, b) in MET.take() {
            let (a, b) = (self.find(&a), self.find(&b));
            if a != b {
                let (first, second) = if a < b { (a, b) } else { (b, a) };
                self.0.insert(second, first);
                joined = true;
            }
        }
        joined
    }
}

/// Removes the place from the module in the name of a copy.
pub fn without_place(module: &str) -> &str {
    debug_assert!(!module.contains(MODULE_MARK));
    original(module).unwrap_or(module)
}
