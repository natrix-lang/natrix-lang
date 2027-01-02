// ---- What happens when an object is freed ----

// The runtime is one file, so this continues `rt.rs`.
//
// A `__del__` can do anything, such as changing the list that an object was just removed
// from. So it never runs where an object loses its last reference. The object waits in
// a queue instead, and compiled code calls `py_checkpoint` at the end of each statement
// and around calls, where this is safe. The same is true for functions that wait for the
// end of an object with a weak reference. Programs that have neither do not call it.

/// What is left to do at the next checkpoint. The queue has a reference to each object.
enum Ending {
    Finalize(*mut PyObject),
    /// The object of a weak reference is gone.
    Lost(*mut PyObject),
    /// Values that nobody needs any more.
    Release(Vec<(i64, u64)>),
}

static QUEUE: Single<Vec<Ending>> = Single(std::cell::UnsafeCell::new(Vec::new()));
/// Whether the next checkpoint has something to do.
static IS_PENDING: Single<bool> = Single(std::cell::UnsafeCell::new(false));
/// Whether freeing objects can run code of the program, so that there are checkpoints.
static RUNS_CODE: Single<bool> = Single(std::cell::UnsafeCell::new(false));
/// Whether all objects have been finalized, because the program ends.
static HAS_ENDED: Single<bool> = Single(std::cell::UnsafeCell::new(false));
static ENDED_WITH: Single<i32> = Single(std::cell::UnsafeCell::new(0));
/// The objects that weak references to an object belong to.
static WEAK: Single<Option<std::collections::HashMap<u64, Vec<*mut PyObject>>>> = Single(std::cell::UnsafeCell::new(None));
/// Variables of functions that an exception has ended. Like in CPython, they live as
/// long as the exception.
static KEPT: Single<Option<std::collections::HashMap<u64, Vec<(i64, u64)>>>> = Single(std::cell::UnsafeCell::new(None));
/// Objects of `weakref.finalize`, which stay until they have been called.
static LAST_CALLS: Single<Vec<*mut PyObject>> = Single(std::cell::UnsafeCell::new(Vec::new()));
static IS_COLLECTING: Single<bool> = Single(std::cell::UnsafeCell::new(false));

/// What watched objects have in front of them, before [`hidden`].
struct Watched {
    /// Counts all watched objects, to keep them in order.
    number: u64,
    is_finalized: bool,
    /// The attribute with a weak reference, if it refers to something.
    weak: Option<std::num::NonZeroU32>,
}

unsafe fn watched<'a>(object: *mut PyObject) -> &'a mut Watched {
    &mut *((object as *mut u8).sub(2 * HIDDEN) as *mut Watched)
}

unsafe fn watch(object: *mut PyObject) {
    static NUMBER: Single<u64> = Single(std::cell::UnsafeCell::new(0));
    *NUMBER.0.get() += 1;
    *watched(object) = Watched { number: *NUMBER.0.get(), is_finalized: false, weak: None };
}

/// Sorts watched objects by when they were made.
unsafe fn in_order(mut objects: Vec<*mut PyObject>) -> Vec<*mut PyObject> {
    objects.sort_by_key(|object| watched(*object).number);
    objects
}

/// Whether an object has a `__del__` that has not been called yet.
unsafe fn has_finalizer(object: *mut PyObject) -> bool {
    !*HAS_ENDED.0.get() && !watched(object).is_finalized && class_data((*object).class).hooks[HOOK_DEL].is_some()
}

unsafe fn queue(event: Ending) {
    (*QUEUE.0.get()).push(event);
    *IS_PENDING.0.get() = true;
}

/// Whether an object without references can be freed now. If not, the queue has it.
unsafe fn may_end(object: *mut PyObject) -> bool {
    if has_finalizer(object) {
        (*object).refs = 1;
        queue(Ending::Finalize(object));
        return false;
    }
    forget(object);
    lose(object, false);
    if let Some(kept) = (*KEPT.0.get()).as_mut().and_then(|kept| kept.remove(&(object as u64))) {
        queue(Ending::Release(kept));
    }
    true
}

/// Calls a method that the runtime knows, without arguments.
unsafe fn call_quietly(object: *mut PyObject, which: usize) {
    let Some((function, _)) = hook(object, which) else { return };
    let function: unsafe extern "C" fn(*mut PyObject) -> i64 = std::mem::transmute(function);
    let what = if which == HOOK_DEL { "__del__" } else { "a callback" };
    aside(|| format!("<function {}.{what} at 0x{:016X}>", qualified_name(object), function as usize), || {
        // Compiled functions own their arguments.
        py_object_retain(object);
        function(object);
    });
}

/// Calls `__del__`, which happens only once for each object.
unsafe fn finalize(object: *mut PyObject) {
    watched(object).is_finalized = true;
    call_quietly(object, HOOK_DEL);
}

