# The event loop itself, tasks, futures and `gather` are in src/runtime/tasks.rs, and
# functions with `__async_` in front of their names reach them. Hidden tasks are calls
# that the event loop makes, such as callbacks.

import heapq as _heapq
from collections import deque as _deque
from time import monotonic as _monotonic



FIRST_COMPLETED = "FIRST_COMPLETED"
FIRST_EXCEPTION = "FIRST_EXCEPTION"
ALL_COMPLETED = "ALL_COMPLETED"


class CancelledError(BaseException):
    pass


class InvalidStateError(Exception):
    pass


class BrokenBarrierError(RuntimeError):
    pass


class QueueEmpty(Exception):
    pass


class QueueFull(Exception):
    pass


class QueueShutDown(Exception):
    pass


# ---- Tasks and futures ----


def run(main, *, debug=None):
    return __async_run(main)


async def sleep(delay, result=None):
    if delay <= 0:
        await __async_pause()
    else:
        await __async_timer(delay)
    return result


# `await sleep(delay)`, which needs no coroutine
def _sleep(delay):
    if delay <= 0:
        return __async_pause()
    return __async_timer(delay)


def create_task(coro, *, name=None, context=None):
    task = __async_start(coro)
    if name is not None:
        __async_set_name(task, str(name))
    return task


def ensure_future(coro_or_future, *, loop=None):
    return __async_ensure(coro_or_future)


def gather(*coros_or_futures):
    return __async_gather(coros_or_futures)


# For `a, b = await gather(...)`, where each result keeps its type
def _gather_tuple(*coros_or_futures):
    return __async_gather_tuple(coros_or_futures)


def _gather_all(*coros_or_futures, return_exceptions):
    return __async_gather_all(coros_or_futures, bool(return_exceptions))


def _gather_all_tuple(*coros_or_futures, return_exceptions):
    return __async_gather_all_tuple(coros_or_futures, bool(return_exceptions))


def current_task(loop=None):
    return __async_current()


def all_tasks(loop=None):
    return {__async_task(at) for at in range(__async_count())}


def _task_done(task):
    return __async_state(task) != 0


def _task_cancelled(task):
    return __async_state(task) == 2


def _task_cancel(task, msg=None):
    return __async_cancel(task, CancelledError() if msg is None else CancelledError(msg))


def _task_result(task):
    if __async_state(task) == 0:
        raise InvalidStateError("Result is not set.")
    return __async_result(task)


def _task_exception(task):
    state = __async_state(task)
    if state == 0:
        raise InvalidStateError("Exception is not set.")
    error = __async_error(task)
    if state == 2 and error is not None:
        raise error
    return error


def _task_set_result(task, result):
    if __async_state(task) != 0:
        raise InvalidStateError("invalid state")
    __async_finish(task, result)


def _task_set_exception(task, exception):
    if __async_state(task) != 0:
        raise InvalidStateError("invalid state")
    if isinstance(exception, StopIteration):
        raise TypeError("StopIteration interacts badly with generators and cannot be raised into a Future")
    __async_fail(task, exception)


def _task_get_name(task):
    return __async_name(task)


def _task_set_name(task, value):
    __async_set_name(task, str(value))


def _task_cancelling(task):
    return __async_cancels(task, 0)


def _task_uncancel(task):
    return __async_cancels(task, -1)


async def _call(callback, args):
    callback(*args)


def _task_add_done_callback(task, fn, *, context=None):
    __async_attach(task, __async_hidden(_call(fn, (task,))))


async def _copy(inner, outer):
    if __async_state(outer) != 0:
        __async_error(inner)
        return
    error = __async_error(inner)
    if __async_state(inner) == 2:
        __async_cancel(outer, error)
    elif error is not None:
        __async_fail(outer, error)
    else:
        __async_finish(outer, __async_result(inner))


