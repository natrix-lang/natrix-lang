// ---- copy and deepcopy ----

// The runtime is one file, so this continues `rt.rs`.

/// What copying an object of a class means.
#[derive(Clone, Copy, PartialEq)]
enum Nature {
    Plain,
    /// The copy is the object itself, as for functions and members of an enum.
    Shared,
    /// There is no copy, as of a file.
    Refused,
}

/// The names of a class and those it derives from, and how many attributes each
/// has. Some library classes have a copy for each place that names them, with that
/// place after a `#`.
unsafe fn family(class: usize) -> Vec<(&'static str, usize)> {
    let all = class_data(class).bases.iter().copied().chain([class]);
    all.map(|class| (class_data(class).name.split('#').next().unwrap_or(""), class_data(class).fields.len())).collect()
}

unsafe fn nature_of(class: usize) -> Nature {
    let data = class_data(class);
    if data.function.is_some() || data.hooks[HOOK_LOST].is_some() {
        return Nature::Shared;
    }
    let natures = family(class).into_iter().map(|(name, _)| match name {
        "enum¦Enum" | "re¦Pattern" | "re¦Match" | "datetime¦timezone" | "fractions¦Fraction" | "_range¦_Range" | "functools¦cache" => Nature::Shared,
        "_io¦TextIOWrapper" | "_io¦BinaryFile" | "_io¦AnyFile" | "_bytearray¦memoryview" | "memoryview" | "_mappingproxy¦mappingproxy" => Nature::Refused,
        _ => Nature::Plain,
    });
    let mut natures = natures.filter(|nature| *nature != Nature::Plain);
    natures.next().unwrap_or(Nature::Plain)
}

/// Fails for what CPython does not copy either, or not in a useful way.
unsafe fn refuse_copy(kind: i64, value: u64) -> ! {
    let name = match kind & 255 {
        KIND_ITEMS => "dict_items",
        KIND_KEYS => "dict_keys",
        KIND_VALUES => "dict_values",
        KIND_TASK => "_asyncio.Task",
        KIND_OBJECT => match class_name(value as *const PyObject) {
            "memoryview" => fail(0, "TypeError: cannot pickle memoryview objects"),
            "mappingproxy" => "mappingproxy",
            "BinaryFile" => fail(0, "TypeError: cannot pickle 'BufferedReader' instances"),
            _ => fail(0, "TypeError: cannot pickle 'TextIOWrapper' instances"),
        },
        _ => "generator",
    };
    fail(0, &format!("TypeError: cannot pickle '{name}' object"))
}

/// A new object whose attributes have no values yet.
unsafe fn blank_like(object: *mut PyObject) -> *mut PyObject {
    let fields = class_data((*object).class).fields.len();
    let new = py_object_new((*object).class as i64);
    (*new).assigned = (*object).assigned;
    for i in fields..attribute_words(fields) {
        *attributes(new).add(i) = *attributes(object).add(i);
    }
    new
}

/// What `copy.copy` returns. The caller owns it.
unsafe fn shallow_copy(kind: i64, value: u64) -> u64 {
    if value == 0 {
        return value;
    }
    match kind & 255 {
        KIND_LIST => py_list_copy(value as *const PyList) as u64,
        KIND_DICT => py_dict_copy(value as *const PyDict) as u64,
        KIND_SET => copy_set(value as *const PySet) as u64,
        KIND_MIXED => {
            let mixed = value as *const PyMixed;
            let (kind, inner) = ((*mixed).kind as i64, (*mixed).value);
            py_mixed_new(kind, shallow_copy(kind, inner)) as u64
        }
        KIND_OBJECT => {
            let object = value as *mut PyObject;
            match nature_of((*object).class) {
                Nature::Refused => refuse_copy(kind, value),
                Nature::Shared => {
                    retain_value(kind, value);
                    value
                }
                Nature::Plain => {
                    let new = blank_like(object);
                    // Some have their items in containers that only they can use. Those
                    // are in the first attributes, as others come from subclasses.
                    let holders = ["collections¦deque", "collections¦Counter", "collections¦OrderedDict", "collections¦defaultdict", "bytearray"];
                    let family = family((*object).class);
                    let own = family.iter().filter(|(name, _)| holders.contains(name)).map(|(_, fields)| *fields).max().unwrap_or(0);
                    let is_chain = family.iter().any(|(name, _)| *name == "collections¦ChainMap");
                    for (i, kind) in class_data((*object).class).fields.iter().enumerate() {
                        let part = *attributes(object).add(i);
                        let is_holder = i < own && matches!(kind & 255, KIND_LIST | KIND_DICT | KIND_MIXED | KIND_BYTES);
                        *attributes(new).add(i) = if is_holder {
                            shallow_copy(*kind, part)
                        } else {
                            retain_value(*kind, part);
                            part
                        };
                        if is_chain && i == 0 {
                            // The list of its dicts, of which only the first one is copied.
                            let maps = py_list_copy(part as *const PyList);
                            let first = items(maps)[0];
                            let copy = shallow_copy((*maps).kind, first);
                            edit(maps, |items| items[0] = copy);
                            release_values((*maps).kind, [&first]);
                            *attributes(new) = maps as u64;
                            release_values(*kind, [&part]);
                        }
                    }
                    new as u64
                }
            }
        }
        KIND_ITEMS..=KIND_TASK => refuse_copy(kind, value),
        _ => {
            retain_value(kind, value);
            value
        }
    }
}