/// Does what waits in the queue. What that leads to comes before the rest.
unsafe fn run_finalizers() {
    let take = || std::mem::take(&mut *QUEUE.0.get()).into_iter().rev();
    let mut waiting: Vec<Ending> = take().collect();
    while let Some(event) = waiting.pop() {
        match event {
            Ending::Finalize(object) => {
                finalize(object);
                py_object_release(object);
            }
            Ending::Lost(object) => {
                if !*HAS_ENDED.0.get() {
                    call_quietly(object, HOOK_LOST);
                }
                py_object_release(object);
            }
            Ending::Release(mut values) => {
                let (kind, value) = values.remove(0);
                release_values(kind, [&value]);
                if !values.is_empty() {
                    waiting.push(Ending::Release(values));
                }
            }
        }
        waiting.extend(take());
    }
}

/// Runs what waits for a place where code of the program can run.
#[no_mangle]
pub unsafe extern "C" fn py_checkpoint() {
    if !std::mem::take(&mut *IS_PENDING.0.get()) {
        return;
    }
    run_finalizers();
    let tracked = TRACKED.0.get();
    if (*tracked).objects.len() >= (*tracked).limit {
        collect();
    }
}

/// Searches for circles, unless that is why this code runs.
unsafe fn collect() -> usize {
    if std::mem::replace(&mut *IS_COLLECTING.0.get(), true) {
        return 0;
    }
    let count = collect_circles();
    *IS_COLLECTING.0.get() = false;
    note_collected();
    run_finalizers();
    count
}

/// Called first if freeing objects can run code of the program.
#[no_mangle]
pub unsafe extern "C" fn py_use_checkpoints() {
    *RUNS_CODE.0.get() = true;
}

/// The end of the program, before the global variables are released. CPython finalizes
/// all objects that still exist while functions can use them.
#[no_mangle]
pub unsafe extern "C" fn py_finish(is_last: i64) {
    if is_last != 0 {
        return finish_objects();
    }
    let raised = py_take_raised();
    if !raised.is_null() {
        *ENDED_WITH.0.get() = report(raised);
        py_object_release(raised);
    }
    run_finalizers();
    while let Some(last) = (*LAST_CALLS.0.get()).pop() {
        *IS_EXIT.0.get() = true;
        call_quietly(last, HOOK_LOST);
        py_object_release(last);
        run_finalizers();
    }
    collect();
}

/// What the global variables own at the end of the program.
static LAST_VALUES: Single<Vec<(i64, u64)>> = Single(std::cell::UnsafeCell::new(Vec::new()));

/// Notes what a global variable owns at the end.
#[no_mangle]
pub unsafe extern "C" fn py_end_global(kind: i64, value: u64) {
    if matches!(kind & 255, KIND_GENERATOR | KIND_LIST | KIND_DICT | KIND_SET | KIND_FROZENSET | KIND_TUPLE | KIND_OBJECT | KIND_MIXED) && value != 0 {
        *(value as *mut i64) += 1;
        (*LAST_VALUES.0.get()).push((kind, value));
    }
}

/// Finalizes what the globals lead to, in the order of CPython: first what they own
/// themselves, then the parts of that, and so on. All of it stays until the end, because
/// finalizers can use it.
unsafe fn finish_globals() {
    let mut seen = std::collections::HashSet::new();
    let mut all = Vec::new();
    let mut at = 0;
    loop {
        for (kind, value) in std::mem::take(&mut *LAST_VALUES.0.get()) {
            if seen.insert(value) {
                all.push((kind, value));
            } else {
                release_values(kind, [&value]);
            }
        }
        let Some((kind, value)) = all.get(at).copied() else { break };
        at += 1;
        // A generator releases its variables when it is closed.
        if kind & 255 == KIND_GENERATOR && (*(value as *const PyGenerator)).state > 0 {
            continue;
        }
        let mut parts = Vec::new();
        visit_parts(kind, value, |kind, value| parts.push((kind, value)));
        if matches!(kind & 255, KIND_LIST | KIND_TUPLE) {
            parts.reverse();
        }
        parts.into_iter().for_each(|(kind, value)| py_end_global(kind, value));
    }
    for (kind, value) in &mut all {
        if *kind & 255 == KIND_GENERATOR {
            if !finish_generator(*value as *mut PyGenerator) {
                *value = 0;
            }
        } else if *kind & 255 == KIND_OBJECT {
            let object = *value as *mut PyObject;
            if class_data((*object).class).is_watched && has_finalizer(object) {
                finalize(object);
            }
        }
        run_finalizers();
    }
    for (kind, value) in all.into_iter().filter(|(_, value)| *value != 0) {
        release_values(kind, [&value]);
    }
    run_finalizers();
}

