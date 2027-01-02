# The class that __exit__ gets, StopIteration with several arguments, and errors for
# lists and strings that are too large.
class Ignore:
    def __init__(self, *kinds):
        self.kinds = kinds

    def __enter__(self):
        return self

    def __exit__(self, kind, error, trace):
        return kind is not None and issubclass(kind, self.kinds)


class Show:
    def __enter__(self):
        return self

    def __exit__(self, kind, error, trace):
        print(kind is ValueError, kind == KeyError, kind is None, kind.__name__ if kind else "-", kind)
        return kind in (ValueError, KeyError)


class Inner:
    def __init__(self, manager):
        self.manager = manager

    def __enter__(self):
        return self.manager.__enter__()

    def __exit__(self, kind, error, trace):
        return self.manager.__exit__(kind, error, trace)


class Own(KeyError):
    pass


with Ignore(KeyError, IndexError):
    raise Own("x")
with Ignore(LookupError):
    [1][5]
with Ignore(ValueError):
    pass
try:
    with Ignore(ValueError):
        raise Own("passes")
except KeyError as e:
    print("outside", e)
with Show():
    raise ValueError("a")
with Show():
    pass
try:
    with Show():
        raise Own(1)
except Own as e:
    print("outside", e)
with Inner(Show()):
    raise KeyError(2)
with Inner(Ignore(Exception)):
    raise Own(3)

for error in (StopIteration(), StopIteration(1), StopIteration(2, "two")):
    try:
        raise error
    except StopIteration as e:
        print(e.value, e.args)


def is_any(value, *kinds):
    return isinstance(value, kinds), issubclass(type(value), kinds)


print(is_any(1, int, str), is_any(True, int), is_any("a", int), is_any(1.5), is_any(KeyError(1), ValueError, LookupError))
print([manager.kinds == () or isinstance(KeyError(1), manager.kinds) for manager in (Ignore(ValueError), Ignore(OSError, KeyError))])

count = 1 << 62
text = "ab"
for i in range(2):
    try:
        text = text * count
    except OverflowError:
        print("text too long")
    try:
        numbers = [0, i] * (count >> i)
    except MemoryError as e:
        print("list too long", e.args)
print(text, "ab" * 0, [1, "a"] * 2, [text] * 3)