/// A value with an owner, which is released if copying fails.
struct Part(i64, u64);

impl Part {
    /// The value, which the caller owns from now on.
    fn take(self) -> u64 {
        std::mem::ManuallyDrop::new(self).1
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        unsafe { release_values(self.0, [&self.1]) }
    }
}

/// What a deep copy has done, and still has to do.
///
/// Containers and objects are made empty and filled later, so that long chains
/// of them need no stack. Only tuples must know their items at once.
#[derive(Default)]
struct DeepCopy {
    /// The copies of everything that was found, which keeps them alive.
    copies: std::collections::HashMap<u64, Part>,
    /// Kind, original and copy.
    waiting: Vec<(i64, u64, u64)>,
    /// Dicts and sets whose keys may hash by their content, and so have to wait
    /// until all is filled. The copy, with its keys and values.
    unhashed: std::collections::HashMap<u64, Vec<(Part, Option<Part>)>>,
    /// The same copies in the order in which they were found.
    order: Vec<(i64, u64)>,
    natures: std::collections::HashMap<usize, Nature>,
    /// How many tuples and the like we are in.
    depth: usize,
}

impl DeepCopy {
    unsafe fn copy(&mut self, kind: i64, value: u64) -> Part {
        let shared = || {
            retain_value(kind, value);
            Part(kind, value)
        };
        if value == 0 {
            return Part(kind, value);
        }
        match kind & 255 {
            KIND_LIST | KIND_DICT | KIND_SET | KIND_FROZENSET | KIND_TUPLE | KIND_OBJECT => {}
            KIND_MIXED => {
                let mixed = value as *const PyMixed;
                let (inner_kind, inner) = ((*mixed).kind as i64, (*mixed).value);
                let new = self.deeper(|this| this.copy(inner_kind, inner));
                return if new.1 == inner { shared() } else { Part(kind, py_mixed_new(inner_kind, new.take()) as u64) };
            }
            KIND_ITEMS..=KIND_TASK => refuse_copy(kind, value),
            _ => return shared(),
        }
        if let Some(known) = self.copies.get(&value) {
            retain_value(kind, known.1);
            return Part(kind, known.1);
        }
        let new = match kind & 255 {
            KIND_LIST => new_list((*(value as *const PyList)).kind, Vec::new()) as u64,
            KIND_DICT => new_dict(dict(value as *const PyDict).kind, 0, Vec::new(), 0, Vec::new()) as u64,
            KIND_SET | KIND_FROZENSET => new_set(set(value as *const PySet).kind) as u64,
            KIND_TUPLE => {
                let tuple = value as *const PyTuple;
                let items = tuple_items(tuple);
                let parts: Vec<Part> = self.deeper(|this| items.iter().enumerate().map(|(i, item)| this.copy(tuple_kind(tuple, i), *item)).collect());
                // The items can contain the tuple, and have copied it already.
                if let Some(known) = self.copies.get(&value) {
                    retain_value(kind, known.1);
                    return Part(kind, known.1);
                }
                let new = if parts.iter().zip(items).all(|(part, item)| part.1 == *item) {
                    shared().take()
                } else {
                    let new = new_tuple((*tuple).kinds, (*tuple).len as i64);
                    let places = new.add(1) as *mut u64;
                    parts.into_iter().enumerate().for_each(|(i, part)| *places.add(i) = part.take());
                    new as u64
                };
                return self.remember(kind, value, new);
            }
            _ => {
                let object = value as *mut PyObject;
                let class = (*object).class;
                match *self.natures.entry(class).or_insert_with(|| nature_of(class)) {
                    Nature::Shared => return shared(),
                    Nature::Refused => refuse_copy(kind, value),
                    Nature::Plain => blank_like(object) as u64,
                }
            }
        };
        self.waiting.push((kind, value, new));
        self.remember(kind, value, new)
    }

    unsafe fn remember(&mut self, kind: i64, value: u64, new: u64) -> Part {
        self.copies.insert(value, Part(kind, new));
        retain_value(kind, new);
        Part(kind, new)
    }

