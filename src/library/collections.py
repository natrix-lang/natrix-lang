# Containers. A deque consists of two lists, so that both ends can grow and
# shrink quickly. The others keep their items in a dict.


class deque:
    def __init__(self, iterable=None, maxlen=None):
        # -1 if there is no limit.
        if maxlen is None:
            self._limit = -1
        else:
            if maxlen < 0:
                raise ValueError("maxlen must be non-negative")
            self._limit = maxlen
        # What is in front is stored in reverse order.
        self._front = []
        self._back = []
        self._changes = 0
        if iterable is not None:
            self.extend(iterable)

    def append(self, x, /):
        self._back.append(x)
        self._changes += 1
        if -1 < self._limit < len(self):
            self.popleft()

    def appendleft(self, x, /):
        self._front.append(x)
        self._changes += 1
        if -1 < self._limit < len(self):
            self.pop()

    def extend(self, iterable, /):
        if isinstance(iterable, deque):
            # It can be the same one.
            for x in list(iterable):
                self.append(x)
        else:
            for x in iterable:
                self.append(x)

    def extendleft(self, iterable, /):
        if isinstance(iterable, deque):
            # It can be the same one.
            for x in list(iterable):
                self.appendleft(x)
        else:
            for x in iterable:
                self.appendleft(x)

    def pop(self):
        if not self._back:
            if not self._front:
                raise IndexError("pop from an empty deque")
            # Half of the items change sides, so that this is rare.
            half = (len(self._front) + 1) // 2
            self._back = self._front[:half]
            self._back.reverse()
            self._front = self._front[half:]
        self._changes += 1
        return self._back.pop()

    def popleft(self):
        if not self._front:
            if not self._back:
                raise IndexError("pop from an empty deque")
            half = (len(self._back) + 1) // 2
            self._front = self._back[:half]
            self._front.reverse()
            self._back = self._back[half:]
        self._changes += 1
        return self._front.pop()

    def clear(self):
        self._front.clear()
        self._back.clear()
        self._changes += 1

    @property
    def maxlen(self):
        return None if self._limit < 0 else self._limit

    def copy(self):
        new = self._empty()
        new.extend(self)
        return new

    def _empty(self):
        new = deque()
        new._limit = self._limit
        return new

    __copy__ = copy

    def count(self, x, /):
        return self._front.count(x) + self._back.count(x)

    def index(self, x, start=0, stop=None, /):
        size = len(self)
        end = size if stop is None else stop
        if start < 0:
            start = max(start + size, 0)
        if end < 0:
            end += size
        for i in range(start, min(end, size)):
            if self[i] == x:
                return i
        raise ValueError(f"{x!r} is not in deque")

    def insert(self, i, x, /):
        size = len(self)
        if -1 < self._limit <= size:
            raise IndexError("deque already at its maximum size")
        if i < 0:
            i = max(i + size, 0)
        front = len(self._front)
        if i < front:
            self._front.insert(front - i, x)
        else:
            self._back.insert(i - front, x)
        self._changes += 1

    def remove(self, x, /):
        for i, item in enumerate(self):
            if item == x:
                break
        else:
            raise ValueError(f"{x!r} is not in deque")
        del self[i]

    def reverse(self):
        self._front, self._back = self._back, self._front
        self._changes += 1

    def rotate(self, n=1, /):
        size = len(self)
        if size > 1:
            n %= size
            if 2 * n <= size:
                for _ in range(n):
                    self._front.append(self.pop())
            else:
                for _ in range(size - n):
                    self._back.append(self.popleft())
            self._changes += 1

    def _place(self, i, message):
        size = len(self)
        if i < 0:
            i += size
        if i < 0 or i >= size:
            raise IndexError(message)
        return i

    def __getitem__(self, i):
        i = self._place(i, "deque index out of range")
        front = len(self._front)
        return self._front[front - 1 - i] if i < front else self._back[i - front]

    def __setitem__(self, i, x):
        i = self._place(i, "deque index out of range")
        front = len(self._front)
        if i < front:
            self._front[front - 1 - i] = x
        else:
            self._back[i - front] = x

    def __delitem__(self, i):
        i = self._place(i, "deque index out of range")
        front = len(self._front)
        if i < front:
            del self._front[front - 1 - i]
        else:
            del self._back[i - front]
        self._changes += 1

    def __len__(self):
        return len(self._front) + len(self._back)

    def __bool__(self):
        return len(self) > 0

    def __contains__(self, x):
        return x in self._front or x in self._back

    def __iter__(self):
        changes = self._changes
        for i in range(len(self)):
            if self._changes != changes:
                raise RuntimeError("deque mutated during iteration")
            yield self[i]
        if self._changes != changes:
            raise RuntimeError("deque mutated during iteration")

    def __reversed__(self):
        changes = self._changes
        for i in range(len(self) - 1, -1, -1):
            if self._changes != changes:
                raise RuntimeError("deque mutated during iteration")
            yield self[i]

    def __add__(self, other):
        if isinstance(other, deque):
            new = self.copy()
            new.extend(other)
            return new
        else:
            raise TypeError(f'can only concatenate deque (not "{type(other).__name__}") to deque')

    def __iadd__(self, other):
        self.extend(other)
        return self

    def __mul__(self, n):
        new = self._empty()
        for _ in range(n):
            new.extend(self)
        return new

    __rmul__ = __mul__

    def __eq__(self, other):
        return isinstance(other, deque) and list(self) == list(other)

    def __lt__(self, other):
        if isinstance(other, deque):
            return list(self) < list(other)
        else:
            raise TypeError(f"'<' not supported between instances of 'collections.deque' and '{type(other).__name__}'")

    def __le__(self, other):
        if isinstance(other, deque):
            return list(self) <= list(other)
        else:
            raise TypeError(f"'<=' not supported between instances of 'collections.deque' and '{type(other).__name__}'")

    def __gt__(self, other):
        if isinstance(other, deque):
            return list(self) > list(other)
        else:
            raise TypeError(f"'>' not supported between instances of 'collections.deque' and '{type(other).__name__}'")

    def __ge__(self, other):
        if isinstance(other, deque):
            return list(self) >= list(other)
        else:
            raise TypeError(f"'>=' not supported between instances of 'collections.deque' and '{type(other).__name__}'")

    def __repr__(self):
        if self._limit < 0:
            return f"deque({list(self)!r})"
        return f"deque({list(self)!r}, maxlen={self._limit})"


