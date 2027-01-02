
// ---- asyncio ----

// Tasks and futures, the event loop, and asynchronous generators. The rest of `asyncio`
// is in `src/library/asyncio.py`.

/// Something that a coroutine can wait for.
#[repr(C)]
pub struct PyTask {
    refs: i64,
    work: Work,
    state: Progress,
    result: u64,
    result_kind: i64,
    /// Null unless it has failed or was cancelled.
    exception: *mut PyObject,
    /// Whether anybody has asked for the exception.
    retrieved: bool,
    /// Whether it only is a call that the event loop makes later.
    hidden: bool,
    /// Tasks to go on with once this one is done. They are owned.
    waiters: Vec<*mut PyTask>,
    /// What its coroutine waits for, or null. It is owned.
    waits_for: *mut PyTask,
    /// The CancelledError to raise in it as soon as it runs, or null.
    cancelling: *mut PyObject,
    /// How often it was cancelled.
    cancels: i64,
    /// Its place among the tasks of the event loop.
    place: usize,
    number: u64,
    /// Null if it is named after its number.
    name: *mut PyStr,
}

#[derive(Clone, Copy, PartialEq)]
enum Progress {
    Pending,
    Finished,
    Cancelled,
}

enum Work {
    /// Null once it has ended.
    Coroutine(*mut PyGenerator),
    /// Gets its result from the program.
    Future,
    /// The seconds, until somebody waits for it.
    Timer(Option<f64>),
    /// Lets everything else run once. All tasks can wait for the same one: it is over for
    /// those that go on while they wait for it.
    Pause,
    Gather(Gathering),
}

struct Gathering {
    /// They are owned.
    tasks: Vec<*mut PyTask>,
    /// The number of those not done yet.
    left: usize,
    /// Whether exceptions are results.
    with_errors: bool,
    /// The kind of the items of the list, or the kinds of those of the tuple.
    kind: i64,
    kinds: *const PyStr,
}

enum Event {
    Step(*mut PyTask),
    /// A `gather` learns that one of its tasks is done.
    Gathered(*mut PyTask, *mut PyTask),
    /// A timer is over, or a hidden task starts.
    Awake(*mut PyTask),
}

/// Everything that belongs to one event loop.
struct EventLoop {
    ready: std::collections::VecDeque<Event>,
    timers: std::collections::BinaryHeap<Timer>,
    /// Timers with the same time are over in the order in which they were made.
    made: u64,
    /// The task whose coroutine runs right now. The queue has given it up, so
    /// `run_round` owns it.
    current: *mut PyTask,
    /// All that are not done, except hidden ones. They are not owned.
    tasks: Vec<*mut PyTask>,
    /// An exception that ends the loop at once, such as SystemExit, or null.
    fatal: *mut PyObject,
    pause: *mut PyTask,
}

struct Timer {
    when: system::Instant,
    made: u64,
    task: *mut PyTask,
}

impl PartialEq for Timer {
    fn eq(&self, other: &Timer) -> bool {
        self.made == other.made
    }
}

impl Eq for Timer {}

impl PartialOrd for Timer {
    fn partial_cmp(&self, other: &Timer) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Timer {
    /// The first one is the greatest.
    fn cmp(&self, other: &Timer) -> std::cmp::Ordering {
        (other.when, other.made).cmp(&(self.when, self.made))
    }
}

/// What the runtime knows about `asyncio`.
struct Async {
    running: Option<EventLoop>,
    /// The number of tasks that there have been.
    count: u64,
}

static ASYNC: Single<Async> = Single(std::cell::UnsafeCell::new(Async { running: None, count: 0 }));

unsafe fn running_loop() -> Option<&'static mut EventLoop> {
    (*ASYNC.0.get()).running.as_mut()
}

/// The event loop, or a RuntimeError.
unsafe fn event_loop(line: i64) -> Option<&'static mut EventLoop> {
    let this = running_loop();
    if this.is_none() {
        raise::<()>(line, "RuntimeError: no running event loop");
    }
    this
}

fn new_task(work: Work, result_kind: i64) -> *mut PyTask {
    #[cfg(natrix_check)]
    LIVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Box::into_raw(Box::new(PyTask {
        refs: 1,
        work,
        state: Progress::Pending,
        result: 0,
        result_kind,
        exception: std::ptr::null_mut(),
        retrieved: false,
        hidden: false,
        waiters: Vec::new(),
        waits_for: std::ptr::null_mut(),
        cancelling: std::ptr::null_mut(),
        cancels: 0,
        place: usize::MAX,
        number: 0,
        name: std::ptr::null_mut(),
    }))
}