/// Finalizes the objects that still exist when the globals have lost theirs.
unsafe fn finish_objects() {
    finish_globals();
    collect();
    // Finalizers could make new objects without an end.
    for _ in 0..10 {
        let objects = (*TRACKED.0.get()).objects.iter().copied();
        let objects = objects.filter(|object| class_data((**object).class).is_watched && has_finalizer(*object));
        let objects = in_order(objects.collect());
        if objects.is_empty() {
            break;
        }
        objects.iter().for_each(|object| (**object).refs += 1);
        objects.iter().for_each(|object| finalize(*object));
        objects.iter().for_each(|object| py_object_release(*object));
        run_finalizers();
    }
    *HAS_ENDED.0.get() = true;
}

/// Hands a variable of a function that ends with the pending exception over to it.
#[no_mangle]
pub unsafe extern "C" fn py_keep(kind: i64, value: u64) {
    if value == 0 {
        return;
    }
    let raised = py_raised;
    if raised.is_null() || value == raised as u64 {
        return release_values(kind, [&value]);
    }
    (*KEPT.0.get()).get_or_insert_default().entry(raised as u64).or_default().push((kind, value));
}

// ---- Weak references ----

/// Makes an attribute of `holder` refer to an object, without owning it.
#[no_mangle]
pub unsafe extern "C" fn py_weak_set(holder: *mut PyObject, slot: i64, object: *mut PyObject) {
    forget(holder);
    *attributes(holder).add(slot as usize) = object as u64;
    let class = (!object.is_null()).then(|| class_data((*object).class));
    // Others are functions that are never freed.
    if class.is_some_and(|class| class.is_watched) {
        watched(holder).weak = std::num::NonZeroU32::new(slot as u32 + 1);
        (*WEAK.0.get()).get_or_insert_default().entry(object as u64).or_default().push(holder);
    }
}

/// Ends the weak reference that an object has, if any.
unsafe fn forget(holder: *mut PyObject) {
    let Some(slot) = watched(holder).weak.take() else { return };
    let object = *attributes(holder).add(slot.get() as usize - 1);
    let Some(weak) = &mut *WEAK.0.get() else { return };
    if let Some(holders) = weak.get_mut(&object) {
        holders.retain(|other| *other != holder);
        if holders.is_empty() {
            weak.remove(&object);
        }
    }
}

/// Clears all weak references to an object. During a search for circles, those that are
/// garbage too learn nothing of it.
unsafe fn lose(object: *mut PyObject, is_search: bool) {
    let Some(holders) = (*WEAK.0.get()).as_mut().and_then(|weak| weak.remove(&(object as u64))) else { return };
    // The latest one comes first.
    for holder in holders.into_iter().rev() {
        let slot = watched(holder).weak.take().expect("it refers to the object").get() as usize - 1;
        *attributes(holder).add(slot) = 0;
        let is_garbage = is_search && hidden(holder).1 != IN_USE;
        if !is_garbage && !*HAS_ENDED.0.get() {
            (*holder).refs += 1;
            queue(Ending::Lost(holder));
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_weak_count(object: *mut PyObject, _line: i64) -> i64 {
    (*WEAK.0.get()).as_ref().and_then(|weak| weak.get(&(object as u64))).map_or(0, |holders| holders.len() as i64)
}

/// Keeps an object of `weakref.finalize` until it is called or the program ends.
#[no_mangle]
pub unsafe extern "C" fn py_weak_keep(object: *mut PyObject, keep: u8, _line: i64) {
    let last = &mut *LAST_CALLS.0.get();
    if keep != 0 {
        py_object_retain(object);
        last.push(object);
    } else if let Some(place) = last.iter().position(|other| *other == object) {
        last.remove(place);
        py_object_release(object);
    }
}

static IS_EXIT: Single<bool> = Single(std::cell::UnsafeCell::new(false));

/// Whether the program ends.
#[no_mangle]
pub unsafe extern "C" fn py_weak_is_exit(_line: i64) -> u8 {
    *IS_EXIT.0.get() as u8
}

// ---- gc ----

#[no_mangle]
pub unsafe extern "C" fn py_gc_collect(_line: i64) -> i64 {
    run_finalizers();
    collect() as i64
}

#[no_mangle]
pub unsafe extern "C" fn py_gc_enable(enable: u8, _line: i64) {
    *COLLECTS.0.get() = enable != 0;
    note_collected();
}

#[no_mangle]
pub unsafe extern "C" fn py_gc_is_enabled(_line: i64) -> u8 {
    *COLLECTS.0.get() as u8
}

/// How many objects there are that could be part of a circle.
#[no_mangle]
pub unsafe extern "C" fn py_gc_count(_line: i64) -> i64 {
    (*TRACKED.0.get()).objects.len() as i64
}