def shield(arg):
    inner = __async_ensure(arg)
    outer = __async_future()
    __async_attach(inner, __async_hidden(_copy(inner, outer)))
    return outer


# ---- Waiting ----


class _Countdown:
    def __init__(self, left, first, failure):
        self.left = left
        self.first = first
        self.failure = failure
        self.waiter = __async_waiter()

    def finish(self):
        if __async_state(self.waiter) == 0:
            __async_wake(self.waiter)

    async def count(self, task):
        self.left -= 1
        failed = self.failure and __async_state(task) == 1 and __async_error(task) is not None
        if self.left <= 0 or self.first or failed:
            self.finish()

    async def end(self):
        self.finish()


async def wait(fs, *, timeout=None, return_when=ALL_COMPLETED):
    tasks = set(fs)
    if not tasks:
        raise ValueError("Set of Tasks/Futures is empty.")
    if return_when not in (FIRST_COMPLETED, FIRST_EXCEPTION, ALL_COMPLETED):
        raise ValueError(f"Invalid return_when value: {return_when}")
    left = 0
    ready = False
    for task in tasks:
        if __async_state(task) == 0:
            left += 1
        elif return_when == FIRST_COMPLETED or return_when == FIRST_EXCEPTION and __async_state(task) == 1 and __async_error(task) is not None:
            ready = True
    if left and not ready:
        countdown = _Countdown(left, return_when == FIRST_COMPLETED, return_when == FIRST_EXCEPTION)
        calls = []
        for task in tasks:
            if __async_state(task) == 0:
                call = __async_hidden(countdown.count(__async_same(task)))
                __async_attach(task, call)
                calls.append((__async_same(task), call))
        timer = None
        if timeout is not None:
            timer = __async_hidden(countdown.end())
            __async_later(max(timeout, 0), timer)
        try:
            await countdown.waiter
        finally:
            if timer is not None:
                __async_cancel(timer, CancelledError())
            for task, call in calls:
                __async_detach(task, call)
    done = set()
    pending = set()
    for task in tasks:
        if __async_state(task) == 0:
            pending.add(task)
        else:
            done.add(task)
    return done, pending


class _Completed:
    def __init__(self, tasks, timeout):
        self._tasks = tasks
        self._done: list[int] = []
        self._given = 0
        self._waiters = [__async_waiter()]
        self._waiters.clear()
        self._late = False
        self._timer = None
        for at, task in enumerate(tasks):
            __async_attach(task, __async_hidden(self._note(at)))
        if timeout is not None:
            timer = __async_hidden(self._end())
            self._timer = timer
            __async_later(max(timeout, 0), timer)

    def _wake(self):
        while self._waiters:
            waiter = self._waiters.pop(0)
            if __async_state(waiter) == 0:
                __async_wake(waiter)
                break

    async def _note(self, at):
        if self._late:
            return
        self._done.append(at)
        timer = self._timer
        if timer is not None and len(self._done) + self._given == len(self._tasks):
            __async_cancel(timer, CancelledError())
        self._wake()

    async def _end(self):
        self._late = True
        self._done.clear()
        while self._waiters:
            self._wake()

    async def _take(self):
        while not self._done:
            if self._late:
                raise TimeoutError
            waiter = __async_waiter()
            self._waiters.append(waiter)
            await waiter
        self._given += 1
        return self._tasks[self._done.pop(0)]

    async def _next_result(self):
        task = await self._take()
        return await task

    def __iter__(self):
        for _ in range(len(self._tasks)):
            yield self._next_result()

    async def __aiter__(self):
        for _ in range(len(self._tasks)):
            yield await self._take()


def as_completed(fs, *, timeout=None):
    tasks = [__async_ensure(f) for f in fs]
    return _Completed(tasks, timeout)


# ---- Timeouts ----