class _Dict:
    # What the classes below share with `dict`. The compiler treats their objects
    # as dicts in isinstance(), dict() and the like.
    def __setitem__(self, key, value):
        self._data[key] = value

    def __delitem__(self, key):
        del self._data[key]

    def __contains__(self, key):
        return key in self._data

    def __len__(self):
        return len(self._data)

    def __bool__(self):
        return len(self._data) > 0

    def __iter__(self):
        return iter(self._data)

    def __reversed__(self):
        return reversed(list(self._data))

    def keys(self):
        return self._data.keys()

    def values(self):
        return self._data.values()

    def items(self):
        return self._data.items()

    def get(self, key, default=None, /):
        return self._data.get(key, default)

    def pop(self, key, /, *default):
        if len(default) == 0:
            return self._data.pop(key)
        else:
            return self._data.pop(key, default[0])

    def popitem(self):
        return self._data.popitem()

    def setdefault(self, key, default=None, /):
        return self._data.setdefault(key, default)

    def clear(self):
        self._data.clear()

    def update(self, other, /):
        if isinstance(other, dict):
            for key, value in other.items():
                self._data[key] = value
        else:
            for key, value in other:
                self._data[key] = value

    def __ior__(self, other):
        self.update(other)
        return self

    def __eq__(self, other):
        if isinstance(other, _Dict):
            return self._data == other._data
        elif isinstance(other, dict):
            return self._data == other
        else:
            return False


class defaultdict(_Dict):
    def __init__(self, default_factory=None, items=None, /):
        self.default_factory = default_factory
        self._data = {}
        if items is not None:
            self.update(items)

    def __getitem__(self, key):
        if key in self._data:
            return self._data[key]
        if self.default_factory is None:
            raise KeyError(key)
        else:
            value = self.default_factory()
            self._data[key] = value
            return value

    def copy(self):
        return defaultdict(self.default_factory, self._data)

    __copy__ = copy

    def __or__(self, other):
        if isinstance(other, dict):
            new = self.copy()
            new.update(other)
            return new
        else:
            raise TypeError(f"unsupported operand type(s) for |: 'collections.defaultdict' and '{type(other).__name__}'")

    def __repr__(self):
        return f"defaultdict({self.default_factory!r}, {self._data!r})"