    unsafe fn deeper<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        if self.depth == JSON_MAX_DEPTH {
            fail(0, "RecursionError: maximum recursion depth exceeded");
        }
        self.depth += 1;
        let result = run(self);
        self.depth -= 1;
        result
    }

    /// Copies what is in a container or object.
    unsafe fn fill(&mut self, kind: i64, old: u64, new: u64) {
        match kind & 255 {
            KIND_LIST => {
                let (old, new) = (old as *const PyList, new as *mut PyList);
                edit(new, |copies| copies.reserve_exact((*old).len));
                for item in items(old) {
                    let part = self.copy((*old).kind, *item);
                    edit(new, |copies| copies.push(part.take()));
                }
            }
            KIND_DICT => {
                let old = dict(old as *const PyDict);
                let pairs: Vec<(Part, Part)> = old.live().map(|entry| (self.copy(old.kind & 255, entry.key), self.copy(old.value_kind(), entry.value))).collect();
                if pairs.iter().zip(old.live()).any(|((key, _), entry)| key.1 != entry.key) {
                    self.order.push((kind, new));
                    self.unhashed.insert(new, pairs.into_iter().map(|(key, value)| (key, Some(value))).collect());
                    return;
                }
                let new = dict_mut(new as *mut PyDict);
                let mut entries = old.entries.clone();
                for (entry, (key, value)) in entries.iter_mut().filter(|entry| entry.hash != 0).zip(pairs) {
                    (entry.key, entry.value) = (key.take(), value.take());
                }
                (new.len, new.entries, new.first, new.table) = (old.len, entries, old.first, old.table.clone());
            }
            KIND_SET | KIND_FROZENSET => {
                let old = set(old as *const PySet);
                let keys: Vec<Part> = old.live().map(|place| self.copy(old.kind, place.key)).collect();
                if keys.iter().zip(old.live()).any(|(key, place)| key.1 != place.key) {
                    self.order.push((kind, new));
                    self.unhashed.insert(new, keys.into_iter().map(|key| (key, None)).collect());
                    return;
                }
                let new = set_mut(new as *mut PySet);
                keys.into_iter().for_each(|key| _ = key.take());
                (new.len, new.table, new.fill, new.finger) = (old.len, old.table.clone(), old.fill, old.finger);
            }
            _ => {
                let (old, new) = (old as *mut PyObject, new as *mut PyObject);
                for (i, kind) in class_data((*old).class).fields.iter().enumerate() {
                    *attributes(new).add(i) = self.copy(*kind, *attributes(old).add(i)).take();
                }
            }
        }
    }

    /// Adds the keys that were left out, first to those dicts and sets on which
    /// the hashes of others can depend.
    unsafe fn add_keys(&mut self) {
        let mut seen = std::collections::HashSet::new();
        let mut steps: Vec<(i64, u64, bool)> = std::mem::take(&mut self.order).into_iter().rev().map(|(kind, value)| (kind, value, false)).collect();
        while let Some((kind, value, is_ready)) = steps.pop() {
            if is_ready {
                for (key, item) in self.unhashed.remove(&value).unwrap_or_default() {
                    match item {
                        Some(item) => {
                            let old = py_dict_set_default(value as *mut PyDict, key.1, item.1);
                            drop(Part(item.0, old));
                        }
                        None => py_set_add(value as *mut PySet, key.1),
                    }
                }
                continue;
            }
            let leads_on = matches!(kind & 255, KIND_LIST | KIND_DICT | KIND_SET | KIND_FROZENSET | KIND_TUPLE | KIND_OBJECT | KIND_MIXED);
            if value == 0 || !leads_on || !seen.insert(value) {
                continue;
            }
            if let Some(pairs) = self.unhashed.get(&value) {
                steps.push((kind, value, true));
                let parts = pairs.iter().flat_map(|(key, item)| [Some(key), item.as_ref()]).flatten();
                steps.extend(parts.map(|part| (part.0, part.1, false)));
            }
            visit_parts(kind, value, |kind, value| steps.push((kind, value, false)));
        }
    }
}

/// Replaces the only item of a list by its copy.
#[no_mangle]
pub unsafe extern "C" fn py_copy(place: *mut PyList, deep: u8, _line: i64) {
    guard(|| {
        let (kind, value) = ((*place).kind, items(place)[0]);
        let new = if deep == 0 {
            shallow_copy(kind, value)
        } else {
            let mut work = DeepCopy::default();
            let result = work.copy(kind, value);
            while let Some((kind, old, new)) = work.waiting.pop() {
                work.fill(kind, old, new);
            }
            if !work.order.is_empty() {
                work.add_keys();
            }
            result.take()
        };
        edit(place, |items| items[0] = new);
        release_values(kind, [&value]);
    })
}