class Timeout:
    def __init__(self, when):
        self._when = when
        self._state = "created"
        self._task = None
        self._timer = None
        self._cancels = 0

    def when(self):
        return self._when

    def expired(self):
        return self._state == "expiring" or self._state == "expired"

    def reschedule(self, when):
        if self._state != "active":
            if self._state == "created":
                raise RuntimeError("Timeout has not been entered")
            raise RuntimeError(f"Cannot change state of {self._state} Timeout")
        self._when = when
        self._stop()
        if when is not None:
            timer = __async_hidden(self._expire())
            self._timer = timer
            left = when - _monotonic()
            __async_later(left if left > 0 else -1.0, timer)

    def _stop(self):
        timer = self._timer
        if timer is not None:
            __async_cancel(timer, CancelledError())
            self._timer = None

    async def _expire(self):
        self._timer = None
        task = self._task
        if task is not None:
            self._state = "expiring"
            __async_cancel(task, CancelledError())

    async def __aenter__(self):
        if self._state != "created":
            raise RuntimeError("Timeout has already been entered")
        task = __async_current()
        if task is None:
            raise RuntimeError("Timeout should be used inside a task")
        self._state = "active"
        self._task = task
        self._cancels = __async_cancels(task, 0)
        self.reschedule(self._when)
        return self

    async def __aexit__(self, kind, error, trace):
        self._stop()
        task = self._task
        self._task = None
        if self._state == "expiring":
            self._state = "expired"
            if task is not None and __async_cancels(task, -1) <= self._cancels and isinstance(error, CancelledError):
                raise TimeoutError from error
        elif self._state == "active":
            self._state = "finished"


def timeout(delay):
    return Timeout(None if delay is None else _monotonic() + delay)


def timeout_at(when):
    return Timeout(None if when is None else float(when))


async def wait_for(fut, timeout):
    if timeout is not None and timeout <= 0:
        task = __async_ensure(fut)
        if __async_state(task) == 0:
            __async_cancel(task, CancelledError())
            await _ended(task)
            if __async_state(task) == 2:
                raise TimeoutError from __async_error(task)
        return __async_result(task)
    async with Timeout(None if timeout is None else _monotonic() + timeout):
        return await fut


# Waits without raising what the task raises
async def _ended(task):
    countdown = _Countdown(1, False, False)
    __async_attach(task, __async_hidden(countdown.count(__async_same(task))))
    await countdown.waiter


# ---- Synchronization ----


class _Waiters:
    def __init__(self):
        self._waiters = [__async_waiter()]
        self._waiters.clear()

    async def _wait(self):
        waiter = __async_waiter()
        self._waiters.append(waiter)
        try:
            await waiter
        finally:
            self._waiters.remove(waiter)


class Event(_Waiters):
    def __init__(self):
        super().__init__()
        self._value = False

    def is_set(self):
        return self._value

    def set(self):
        if not self._value:
            self._value = True
            for waiter in self._waiters:
                if __async_state(waiter) == 0:
                    __async_wake(waiter)

    def clear(self):
        self._value = False

    async def wait(self):
        if not self._value:
            await self._wait()
        return True


class Lock(_Waiters):
    def __init__(self):
        super().__init__()
        self._locked = False

    def locked(self):
        return self._locked

    async def acquire(self):
        if self._locked or any([__async_state(waiter) != 2 for waiter in self._waiters]):
            try:
                await self._wait()
            except CancelledError:
                # It may have been this one's turn.
                if not self._locked:
                    self._wake_first()
                raise
        self._locked = True
        return True

    def release(self):
        if not self._locked:
            raise RuntimeError("Lock is not acquired.")
        self._locked = False
        self._wake_first()

    def _wake_first(self):
        if self._waiters and __async_state(self._waiters[0]) == 0:
            __async_wake(self._waiters[0])

    async def __aenter__(self):
        await self.acquire()

    async def __aexit__(self, kind, error, trace):
        self.release()