unsafe fn retain_task(this: *mut PyTask) -> *mut PyTask {
    check_alive(this);
    (*this).refs += 1;
    this
}

/// Adds an owner to a value.
unsafe fn retain_value(kind: i64, value: u64) {
    retain_values(kind, [&value]);
}

#[no_mangle]
pub unsafe extern "C" fn py_task_release(this: *mut PyTask) {
    if this.is_null() {
        return;
    }
    check_alive(this);
    (*this).refs -= 1;
    if (*this).refs == 0 {
        free_task(this);
    }
}

/// Calls `visit` for all that a task owns and that can be part of a circle.
unsafe fn visit_task(this: *const PyTask, visit: &mut impl FnMut(i64, u64)) {
    let this = &*this;
    let gathered = match &this.work {
        Work::Coroutine(coroutine) => {
            visit(KIND_GENERATOR, *coroutine as u64);
            &[][..]
        }
        Work::Gather(gathering) => &gathering.tasks[..],
        _ => &[][..],
    };
    this.waiters.iter().chain(gathered).chain([&this.waits_for]).for_each(|task| visit(KIND_TASK, *task as u64));
    visit(KIND_OBJECT, this.cancelling as u64);
    visit(KIND_OBJECT, this.exception as u64);
    if this.state == Progress::Finished && this.exception.is_null() {
        visit(this.result_kind, this.result);
    }
}