class OrderedDict(_Dict):
    def __init__(self, items=None, /):
        self._data = {}
        if items is not None:
            self.update(items)

    def __getitem__(self, key):
        return self._data[key]

    def move_to_end(self, key, last=True):
        value = self._data.pop(key)
        if last:
            self._data[key] = value
        else:
            rest = list(self._data.items())
            self._data.clear()
            self._data[key] = value
            for other, value in rest:
                self._data[other] = value

    def popitem(self, last=True):
        if not self._data:
            raise KeyError("dictionary is empty")
        if last:
            return self._data.popitem()
        key = next(iter(self._data))
        return key, self._data.pop(key)

    def copy(self):
        return OrderedDict(self._data)

    __copy__ = copy

    def __or__(self, other):
        if isinstance(other, dict):
            new = self.copy()
            new.update(other)
            return new
        else:
            raise TypeError(f"unsupported operand type(s) for |: 'collections.OrderedDict' and '{type(other).__name__}'")

    def __eq__(self, other):
        # Between two of them, the order counts.
        if isinstance(other, OrderedDict):
            return self._data == other._data and list(self._data) == list(other._data)
        elif isinstance(other, _Dict):
            return self._data == other._data
        elif isinstance(other, dict):
            return self._data == other
        else:
            return False

    def __repr__(self):
        return f"OrderedDict({self._data!r})" if self._data else "OrderedDict()"


class Counter(_Dict):
    def __init__(self, iterable=None, /):
        self._data = {}
        if iterable is not None:
            self.update(iterable)

    def __getitem__(self, key):
        return self._data.get(key, 0)

    def __delitem__(self, key):
        if key in self._data:
            del self._data[key]

    def update(self, iterable=None, /):
        if iterable is None:
            return
        elif isinstance(iterable, dict):
            for key, count in iterable.items():
                self._data[key] = count + self._data.get(key, 0)
        else:
            data = self._data
            if isinstance(iterable, list) and __count_items(data, iterable):
                return
            for key in iterable:
                data[key] = data.get(key, 0) + 1

    def subtract(self, iterable=None, /):
        if iterable is None:
            return
        elif isinstance(iterable, dict):
            for key, count in iterable.items():
                self._data[key] = self._data.get(key, 0) - count
        else:
            for key in iterable:
                self._data[key] = self._data.get(key, 0) - 1

    def most_common(self, n=None):
        ordered = sorted(self._data.items(), key=lambda item: item[1], reverse=True)
        if n is None:
            return ordered
        else:
            return ordered[:max(n, 0)]

    def elements(self):
        for key, count in self._data.items():
            for _ in range(count):
                yield key

    def total(self):
        return sum(self._data.values())

    def copy(self):
        return Counter(self._data)

    __copy__ = copy

    def _positive(self):
        for key in [key for key, count in self._data.items() if not count > 0]:
            del self._data[key]
        return self

    def __add__(self, other):
        if isinstance(other, Counter):
            return self.copy().__iadd__(other)
        else:
            raise TypeError(f"unsupported operand type(s) for +: 'Counter' and '{type(other).__name__}'")

    def __sub__(self, other):
        if isinstance(other, Counter):
            return self.copy().__isub__(other)
        else:
            raise TypeError(f"unsupported operand type(s) for -: 'Counter' and '{type(other).__name__}'")

    def __or__(self, other):
        if isinstance(other, Counter):
            return self.copy().__ior__(other)
        else:
            raise TypeError(f"unsupported operand type(s) for |: 'Counter' and '{type(other).__name__}'")

    def __and__(self, other):
        if isinstance(other, Counter):
            return self.copy().__iand__(other)
        else:
            raise TypeError(f"unsupported operand type(s) for &: 'Counter' and '{type(other).__name__}'")

    def __iadd__(self, other):
        for key, count in list(other.items()):
            self._data[key] = self._data.get(key, 0) + count
        return self._positive()

    def __isub__(self, other):
        for key, count in list(other.items()):
            self._data[key] = self._data.get(key, 0) - count
        return self._positive()

    def __ior__(self, other):
        for key, count in list(other.items()):
            if count > self._data.get(key, 0):
                self._data[key] = count
        return self._positive()

    def __iand__(self, other):
        for key, count in list(self._data.items()):
            if other[key] < count:
                self._data[key] = other[key]
        return self._positive()

    def __pos__(self):
        return self.copy()._positive()

    def __neg__(self):
        new = Counter()
        new.subtract(self._data)
        return new._positive()

    def _within(self, other):
        for key in list(self._data) + list(other._data):
            if self[key] > other[key]:
                return False
        return True

    def __eq__(self, other):
        if isinstance(other, Counter):
            return self._within(other) and other._within(self)
        elif isinstance(other, _Dict):
            return self._data == other._data
        elif isinstance(other, dict):
            return self._data == other
        else:
            return False

    def __le__(self, other):
        if isinstance(other, Counter):
            return self._within(other)
        else:
            raise TypeError(f"'<=' not supported between instances of 'Counter' and '{type(other).__name__}'")

    def __ge__(self, other):
        if isinstance(other, Counter):
            return other._within(self)
        else:
            raise TypeError(f"'>=' not supported between instances of 'Counter' and '{type(other).__name__}'")

    def __lt__(self, other):
        if isinstance(other, Counter):
            return self._within(other) and not other._within(self)
        else:
            raise TypeError(f"'<' not supported between instances of 'Counter' and '{type(other).__name__}'")

    def __gt__(self, other):
        if isinstance(other, Counter):
            return other._within(self) and not self._within(other)
        else:
            raise TypeError(f"'>' not supported between instances of 'Counter' and '{type(other).__name__}'")

    def __repr__(self):
        if not self._data:
            return "Counter()"
        return "Counter({" + ", ".join([f"{key!r}: {count!r}" for key, count in self.most_common()]) + "})"