class Condition(_Waiters):
    def __init__(self, lock=None):
        super().__init__()
        self._lock = Lock() if lock is None else lock

    def locked(self):
        return self._lock.locked()

    async def acquire(self):
        return await self._lock.acquire()

    def release(self):
        self._lock.release()

    async def wait(self):
        if not self._lock.locked():
            raise RuntimeError("cannot wait on un-acquired lock")
        self._lock.release()
        try:
            try:
                await self._wait()
            finally:
                cancelled = None
                while True:
                    try:
                        await self._lock.acquire()
                        break
                    except CancelledError as error:
                        cancelled = error
                if cancelled is not None:
                    raise cancelled
        except BaseException:
            # Another one gets the notification that this one may have had.
            self._notify(1)
            raise
        return True

    async def wait_for(self, predicate):
        result = predicate()
        while not result:
            await self.wait()
            result = predicate()
        return result

    def notify(self, n=1):
        if not self._lock.locked():
            raise RuntimeError("cannot notify on un-acquired lock")
        self._notify(n)

    def _notify(self, n):
        for waiter in self._waiters:
            if n <= 0:
                break
            if __async_state(waiter) == 0:
                n -= 1
                __async_wake(waiter)

    def notify_all(self):
        self.notify(len(self._waiters))

    async def __aenter__(self):
        await self._lock.acquire()

    async def __aexit__(self, kind, error, trace):
        self._lock.release()


class Semaphore(_Waiters):
    def __init__(self, value=1):
        if value < 0:
            raise ValueError("Semaphore initial value must be >= 0")
        super().__init__()
        self._value = value

    def locked(self):
        return self._value == 0 or any([__async_state(waiter) != 2 for waiter in self._waiters])

    async def acquire(self):
        if not self.locked():
            self._value -= 1
            return True
        waiter = __async_waiter()
        self._waiters.append(waiter)
        try:
            try:
                await waiter
            finally:
                self._waiters.remove(waiter)
        except CancelledError:
            if __async_state(waiter) == 1:
                # It was this one's turn, which goes to the next one.
                self._value += 1
            raise
        finally:
            while self._value > 0 and self._wake_next():
                pass
        return True

    def release(self):
        self._value += 1
        self._wake_next()

    def _wake_next(self):
        for waiter in self._waiters:
            if __async_state(waiter) == 0:
                self._value -= 1
                __async_wake(waiter)
                return True
        return False

    async def __aenter__(self):
        await self.acquire()

    async def __aexit__(self, kind, error, trace):
        self.release()


class BoundedSemaphore(Semaphore):
    def __init__(self, value=1):
        super().__init__(value)
        self._bound = value

    def release(self):
        if self._value >= self._bound:
            raise ValueError("BoundedSemaphore released too many times")
        super().release()


class Barrier:
    def __init__(self, parties):
        if parties < 1:
            raise ValueError("parties must be >= 1")
        self._condition = Condition()
        self._parties = parties
        self._count = 0
        self._state = "filling"

    @property
    def parties(self):
        return self._parties

    @property
    def n_waiting(self):
        return self._count if self._state == "filling" else 0

    @property
    def broken(self):
        return self._state == "broken"

    async def wait(self):
        async with self._condition:
            while self._state == "draining" or self._state == "resetting":
                await self._condition.wait()
            if self._state == "broken":
                raise BrokenBarrierError("Barrier aborted")
            index = self._count
            self._count += 1
            try:
                if index + 1 == self._parties:
                    self._state = "draining"
                    self._condition.notify_all()
                else:
                    while self._state == "filling":
                        await self._condition.wait()
                    if self._state == "broken" or self._state == "resetting":
                        raise BrokenBarrierError("Abort or reset of barrier")
                return index
            finally:
                self._count -= 1
                if self._count == 0 and (self._state == "draining" or self._state == "resetting"):
                    self._state = "filling"
                    self._condition.notify_all()

    async def reset(self):
        async with self._condition:
            if self._count > 0:
                self._state = "resetting"
            else:
                self._state = "filling"
            self._condition.notify_all()

    async def abort(self):
        async with self._condition:
            self._state = "broken"
            self._condition.notify_all()

    async def __aenter__(self):
        return await self.wait()

    async def __aexit__(self, kind, error, trace):
        pass