unsafe fn free_task(this: *mut PyTask) {
    let is_forgotten = (*this).state == Progress::Finished && !(*this).exception.is_null() && !(*this).retrieved;
    if is_forgotten && matches!((*this).work, Work::Coroutine(_) | Work::Future) {
        flush();
        let what = if let Work::Future = (*this).work { "Future" } else { "Task" };
        print_error(format!("{what} exception was never retrieved\n").as_bytes());
        aside(|| "a task".to_string(), || {
            report((*this).exception);
        });
    }
    forget_task(this);
    if matches!((*this).work, Work::Coroutine(coroutine) if !coroutine.is_null()) {
        (*this).refs = 1;
        drop_coroutine(this);
        (*this).refs = 0;
    }
    let waiters = std::mem::take(&mut (*this).waiters);
    waiters.into_iter().for_each(|task| py_task_release(task));
    py_task_release(std::mem::replace(&mut (*this).waits_for, std::ptr::null_mut()));
    py_object_release(std::mem::replace(&mut (*this).cancelling, std::ptr::null_mut()));
    match std::mem::replace(&mut (*this).work, Work::Pause) {
        Work::Gather(gathering) => gathering.tasks.into_iter().for_each(|task| py_task_release(task)),
        _ => {}
    }
    py_object_release((*this).exception);
    if !(*this).name.is_null() {
        py_release((*this).name);
    }
    if (*this).state == Progress::Finished && (*this).exception.is_null() {
        release_values((*this).result_kind, [&(*this).result]);
    }
    #[cfg(not(natrix_check))]
    drop(Box::from_raw(this));
    #[cfg(natrix_check)]
    {
        (*this).refs = DEAD;
        LIVE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Takes a task off the list of those that are not done.
unsafe fn forget_task(this: *mut PyTask) {
    let place = std::mem::replace(&mut (*this).place, usize::MAX);
    if let (Some(events), true) = (running_loop(), place != usize::MAX) {
        events.tasks.swap_remove(place);
        if let Some(moved) = events.tasks.get(place) {
            (**moved).place = place;
        }
    }
}

unsafe fn task_repr(this: *const PyTask) -> String {
    let state = match (*this).state {
        Progress::Pending => "pending",
        Progress::Finished => "finished",
        Progress::Cancelled => "cancelled",
    };
    match (*this).work {
        Work::Coroutine(_) => format!("<Task {state} name={}>", quoted(&task_name(this))),
        Work::Gather(_) => format!("<_GatheringFuture {state}>"),
        _ => format!("<Future {state}>"),
    }
}

unsafe fn task_name(this: *const PyTask) -> String {
    if (*this).name.is_null() { format!("Task-{}", (*this).number) } else { text((*this).name).to_string() }
}

/// Ends a task. `result` and `exception` get a new owner.
unsafe fn finish_task(this: *mut PyTask, state: Progress, result: u64, exception: *mut PyObject) {
    ((*this).state, (*this).result, (*this).exception) = (state, result, exception);
    forget_task(this);
    let Some(events) = running_loop() else { return };
    for waiter in std::mem::take(&mut (*this).waiters) {
        events.ready.push_back(match (*waiter).work {
            Work::Gather(..) => Event::Gathered(waiter, retain_task(this)),
            _ => Event::Step(waiter),
        });
    }
}

unsafe fn is_done(this: *const PyTask) -> bool {
    check_alive(this);
    (*this).state != Progress::Pending
}

unsafe fn is_cancelled_error(exception: *mut PyObject) -> bool {
    is_subclass((*exception).class, cancelled_class())
}

unsafe fn cancelled_error() -> *mut PyObject {
    let error = py_object_new(cancelled_class() as i64);
    set_args(error, std::ptr::null_mut());
    error
}

unsafe fn cancelled_class() -> usize {
    let found = (*CLASSES.0.get()).iter().position(|class| class.name.trim_start_matches('@') == "asyncio.exceptions¦CancelledError");
    found.expect("the library has it")
}

#[no_mangle]
pub unsafe extern "C" fn py_async_state(this: *const PyTask, _line: i64) -> i64 {
    check_alive(this);
    (*this).state as i64
}

#[no_mangle]
pub unsafe extern "C" fn py_async_error(this: *mut PyTask, _line: i64) -> *mut PyObject {
    (*this).retrieved = true;
    if !(*this).exception.is_null() {
        py_object_retain((*this).exception);
    }
    (*this).exception
}

#[no_mangle]
pub unsafe extern "C" fn py_task_result(this: *mut PyTask, line: i64) -> u64 {
    check_alive(this);
    if !(*this).exception.is_null() {
        (*this).retrieved = true;
        py_object_retain((*this).exception);
        py_raise((*this).exception, line);
        return 0;
    }
    retain_value((*this).result_kind, (*this).result);
    (*this).result
}

#[no_mangle]
pub unsafe extern "C" fn py_task_await(_outer: *mut PyGenerator, this: *mut PyTask, line: i64) -> u8 {
    check_alive(this);
    if !py_raised.is_null() || is_done(this) {
        if let (Work::Pause, Some(events)) = (&(*this).work, running_loop()) {
            if !events.current.is_null() && (*events.current).waits_for == this {
                py_task_release(std::mem::replace(&mut (*events.current).waits_for, std::ptr::null_mut()));
            }
        }
        return 0;
    }
    let Some(events) = event_loop(line) else { return 0 };
    let current = events.current;
    if this == current {
        return raise(line, "RuntimeError: Task cannot await on itself");
    }
    if current.is_null() {
        return raise(line, "RuntimeError: nothing can wait here: this is called by the event loop itself");
    }
    if (*current).waits_for == this {
        // It is a pause, see `step_task`.
        py_task_release(std::mem::replace(&mut (*current).waits_for, std::ptr::null_mut()));
        return 0;
    }
    (*current).waits_for = retain_task(this);
    match &mut (*this).work {
        Work::Pause => {
            events.ready.push_back(Event::Step(retain_task(current)));
            return 1;
        }
        Work::Timer(seconds) => {
            if let Some(seconds) = seconds.take() {
                start_timer(events, seconds, retain_task(this));
            }
        }
        _ => {}
    }
    (*this).waiters.push(retain_task(current));
    1
}

/// Wakes up a task later, which then belongs to the event loop.
fn start_timer(events: &mut EventLoop, seconds: f64, task: *mut PyTask) {
    let seconds = std::time::Duration::from_secs_f64(seconds.clamp(0.0, 1e9));
    events.made += 1;
    events.timers.push(Timer { when: system::Instant::now() + seconds, made: events.made, task });
}

#[no_mangle]
pub unsafe extern "C" fn py_async_start(coroutine: *mut PyGenerator, line: i64) -> *mut PyTask {
    let Some(events) = event_loop(line) else { return std::ptr::null_mut() };
    let task = py_async_hidden(coroutine);
    let count = &mut (*ASYNC.0.get()).count;
    *count += 1;
    ((*task).hidden, (*task).number, (*task).place) = (false, *count, events.tasks.len());
    (*task).result_kind = (*coroutine).result_kind;
    events.tasks.push(task);
    events.ready.push_back(Event::Step(retain_task(task)));
    task
}

/// Only needs an event loop once something makes it run.
#[no_mangle]
pub unsafe extern "C" fn py_async_hidden(coroutine: *mut PyGenerator) -> *mut PyTask {
    check_alive(coroutine);
    (*coroutine).refs += 1;
    let task = new_task(Work::Coroutine(coroutine), (*coroutine).result_kind);
    (*task).hidden = true;
    task
}

#[no_mangle]
pub extern "C" fn py_async_future(kind: i64) -> *mut PyTask {
    new_task(Work::Future, kind)
}

#[no_mangle]
pub extern "C" fn py_async_waiter(_line: i64) -> *mut PyTask {
    new_task(Work::Future, KIND_NONE)
}

#[no_mangle]
pub unsafe extern "C" fn py_async_wake(this: *mut PyTask, _line: i64) {
    finish_task(this, Progress::Finished, 0, std::ptr::null_mut());
}

#[no_mangle]
pub extern "C" fn py_async_timer(seconds: f64, line: i64) -> *mut PyTask {
    if seconds.is_nan() {
        return raise(line, "ValueError: Invalid delay: NaN (not a number)");
    }
    new_task(Work::Timer(Some(seconds)), KIND_NONE)
}

#[no_mangle]
pub unsafe extern "C" fn py_async_pause(_line: i64) -> *mut PyTask {
    running_loop().map_or_else(|| new_task(Work::Pause, KIND_NONE), |events| retain_task(events.pause))
}

#[no_mangle]
pub unsafe extern "C" fn py_async_finish(this: *mut PyTask, result: u64) {
    check_alive(this);
    finish_task(this, Progress::Finished, result, std::ptr::null_mut());
}

#[no_mangle]
pub unsafe extern "C" fn py_async_fail(this: *mut PyTask, exception: *mut PyObject, _line: i64) {
    check_alive(this);
    py_object_retain(exception);
    finish_task(this, Progress::Finished, 0, exception);
}

#[no_mangle]
pub unsafe extern "C" fn py_async_same(this: *mut PyTask, _line: i64) -> *mut PyTask {
    retain_task(this)
}

/// Cancels a task, or what it waits for. Returns whether that is possible.
#[no_mangle]
pub unsafe extern "C" fn py_async_cancel(this: *mut PyTask, error: *mut PyObject, line: i64) -> u8 {
    if is_done(this) {
        return 0;
    }
    (*this).retrieved = false;
    match &(*this).work {
        Work::Coroutine(_) if (*this).hidden && (*this).waits_for.is_null() => {
            // It never runs. The end of a timer needs no event loop any more.
            drop_coroutine(this);
            py_object_retain(error);
            finish_task(this, Progress::Cancelled, 0, error);
        }
        Work::Coroutine(_) => {
            (*this).cancels += 1;
            let waits_for = (*this).waits_for;
            if waits_for.is_null() || py_async_cancel(waits_for, error, line) == 0 {
                replace_error(&mut (*this).cancelling, error);
            }
        }
        // What waits for it is ready to go on already.
        Work::Pause => return 0,
        Work::Gather(gathering) => {
            let tasks: Vec<*mut PyTask> = gathering.tasks.iter().map(|task| retain_task(*task)).collect();
            let mut any = false;
            for task in tasks {
                any |= py_async_cancel(task, error, line) != 0;
                py_task_release(task);
            }
            if any {
                replace_error(&mut (*this).cancelling, error);
            }
            return any as u8;
        }
        _ => {
            py_object_retain(error);
            finish_task(this, Progress::Cancelled, 0, error);
        }
    }
    1
}

unsafe fn replace_error(place: &mut *mut PyObject, error: *mut PyObject) {
    py_object_retain(error);
    py_object_release(std::mem::replace(place, error));
}

#[no_mangle]
pub unsafe extern "C" fn py_async_cancels(this: *mut PyTask, change: i64, _line: i64) -> i64 {
    (*this).cancels = ((*this).cancels + change).max(0);
    if (*this).cancels == 0 && change < 0 {
        // It has not started to end, and need not any more.
        py_object_release(std::mem::replace(&mut (*this).cancelling, std::ptr::null_mut()));
    }
    (*this).cancels
}

#[no_mangle]
pub unsafe extern "C" fn py_async_is_running(_line: i64) -> u8 {
    running_loop().is_some() as u8
}

/// The task that runs, or None inside of calls that the event loop makes.
#[no_mangle]
pub unsafe extern "C" fn py_async_current(line: i64) -> *mut PyTask {
    match event_loop(line) {
        Some(events) if !events.current.is_null() && !(*events.current).hidden => retain_task(events.current),
        _ => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_async_count(line: i64) -> i64 {
    event_loop(line).map_or(0, |events| events.tasks.len() as i64)
}

#[no_mangle]
pub unsafe extern "C" fn py_async_task(at: i64, _line: i64) -> *mut PyTask {
    retain_task(running_loop().expect("counted before").tasks[at as usize])
}

#[no_mangle]
pub unsafe extern "C" fn py_async_name(this: *const PyTask, _line: i64) -> *mut PyStr {
    new_str(&task_name(this)) as *mut PyStr
}

#[no_mangle]
pub unsafe extern "C" fn py_async_set_name(this: *mut PyTask, name: *mut PyStr, _line: i64) {
    py_retain(name);
    let old = std::mem::replace(&mut (*this).name, name);
    if !old.is_null() {
        py_release(old);
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_async_attach(this: *mut PyTask, hidden: *mut PyTask, line: i64) {
    if !is_done(this) {
        (*this).waiters.push(retain_task(hidden));
    } else if let Some(events) = event_loop(line) {
        events.ready.push_back(Event::Step(retain_task(hidden)));
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_async_detach(this: *mut PyTask, hidden: *mut PyTask, _line: i64) -> u8 {
    let waiters = &mut (*this).waiters;
    match waiters.iter().position(|waiter| *waiter == hidden) {
        Some(at) => {
            py_task_release(waiters.remove(at));
            1
        }
        None => 0,
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_async_later(seconds: f64, hidden: *mut PyTask, line: i64) {
    let Some(events) = event_loop(line) else { return };
    if seconds < 0.0 {
        events.ready.push_back(Event::Step(retain_task(hidden)));
    } else {
        start_timer(events, seconds, retain_task(hidden));
    }
}

// ---- gather ----

#[no_mangle]
pub unsafe extern "C" fn py_async_gather(tasks: *const PyList, with_errors: u8, kind: i64, kinds: *const PyStr, line: i64) -> *mut PyTask {
    let Some(_) = event_loop(line) else { return std::ptr::null_mut() };
    let tasks: Vec<*mut PyTask> = items(tasks).iter().map(|task| retain_task(*task as *mut PyTask)).collect();
    // The list owns them too, so they stay during the loop.
    let gathering = Gathering { tasks: tasks.clone(), left: tasks.len(), with_errors: with_errors != 0, kind, kinds };
    let this = new_task(Work::Gather(gathering), if kinds.is_null() { KIND_LIST } else { KIND_TUPLE });
    if tasks.is_empty() {
        let nothing = if kinds.is_null() { new_list(kind, Vec::new()) as u64 } else { new_tuple(bytes(kinds), 0) as u64 };
        finish_task(this, Progress::Finished, nothing, std::ptr::null_mut());
    }
    for task in tasks {
        if (*task).waiters.last() == Some(&this) {
            // The same task twice is waited for once.
            if let Work::Gather(gathering) = &mut (*this).work {
                gathering.left -= 1;
            }
        } else if is_done(task) {
            let events = running_loop().expect("checked above");
            events.ready.push_back(Event::Gathered(retain_task(this), retain_task(task)));
        } else {
            (*task).waiters.push(retain_task(this));
        }
    }
    this
}

unsafe fn gathered(this: *mut PyTask, task: *mut PyTask) {
    (*task).retrieved = true;
    if is_done(this) {
        // Another task has failed before, so nobody gets to see this one.
        return;
    }
    let Work::Gather(gathering) = &mut (*this).work else { return };
    if !(*task).exception.is_null() && !gathering.with_errors {
        py_object_retain((*task).exception);
        return finish_task(this, Progress::Finished, 0, (*task).exception);
    }
    gathering.left -= 1;
    if gathering.left > 0 {
        return;
    }
    if !(*this).cancelling.is_null() {
        let error = std::mem::replace(&mut (*this).cancelling, std::ptr::null_mut());
        return finish_task(this, Progress::Finished, 0, error);
    }
    let value = |at: usize, kind: i64| {
        let task = gathering.tasks[at];
        let (from, value) = match (*task).exception.is_null() {
            true => ((*task).result_kind, (*task).result),
            false => (KIND_OBJECT, (*task).exception as u64),
        };
        retain_value(from, value);
        convert(from, value, kind, 0)
    };
    let len = gathering.tasks.len();
    let result = if gathering.kinds.is_null() {
        new_list(gathering.kind, (0..len).map(|at| value(at, gathering.kind)).collect()) as u64
    } else {
        let kinds = bytes(gathering.kinds);
        let tuple = new_tuple(kinds, len as i64);
        for at in 0..len {
            (tuple.add(1) as *mut u64).add(at).write(value(at, *kinds.add(at) as i64));
        }
        tuple as u64
    };
    finish_task(this, Progress::Finished, result, std::ptr::null_mut());
}

// ---- The event loop ----

/// Ends a task that never will by itself, and those that wait for it. Tasks and
/// what they wait for own each other, so nothing else would release them.
unsafe fn abandon(this: *mut PyTask) {
    drop_coroutine(this);
    py_task_release(std::mem::replace(&mut (*this).waits_for, std::ptr::null_mut()));
    for waiter in std::mem::take(&mut (*this).waiters) {
        abandon(waiter);
        py_task_release(waiter);
    }
}

/// Closes the coroutine of a task that will not go on.
unsafe fn drop_coroutine(this: *mut PyTask) {
    let Work::Coroutine(coroutine) = &mut (*this).work else { return };
    let coroutine = std::mem::replace(coroutine, std::ptr::null_mut());
    if !coroutine.is_null() {
        aside(|| "a task that was not done when asyncio.run() ended".to_string(), || py_generator_close(coroutine, 0));
        py_generator_release(coroutine);
    }
}

/// Runs the coroutine of a task up to where it has to wait.
unsafe fn step_task(this: *mut PyTask) {
    let Work::Coroutine(coroutine) = (*this).work else { return };
    if is_done(this) || coroutine.is_null() {
        return;
    }
    let waits_for = (*this).waits_for;
    if !waits_for.is_null() && !(matches!((*waits_for).work, Work::Pause) && (*this).cancelling.is_null()) {
        (*this).waits_for = std::ptr::null_mut();
        py_task_release(waits_for);
    }
    if (*coroutine).is_coroutine > 1 {
        return step_closing(this, coroutine);
    }
    let error = std::mem::replace(&mut (*this).cancelling, std::ptr::null_mut());
    let more = if (*coroutine).state == FINISHED {
        py_object_release(error);
        raise::<u8>(0, "RuntimeError: cannot reuse already awaited coroutine") != 0
    } else if !enter_generator(coroutine, 0) {
        py_object_release(error);
        false
    } else {
        if !error.is_null() {
            py_raise(error, 0);
        }
        resume(coroutine)
    };
    if more {
        return;
    }
    let exception = py_take_raised();
    let result = if exception.is_null() { (*coroutine).value } else { 0 };
    if exception.is_null() {
        (*coroutine).has_value = 0;
    }
    (*this).work = Work::Coroutine(std::ptr::null_mut());
    py_generator_release(coroutine);
    let state = match exception.is_null() {
        false if is_cancelled_error(exception) => Progress::Cancelled,
        _ => Progress::Finished,
    };
    if !exception.is_null() && state == Progress::Finished {
        let ends = ["SystemExit", "KeyboardInterrupt"].iter().any(|name| is_subclass((*exception).class, find_class(name)));
        let events = running_loop().expect("it runs this");
        if (ends || (*this).hidden) && events.fatal.is_null() {
            // Nobody asks for the result of a call by the event loop.
            (*this).retrieved = true;
            if ends {
                py_object_retain(exception);
                events.fatal = exception;
            } else {
                flush();
                print_error(b"Exception in callback\n");
                aside(|| "a callback".to_string(), || {
                    report(exception);
                });
            }
        }
    }
    finish_task(this, state, result, exception);
}

/// Goes on with closing an asynchronous generator that nobody uses any more.
unsafe fn step_closing(this: *mut PyTask, generator: *mut PyGenerator) {
    let mut done = false;
    aside(|| "an asynchronous generator".to_string(), || {
        let state = if (*generator).is_coroutine == IS_ASYNC { py_async_close(generator, 0) } else { py_async_resume_close(generator, 0) };
        done = state != 2;
    });
    if done {
        (*this).work = Work::Coroutine(std::ptr::null_mut());
        py_generator_release(generator);
        finish_task(this, Progress::Finished, 0, std::ptr::null_mut());
    }
}

/// Does what is ready, or waits until something is. Returns whether there was anything to
/// wait for.
unsafe fn run_round() -> bool {
    let events = || running_loop().expect("it runs");
    while events().timers.peek().is_some_and(|timer| is_done(timer.task)) {
        py_task_release(events().timers.pop().expect("just seen").task);
    }
    if events().ready.is_empty() {
        let Some(Timer { when, .. }) = events().timers.peek() else { return false };
        let now = system::Instant::now();
        if *when > now {
            flush();
            system::sleep(*when - now);
        }
    }
    if !events().timers.is_empty() {
        let now = system::Instant::now();
        while events().timers.peek().is_some_and(|timer| timer.when <= now) {
            let task = events().timers.pop().expect("just seen").task;
            events().ready.push_back(Event::Awake(task));
        }
    }
    // What is added meanwhile waits for the next round.
    for _ in 0..events().ready.len() {
        match events().ready.pop_front().expect("counted") {
            Event::Step(task) => run_task(task),
            Event::Gathered(gather, task) => {
                gathered(gather, task);
                py_task_release(task);
                py_task_release(gather);
            }
            Event::Awake(task) if (*task).hidden => run_task(task),
            Event::Awake(task) => {
                if !is_done(task) {
                    finish_task(task, Progress::Finished, 0, std::ptr::null_mut());
                }
                py_task_release(task);
            }
        }
        if !events().fatal.is_null() {
            break;
        }
    }
    true
}

unsafe fn run_task(task: *mut PyTask) {
    running_loop().expect("it runs").current = task;
    step_task(task);
    if let Some(events) = running_loop() {
        events.current = std::ptr::null_mut();
    }
    py_task_release(task);
}

#[no_mangle]
pub unsafe extern "C" fn py_async_run(coroutine: *mut PyGenerator, line: i64) -> u64 {
    let shared = &mut *ASYNC.0.get();
    if shared.running.is_some() {
        return raise(line, "RuntimeError: asyncio.run() cannot be called from a running event loop");
    }
    shared.running = Some(EventLoop {
        ready: Default::default(),
        timers: Default::default(),
        made: 0,
        current: std::ptr::null_mut(),
        tasks: Vec::new(),
        fatal: std::ptr::null_mut(),
        pause: new_task(Work::Pause, KIND_NONE),
    });
    let events = || running_loop().expect("it was made above");
    let main = py_async_start(coroutine, line);
    let mut is_stuck = false;
    while !is_done(main) && events().fatal.is_null() {
        if !run_round() {
            // Every task waits for another one.
            is_stuck = true;
            break;
        }
    }
    if is_done(main) && events().fatal.is_null() {
        // CPython learns this in another round.
        run_round_of_rest();
    }
    let fatal = std::mem::replace(&mut events().fatal, std::ptr::null_mut());
    // As in CPython, the others can do something before they end.
    while !is_stuck && events().fatal.is_null() && !events().tasks.is_empty() {
        let left: Vec<*mut PyTask> = events().tasks.iter().map(|task| retain_task(*task)).collect();
        for task in &left {
            let error = cancelled_error();
            py_async_cancel(*task, error, 0);
            py_object_release(error);
        }
        while left.iter().any(|task| !is_done(*task)) && events().fatal.is_null() && run_round() {}
        // Those that still are not done wait for something that never comes.
        let is_over = left.iter().any(|task| !is_done(*task));
        left.into_iter().for_each(|task| py_task_release(task));
        if is_over {
            break;
        }
    }
    close_loop();
    let result = if !fatal.is_null() {
        if is_done(main) {
            (*main).retrieved = true;
        }
        py_raise(fatal, line);
        0
    } else if is_done(main) {
        py_task_result(main, line)
    } else {
        abandon(main);
        if is_stuck { raise(line, "RuntimeError: all tasks are waiting for each other") } else { 0 }
    };
    py_task_release(main);
    result
}

/// What was ready when the main task ended still happens.
unsafe fn run_round_of_rest() {
    if !running_loop().expect("it runs").ready.is_empty() {
        run_round();
    }
}

/// Whatever has not ended by now never will. Closing it can run code that tries to start
/// more, which fails without an event loop.
unsafe fn close_loop() {
    let left = (*ASYNC.0.get()).running.take().expect("only taken here");
    py_object_release(left.fatal);
    py_task_release(left.pause);
    let tasks: Vec<*mut PyTask> = left.tasks.iter().map(|task| retain_task(*task)).collect();
    tasks.iter().for_each(|task| (**task).place = usize::MAX);
    for event in left.ready {
        match event {
            Event::Step(task) | Event::Awake(task) => {
                abandon(task);
                py_task_release(task);
            }
            Event::Gathered(gather, task) => {
                abandon(gather);
                py_task_release(task);
                py_task_release(gather);
            }
        }
    }
    for timer in left.timers {
        abandon(timer.task);
        py_task_release(timer.task);
    }
    for task in tasks {
        abandon(task);
        py_task_release(task);
    }
}

// ---- Asynchronous generators ----

/// The values of `is_coroutine` for asynchronous generators. The second one is for those
/// that somebody waits for.
const IS_ASYNC: u64 = 2;
const IS_BUSY: u64 = 3;

/// Begins to wait for a generator. Fails if somebody else does.
unsafe fn enter_async(this: *mut PyGenerator, what: &str, line: i64) -> bool {
    if (*this).is_coroutine == IS_BUSY {
        return raise::<u8>(line, &format!("RuntimeError: {what}: asynchronous generator is already running")) != 0;
    }
    enter_generator(this, line)
}

/// Runs the body, with what is pending, until it yields, waits or ends.
unsafe fn advance_async(this: *mut PyGenerator) -> i64 {
    let more = resume(this);
    let state = match (more, (*this).has_value != 0) {
        (false, _) => 0,
        (true, true) => 1,
        (true, false) => 2,
    };
    (*this).is_coroutine = if state == 2 { IS_BUSY } else { IS_ASYNC };
    if state == 0 {
        drop_values(this);
    }
    state
}

#[no_mangle]
pub unsafe extern "C" fn py_async_next(this: *mut PyGenerator, line: i64) -> i64 {
    if !enter_async(this, "anext()", line) || (*this).state == FINISHED {
        return 0;
    }
    advance_async(this)
}

#[no_mangle]
pub unsafe extern "C" fn py_async_resume(this: *mut PyGenerator, _line: i64) -> i64 {
    if (*this).state == FINISHED {
        return 0;
    }
    advance_async(this)
}

/// Takes ownership of the value.
#[no_mangle]
pub unsafe extern "C" fn py_async_send(this: *mut PyGenerator, value: u64, line: i64) -> i64 {
    let ready = enter_async(this, "asend()", line);
    if ready && (*this).state > 0 {
        ((*this).sent, (*this).has_sent) = (value, 1);
        return advance_async(this);
    }
    let is_none = resolve((*this).sent_kind, value).0 == KIND_NONE;
    release_values((*this).sent_kind, [&value]);
    if !ready || (*this).state == FINISHED {
        return 0;
    }
    if !is_none {
        return raise(line, "TypeError: can't send non-None value to a just-started async generator");
    }
    advance_async(this)
}

/// Takes ownership of the exception.
#[no_mangle]
pub unsafe extern "C" fn py_async_throw(this: *mut PyGenerator, exception: *mut PyObject, line: i64) -> i64 {
    if !enter_async(this, "athrow()", line) || (*this).state == FINISHED {
        py_object_release(exception);
        return 0;
    }
    py_raise(exception, line);
    advance_async(this)
}

#[no_mangle]
pub unsafe extern "C" fn py_async_close(this: *mut PyGenerator, line: i64) -> i64 {
    if !enter_async(this, "aclose()", line) || (*this).state == FINISHED {
        return 0;
    }
    if (*this).state == 0 {
        // The body did not begin, and never will.
        py_generator_close(this, line);
        return 0;
    }
    raise::<()>(0, "GeneratorExit");
    py_async_resume_close(this, line)
}

#[no_mangle]
pub unsafe extern "C" fn py_async_resume_close(this: *mut PyGenerator, line: i64) -> i64 {
    let state = py_async_resume(this, line);
    if state == 1 {
        drop_values(this);
        return raise(line, "RuntimeError: async generator ignored GeneratorExit");
    }
    if state == 0 && !py_raised.is_null() {
        let class = (*py_raised).class;
        if class == find_class("GeneratorExit") || class == find_class("StopAsyncIteration") {
            py_object_release(py_take_raised());
        }
    }
    state
}

#[no_mangle]
pub extern "C" fn py_async_ended(line: i64) {
    raise::<()>(line, "StopAsyncIteration");
}

/// Lets the event loop close an asynchronous generator that nobody uses any more, as its
/// body may have to wait for that. Returns whether that is possible.
unsafe fn close_later(this: *mut PyGenerator) -> bool {
    let Some(events) = running_loop() else { return false };
    if (*this).is_coroutine < IS_ASYNC || (*this).state <= 0 {
        return false;
    }
    (*this).refs = 1;
    let task = py_async_hidden(this);
    // Only the task owns it now.
    (*this).refs = 1;
    (*task).result_kind = KIND_NONE;
    events.ready.push_back(Event::Step(task));
    true
}