def namedtuple(*args):
    # The loader replaces its calls, see src/named_tuples.rs, and reports others.
    raise TypeError("namedtuple() needs the names of the fields at compile time")


class ChainMap:
    # Several dicts as one: lookups go through them in order, and changes go to
    # the first one.
    def __init__(self, *maps):
        if len(maps) == 0:
            self.maps = [{}]
        else:
            self.maps = list(maps)

    def __getitem__(self, key):
        for mapping in self.maps:
            if key in mapping:
                return mapping[key]
            # As in CPython, these give a value for a missing key too.
            if isinstance(mapping, Counter):
                return mapping[key]
            if isinstance(mapping, defaultdict):
                if mapping.default_factory is not None:
                    return mapping[key]
        raise KeyError(key)

    def _has(self, key):
        # Whether self[key] gives a value, as it does for a missing key of a
        # Counter. CPython finds out by trying it.
        for mapping in self.maps:
            if key in mapping:
                return True
            if isinstance(mapping, Counter):
                return True
            if isinstance(mapping, defaultdict):
                if mapping.default_factory is not None:
                    return True
        return False

    def get(self, key, default=None):
        for mapping in self.maps:
            if key in mapping:
                return mapping[key]
        return default

    def __contains__(self, key):
        for mapping in self.maps:
            if key in mapping:
                return True
        return False

    def _keys(self):
        # In the order of CPython: those of the last dict first. keys() also
        # works where the dicts are of several classes. Loops in this class go
        # through this dict, not through iter(self), which would be a generator,
        # and a generator makes the whole program check for exceptions.
        keys = {}
        for mapping in reversed(self.maps):
            for key in mapping.keys():
                keys[key] = None
        return keys

    def __len__(self):
        return len(self._keys())

    def __iter__(self):
        return iter(self._keys())

    def __bool__(self):
        for mapping in self.maps:
            if mapping:
                return True
        return False

    def keys(self):
        return _ChainKeys(self)

    def values(self):
        return _ChainValues(self)

    def items(self):
        return _ChainItems(self)

    def __setitem__(self, key, value):
        self.maps[0][key] = value

    def __delitem__(self, key):
        if key not in self.maps[0]:
            raise KeyError(f"Key not found in the first mapping: {key!r}")
        del self.maps[0][key]

    def pop(self, key, *default):
        if len(default) > 1:
            raise TypeError(f"pop expected at most 2 arguments, got {len(default) + 1}")
        if key in self.maps[0]:
            return self.maps[0].pop(key)
        if len(default) > 0:
            return default[0]
        raise KeyError(f"Key not found in the first mapping: {key!r}")

    def popitem(self):
        if not self.maps[0]:
            raise KeyError("No keys found in the first mapping.")
        return self.maps[0].popitem()

    def setdefault(self, key, default=None):
        if self._has(key):
            return self[key]
        self.maps[0][key] = default
        return default

    def clear(self):
        self.maps[0].clear()

    def update(self, other, /):
        if isinstance(other, ChainMap):
            for key in other._keys():
                self.maps[0][key] = other[key]
        else:
            self.maps[0].update(other)

    def new_child(self, m=None, **kwargs):
        if not kwargs:
            if m is None:
                return ChainMap({}, *self.maps)
            return ChainMap(m, *self.maps)
        else:
            if m is None:
                return ChainMap(dict(kwargs), *self.maps)
            m.update(kwargs)
            return ChainMap(m, *self.maps)

    @property
    def parents(self):
        return ChainMap(*self.maps[1:])

    def copy(self):
        return ChainMap(self.maps[0].copy(), *self.maps[1:])

    __copy__ = copy

    def _dict(self):
        found = {}
        for key in self._keys():
            found[key] = self[key]
        return found

    def __eq__(self, other):
        if isinstance(other, ChainMap):
            return self._dict() == other._dict()
        elif isinstance(other, dict):
            return self._dict() == other
        else:
            return False

    def __ior__(self, other):
        self.update(other)
        return self

    def __or__(self, other):
        if not isinstance(other, (dict, _Dict, ChainMap)):
            raise TypeError(f"unsupported operand type(s) for |: '{type(self).__name__}' and '{type(other).__name__}'")
        new = self.copy()
        new.update(other)
        return new

    def __ror__(self, other):
        if not isinstance(other, (dict, _Dict)):
            raise TypeError(f"unsupported operand type(s) for |: '{type(other).__name__}' and '{type(self).__name__}'")
        found = dict(other)
        for mapping in reversed(self.maps):
            found.update(mapping)
        return ChainMap(found)

    def __repr__(self):
        return type(self).__name__ + "(" + ", ".join([repr(mapping) for mapping in self.maps]) + ")"


