class _Suppress:
    def __init__(self, matches):
        self._matches = matches

    def __enter__(self):
        return None

    def __exit__(self, kind, error, trace):
        return error is not None and self._matches(error)


def suppress(*exceptions):
    # A function, so that it is compiled for the classes of each call.
    return _Suppress(lambda error: isinstance(error, exceptions))


class nullcontext:
    def __init__(self, enter_result=None):
        self.enter_result = enter_result

    def __enter__(self):
        return self.enter_result

    def __exit__(self, kind, error, trace):
        return None


class closing:
    def __init__(self, thing):
        self.thing = thing

    def __enter__(self):
        return self.thing

    def __exit__(self, kind, error, trace):
        self.thing.close()


class _Manager:
    def __init__(self, steps):
        self._steps = steps

    def __enter__(self):
        for value in self._steps:
            return value
        raise RuntimeError("generator didn't yield")

    def __exit__(self, kind, error, trace):
        if error is None:
            for _ in self._steps:
                raise RuntimeError("generator didn't stop")
            return False
        try:
            self._steps.throw(error)
        except StopIteration:
            return True
        except RuntimeError as changed:
            # A generator turns a StopIteration into this error.
            if isinstance(error, StopIteration) and str(changed) == "generator raised StopIteration":
                return False
            raise
        raise RuntimeError("generator didn't stop after throw()")


def contextmanager(func):
    def helper(*args, **kwds):
        return _Manager(func(*args, **kwds))

    return helper


class _AsyncManager:
    def __init__(self, steps):
        self._steps = steps

    async def __aenter__(self):
        async for value in self._steps:
            return value
        raise RuntimeError("generator didn't yield")

    async def __aexit__(self, kind, error, trace):
        if error is None:
            async for _ in self._steps:
                raise RuntimeError("generator didn't stop")
            return False
        try:
            await self._steps.athrow(error)
        except StopAsyncIteration:
            return True
        except RuntimeError as changed:
            # A generator turns these into such an error.
            if isinstance(error, (StopIteration, StopAsyncIteration)) and str(changed).startswith("async generator raised Stop"):
                return False
            raise
        raise RuntimeError("generator didn't stop after athrow()")


def asynccontextmanager(func):
    def helper(*args, **kwds):
        return _AsyncManager(func(*args, **kwds))

    return helper


class aclosing:
    def __init__(self, thing):
        self.thing = thing

    async def __aenter__(self):
        return self.thing

    async def __aexit__(self, kind, error, trace):
        await self.thing.aclose()


class AbstractAsyncContextManager:
    async def __aenter__(self):
        return self

    async def __aexit__(self, kind, error, trace):
        return None


class AbstractContextManager:
    def __enter__(self):
        return self

    def __exit__(self, kind, error, trace):
        return None


class ContextDecorator:
    def __call__(self, func):
        def inner(*args, **kwds):
            with self:
                return func(*args, **kwds)

        return inner


# The target has the number of a file, see `io`.
class redirect_stdout:
    def __init__(self, new_target):
        self._target = new_target
        self._before: list[int] = []

    def __enter__(self):
        self._before.append(__file_redirect(1, self._target._handle))
        return self._target

    def __exit__(self, kind, error, trace):
        __file_redirect(1, self._before.pop())


class redirect_stderr:
    def __init__(self, new_target):
        self._target = new_target
        self._before: list[int] = []

    def __enter__(self):
        self._before.append(__file_redirect(2, self._target._handle))
        return self._target

    def __exit__(self, kind, error, trace):
        __file_redirect(2, self._before.pop())


class chdir:
    def __init__(self, path):
        self.path = path
        self._before: list[str] = []

    def __enter__(self):
        self._before.append(__os_folder())
        __os_enter(__os_path(self.path))

    def __exit__(self, kind, error, trace):
        __os_enter(self._before.pop())


class ExitStack:
    def __init__(self):
        self._exits = [lambda error: False]
        self._exits.clear()

    def __enter__(self):
        return self

    def __exit__(self, kind, error, trace):
        current = error
        swallowed = False
        while self._exits:
            step = self._exits.pop()
            try:
                if step(current) and current is not None:
                    swallowed = True
                    current = None
            except BaseException as new:
                swallowed = False
                current = new
        if current is not None and current is not error:
            raise current
        return swallowed

    def enter_context(self, cm):
        result = cm.__enter__()
        self._exits.append(lambda error: bool(cm.__exit__(None if error is None else type(error), error, None)))
        return result

    def push(self, exit):
        self._exits.append(lambda error: bool(exit.__exit__(None if error is None else type(error), error, None)))
        return exit

    def callback(self, callback, /, *args, **kwds):
        self._exits.append(lambda error: _done(callback(*args, **kwds)))
        return callback

    def pop_all(self):
        new = ExitStack()
        new._exits = self._exits
        self._exits = [lambda error: False]
        self._exits.clear()
        return new

    def close(self):
        self.__exit__(None, None, None)


def _done(value):
    return False