# ---- Queues ----


def _wake_next(waiters):
    while waiters:
        waiter = waiters.pop(0)
        if __async_state(waiter) == 0:
            __async_wake(waiter)
            break


class Queue:
    def __init__(self, maxsize=0):
        self._maxsize = maxsize
        self._queue = _deque()
        self._start()

    def _start(self):
        self._getters = [__async_waiter()]
        self._getters.clear()
        self._putters = [__async_waiter()]
        self._putters.clear()
        self._unfinished = 0
        self._finished = Event()
        self._finished.set()
        self._is_shutdown = False

    def _put(self, item):
        self._queue.append(item)

    def _get(self):
        return self._queue.popleft()

    @property
    def maxsize(self):
        return self._maxsize

    def qsize(self):
        return len(self._queue)

    def empty(self):
        return not len(self._queue)

    def full(self):
        return 0 < self._maxsize <= len(self._queue)

    async def put(self, item):
        while self.full():
            if self._is_shutdown:
                raise QueueShutDown
            waiter = __async_waiter()
            self._putters.append(waiter)
            try:
                await waiter
            except BaseException:
                if waiter in self._putters:
                    self._putters.remove(waiter)
                if not self.full() and __async_state(waiter) == 1:
                    _wake_next(self._putters)
                raise
        self.put_nowait(item)

    def put_nowait(self, item):
        if self._is_shutdown:
            raise QueueShutDown
        if self.full():
            raise QueueFull
        self._put(item)
        self._unfinished += 1
        self._finished.clear()
        _wake_next(self._getters)

    async def get(self):
        while not len(self._queue):
            if self._is_shutdown:
                raise QueueShutDown
            waiter = __async_waiter()
            self._getters.append(waiter)
            try:
                await waiter
            except BaseException:
                if waiter in self._getters:
                    self._getters.remove(waiter)
                if len(self._queue) and __async_state(waiter) == 1:
                    _wake_next(self._getters)
                raise
        return self.get_nowait()

    def get_nowait(self):
        if not len(self._queue):
            if self._is_shutdown:
                raise QueueShutDown
            raise QueueEmpty
        item = self._get()
        _wake_next(self._putters)
        return item

    def task_done(self):
        if self._unfinished <= 0:
            raise ValueError("task_done() called too many times")
        self._unfinished -= 1
        if self._unfinished == 0:
            self._finished.set()

    async def join(self):
        if self._unfinished > 0:
            await self._finished.wait()

    def shutdown(self, immediate=False):
        self._is_shutdown = True
        if immediate:
            while len(self._queue):
                self._get()
                if self._unfinished > 0:
                    self._unfinished -= 1
            if self._unfinished == 0:
                self._finished.set()
        while self._getters:
            _wake_next(self._getters)
        while self._putters:
            _wake_next(self._putters)


class LifoQueue(Queue):
    def _get(self):
        return self._queue.pop()


class PriorityQueue(Queue):
    def __init__(self, maxsize=0):
        self._maxsize = maxsize
        self._queue = []
        self._start()

    def _put(self, item):
        _heapq.heappush(self._queue, item)

    def _get(self):
        return _heapq.heappop(self._queue)


# ---- Task groups ----