class _ChainKeys:
    def __init__(self, chain):
        self._chain = chain

    def __len__(self):
        return len(self._chain)

    def __iter__(self):
        return iter(self._chain)

    def __contains__(self, key):
        return key in self._chain

    def __repr__(self):
        return f"KeysView({self._chain!r})"


class _ChainValues:
    def __init__(self, chain):
        self._chain = chain

    def __len__(self):
        return len(self._chain)

    def __iter__(self):
        return iter([self._chain[key] for key in self._chain._keys()])

    def __contains__(self, value):
        for key in self._chain._keys():
            if self._chain[key] == value:
                return True
        return False

    def __repr__(self):
        return f"ValuesView({self._chain!r})"


class _ChainItems:
    def __init__(self, chain):
        self._chain = chain

    def __len__(self):
        return len(self._chain)

    def __iter__(self):
        return iter([(key, self._chain[key]) for key in self._chain._keys()])

    def __contains__(self, item):
        key, value = item
        return self._chain._has(key) and self._chain[key] == value

    def __repr__(self):
        return f"ItemsView({self._chain!r})"


class UserDict:
    def __init__(self, dict=None, /, **kwargs):
        self.data = {}
        if dict is not None:
            self.update(dict)
        if kwargs:
            self.update(kwargs)

    def __len__(self):
        return len(self.data)

    def __getitem__(self, key):
        if key in self.data:
            return self.data[key]
        if hasattr(self, "__missing__"):
            return self.__missing__(key)
        raise KeyError(key)

    def __setitem__(self, key, item):
        self.data[key] = item

    def __delitem__(self, key):
        del self.data[key]

    def __iter__(self):
        return iter(self.data)

    def __contains__(self, key):
        return key in self.data

    def __repr__(self):
        return repr(self.data)

    def __eq__(self, other):
        if isinstance(other, UserDict):
            return self.data == other.data
        if isinstance(other, dict):
            return self.data == other
        return NotImplemented

    def get(self, key, default=None):
        if key in self:
            return self[key]
        return default

    def keys(self):
        return self.data.keys()

    def values(self):
        return [self[key] for key in self]

    def items(self):
        return [(key, self[key]) for key in self]

    def copy(self):
        new = type(self)()
        new.data = self.data.copy()
        return new

    def update(self, other=(), /, **kwds):
        if isinstance(other, (dict, UserDict)):
            for key in other:
                self[key] = other[key]
        else:
            for key, value in other:
                self[key] = value
        for key, value in kwds.items():
            self[key] = value

    def setdefault(self, key, default=None):
        if key not in self:
            self[key] = default
        return self[key]

    def pop(self, key, *default):
        if key in self:
            value = self[key]
            del self[key]
            return value
        if default:
            return default[0]
        raise KeyError(key)

    def popitem(self):
        for key in self:
            value = self[key]
            del self[key]
            return key, value
        raise KeyError

    def clear(self):
        while len(self):
            self.popitem()

    def __or__(self, other):
        new = self.copy()
        new.data |= other.data if isinstance(other, UserDict) else other
        return new

    def __ior__(self, other):
        self.data |= other.data if isinstance(other, UserDict) else other
        return self


class UserList:
    def __init__(self, initlist=None):
        self.data = []
        if initlist is not None:
            self.data.extend(initlist.data if isinstance(initlist, UserList) else initlist)

    def __repr__(self):
        return repr(self.data)

    def __eq__(self, other):
        return self.data == (other.data if isinstance(other, UserList) else other)

    def __lt__(self, other):
        return self.data < (other.data if isinstance(other, UserList) else other)

    def __le__(self, other):
        return self.data <= (other.data if isinstance(other, UserList) else other)

    def __gt__(self, other):
        return self.data > (other.data if isinstance(other, UserList) else other)

    def __ge__(self, other):
        return self.data >= (other.data if isinstance(other, UserList) else other)

    def __contains__(self, item):
        return item in self.data

    def __len__(self):
        return len(self.data)

    def __iter__(self):
        i = 0
        while i < len(self):
            yield self[i]
            i += 1

    def __getitem__(self, i):
        if isinstance(i, slice):
            return self._new(self.data[i])
        return self.data[i]

    def __setitem__(self, i, item):
        self.data[i] = item

    def __delitem__(self, i):
        del self.data[i]

    def _new(self, items):
        new = type(self)()
        new.data = items
        return new

    def __add__(self, other):
        return self._new(self.data + (other.data if isinstance(other, UserList) else list(other)))

    def __radd__(self, other):
        return self._new(list(other) + self.data)

    def __iadd__(self, other):
        self.data += other.data if isinstance(other, UserList) else list(other)
        return self

    def __mul__(self, n):
        return self._new(self.data * n)

    __rmul__ = __mul__

    def __imul__(self, n):
        self.data *= n
        return self

    def append(self, item):
        self.data.append(item)

    def insert(self, i, item):
        self.data.insert(i, item)

    def pop(self, i=-1):
        return self.data.pop(i)

    def remove(self, item):
        self.data.remove(item)

    def clear(self):
        self.data.clear()

    def copy(self):
        return self._new(self.data.copy())

    def count(self, item):
        return self.data.count(item)

    def index(self, item, start=0, stop=None, /):
        data = self.data
        if start == 0 and stop is None:
            return data.index(item)
        for i in range(*slice(start, stop).indices(len(data))):
            if data[i] == item:
                return i
        raise ValueError(f"{item!r} is not in list")

    def reverse(self):
        self.data.reverse()

    def sort(self, /, *, key=None, reverse=False):
        if key is None:
            self.data.sort(reverse=reverse)
        else:
            self.data.sort(key=key, reverse=reverse)

    def extend(self, other):
        self.data.extend(other.data if isinstance(other, UserList) else other)