class TaskGroup:
    def __init__(self):
        self._entered = False
        self._exiting = False
        self._aborting = False
        self._parent = None
        self._cancelled_parent = False
        self._tasks = [__async_waiter()]
        self._tasks.clear()
        self._errors: list[BaseException] = []
        self._fatal = None
        self._done = None

    async def __aenter__(self):
        if self._entered:
            raise RuntimeError("TaskGroup has already been entered")
        self._entered = True
        self._parent = __async_current()
        if self._parent is None:
            raise RuntimeError("TaskGroup cannot determine the parent task")
        return self

    def create_task(self, coro, *, name=None, context=None):
        if not self._entered:
            raise RuntimeError("TaskGroup has not been entered")
        if self._exiting and not self._tasks:
            raise RuntimeError("TaskGroup is finished")
        if self._aborting:
            raise RuntimeError("TaskGroup is shutting down")
        task = create_task(coro, name=name)
        plain = __async_same(task)
        self._tasks.append(plain)
        __async_attach(task, __async_hidden(self._on_done(plain)))
        return task

    def _abort(self):
        self._aborting = True
        for task in self._tasks:
            if __async_state(task) == 0:
                __async_cancel(task, CancelledError())

    async def _on_done(self, task):
        self._tasks.remove(task)
        done = self._done
        if done is not None and not self._tasks and __async_state(done) == 0:
            __async_wake(done)
        if __async_state(task) == 2:
            return
        error = __async_error(task)
        if error is None:
            return
        self._errors.append(error)
        if self._fatal is None and isinstance(error, (SystemExit, KeyboardInterrupt)):
            self._fatal = error
        parent = self._parent
        if not self._aborting and not self._cancelled_parent and parent is not None:
            self._abort()
            self._cancelled_parent = True
            __async_cancel(parent, CancelledError())

    async def __aexit__(self, kind, error, trace):
        self._exiting = True
        cancelled = error if isinstance(error, CancelledError) else None
        parent = self._parent
        if error is not None and not self._aborting:
            self._abort()
        while self._tasks:
            done = __async_waiter()
            self._done = done
            try:
                await done
            except CancelledError as new:
                if not self._aborting:
                    # This comes from outside, not from one of the tasks.
                    cancelled = new
                    self._abort()
            self._done = None
        self._parent = None
        if self._fatal is not None:
            raise self._fatal
        if self._cancelled_parent and parent is not None and __async_cancels(parent, -1) == 0:
            cancelled = None
        if cancelled is not None and not self._errors:
            raise cancelled
        if error is not None and not isinstance(error, CancelledError):
            self._errors.append(error)
        if self._errors:
            if parent is not None and __async_cancels(parent, 0) > 0:
                # Somebody else wants it to end too.
                __async_cancels(parent, -1)
                __async_cancel(parent, CancelledError())
            errors = self._errors
            self._errors = []
            raise BaseExceptionGroup("unhandled errors in a TaskGroup", errors) from None


# ---- The loop as an object ----


class Handle:
    def __init__(self, call, when):
        self._task = call
        self._when = when

    def cancel(self):
        __async_cancel(self._task, CancelledError())

    def cancelled(self):
        return __async_state(self._task) == 2

    def when(self):
        return self._when


class AbstractEventLoop:
    def time(self):
        return _monotonic()

    def is_running(self):
        return __async_is_running()

    def create_task(self, coro, *, name=None, context=None):
        return create_task(coro, name=name)

    def create_future(self):
        return __async_future()

    def call_soon(self, callback, *args, context=None):
        call = __async_hidden(_call(callback, args))
        __async_later(-1.0, call)
        return Handle(call, 0.0)

    def call_later(self, delay, callback, *args, context=None):
        return self.call_at(_monotonic() + delay, callback, *args)

    def call_at(self, when, callback, *args, context=None):
        call = __async_hidden(_call(callback, args))
        __async_later(max(when - _monotonic(), 0.0), call)
        return Handle(call, when)


_LOOP = AbstractEventLoop()


def get_running_loop():
    if not __async_is_running():
        raise RuntimeError("no running event loop")
    return _LOOP


def get_event_loop():
    if not __async_is_running():
        raise RuntimeError("There is no current event loop in thread 'MainThread'.")
    return _LOOP
