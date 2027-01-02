"""References to objects that do not keep them alive.

The compiler knows two names: the attribute `_weakref_to` does not own its value, and becomes
None when the object is freed. Soon after, the runtime calls the method `_weakref_lost`.
"""


def _refuse(object):
    raise TypeError("cannot create weak reference to '" + type(object).__name__ + "' object")


class ref:
    def __init__(self, object, callback=None):
        self._weakref_to = None
        if isinstance(object, (int, float, complex, str, bytes, list, dict, tuple)) or object is None:
            _refuse(object)
        else:
            self._weakref_to = object
        self._callback = callback
        self._hash = 0
        self._has_hash = False

    def __call__(self):
        return self._weakref_to

    def _weakref_lost(self):
        if self._callback is not None:
            self._callback(self)

    def __eq__(self, other):
        mine = self._weakref_to
        theirs = other._weakref_to
        if mine is None or theirs is None:
            return self is other
        return mine is theirs or mine == theirs

    def __hash__(self):
        if not self._has_hash:
            object = self._weakref_to
            if object is None:
                raise TypeError("weak object has gone away")
            self._hash = hash(object)
            self._has_hash = True
        return self._hash

    def __repr__(self):
        object = self._weakref_to
        if object is None:
            return f"<weakref at {id(self):#x}; dead>"
        return f"<weakref at {id(self):#x}; to '{type(object).__name__}' at {id(object):#x}>"


def getweakrefcount(object):
    return __weak_count(object)


class _ValueRef:
    """Notes the key in a list of the dict when the value is gone."""

    def __init__(self, object, key, lost):
        self._weakref_to = None
        if isinstance(object, (int, float, complex, str, bytes, list, dict, tuple)) or object is None:
            _refuse(object)
        else:
            self._weakref_to = object
        self._key = key
        self._lost = lost

    def _weakref_lost(self):
        self._lost.append(self)


class WeakValueDictionary:
    def __init__(self, other=None, **kwargs):
        self._data = {}
        self._lost = []
        if other is not None:
            self.update(other)
        for key in kwargs:
            self[key] = kwargs[key]

    def _clean(self):
        while self._lost:
            lost = self._lost.pop()
            if self._data.get(lost._key) is lost:
                del self._data[lost._key]

    def __setitem__(self, key, value):
        if self._lost:
            self._clean()
        self._data[key] = _ValueRef(value, key, self._lost)

    def __getitem__(self, key):
        if self._lost:
            self._clean()
        value = self._data[key]._weakref_to
        if value is None:
            raise KeyError(key)
        return value

    def __delitem__(self, key):
        if self._lost:
            self._clean()
        del self._data[key]

    def __contains__(self, key):
        if self._lost:
            self._clean()
        return key in self._data

    def __len__(self):
        if self._lost:
            self._clean()
        return len(self._data)

    def __iter__(self):
        if self._lost:
            self._clean()
        return iter(list(self._data))

    def __repr__(self):
        return f"<WeakValueDictionary at {id(self):#x}>"

    def get(self, key, default=None):
        if self._lost:
            self._clean()
        found = self._data.get(key)
        if found is None:
            return default
        return found._weakref_to

    def setdefault(self, key, default):
        value = self.get(key)
        if value is None:
            self[key] = default
            return default
        return value

    def pop(self, key, *args):
        if self._lost:
            self._clean()
        found = self._data.pop(key, None)
        if found is None:
            if args:
                return args[0]
            raise KeyError(key)
        return found._weakref_to

    def popitem(self):
        if self._lost:
            self._clean()
        key, found = self._data.popitem()
        return key, found._weakref_to

    def update(self, other):
        for key, value in other.items():
            self[key] = value

    def clear(self):
        self._data.clear()

    def copy(self):
        new = WeakValueDictionary()
        for key, value in self.items():
            new[key] = value
        return new

    def keys(self):
        if self._lost:
            self._clean()
        return list(self._data)

    def values(self):
        if self._lost:
            self._clean()
        return [found._weakref_to for found in self._data.values() if found._weakref_to is not None]

    def items(self):
        if self._lost:
            self._clean()
        return [(key, found._weakref_to) for key, found in self._data.items() if found._weakref_to is not None]


class _KeyRef:
    """A key that counts as equal to its object."""

    def __init__(self, object, lost):
        self._weakref_to = None
        if isinstance(object, (int, float, complex, str, bytes, list, dict, tuple)) or object is None:
            _refuse(object)
        else:
            self._weakref_to = object
        self._hash = hash(object)
        self._lost = lost

    def _weakref_lost(self):
        if self._lost is not None:
            self._lost.append(self)

    def __eq__(self, other):
        mine = self._weakref_to
        theirs = other._weakref_to
        if mine is None or theirs is None:
            return self is other
        return mine is theirs or mine == theirs

    def __hash__(self):
        return self._hash


class WeakKeyDictionary:
    def __init__(self, other=None):
        self._data = {}
        self._lost = []
        if other is not None:
            self.update(other)

    def _clean(self):
        while self._lost:
            lost = self._lost.pop()
            if lost in self._data:
                del self._data[lost]

    def __setitem__(self, key, value):
        if self._lost:
            self._clean()
        self._data[_KeyRef(key, self._lost)] = value

    def __getitem__(self, key):
        if self._lost:
            self._clean()
        wanted = _KeyRef(key, None)
        if wanted not in self._data:
            raise KeyError(wanted)
        return self._data[wanted]

    def __delitem__(self, key):
        if self._lost:
            self._clean()
        wanted = _KeyRef(key, None)
        if wanted not in self._data:
            raise KeyError(wanted)
        del self._data[wanted]

    def __contains__(self, key):
        if self._lost:
            self._clean()
        return _KeyRef(key, None) in self._data

    def __len__(self):
        if self._lost:
            self._clean()
        return len(self._data)

    def __iter__(self):
        return iter(self.keys())

    def __repr__(self):
        return f"<WeakKeyDictionary at {id(self):#x}>"

    def get(self, key, default=None):
        if self._lost:
            self._clean()
        return self._data.get(_KeyRef(key, None), default)

    def setdefault(self, key, default):
        if self._lost:
            self._clean()
        return self._data.setdefault(_KeyRef(key, self._lost), default)

    def pop(self, key, *args):
        if self._lost:
            self._clean()
        wanted = _KeyRef(key, None)
        if wanted not in self._data:
            if args:
                return args[0]
            raise KeyError(wanted)
        return self._data.pop(wanted)

    def popitem(self):
        if self._lost:
            self._clean()
        key, value = self._data.popitem()
        return key._weakref_to, value

    def update(self, other):
        for key, value in other.items():
            self[key] = value

    def clear(self):
        self._data.clear()

    def copy(self):
        new = WeakKeyDictionary()
        for key, value in self.items():
            new[key] = value
        return new

    def keys(self):
        if self._lost:
            self._clean()
        return [key._weakref_to for key in self._data if key._weakref_to is not None]

    def values(self):
        if self._lost:
            self._clean()
        return list(self._data.values())

    def items(self):
        if self._lost:
            self._clean()
        return [(key._weakref_to, value) for key, value in self._data.items() if key._weakref_to is not None]


class WeakSet:
    def __init__(self, data=None):
        self._data = WeakKeyDictionary()
        if data is not None:
            self.update(data)

    def add(self, item):
        if item not in self._data:
            self._data[item] = True

    def discard(self, item):
        if item in self._data:
            del self._data[item]

    def remove(self, item):
        del self._data[item]

    def pop(self):
        if not len(self._data):
            raise KeyError("pop from empty WeakSet")
        return self._data.popitem()[0]

    def update(self, other):
        for item in other:
            self.add(item)

    def clear(self):
        self._data.clear()

    def copy(self):
        new = WeakSet()
        for item in self:
            new.add(item)
        return new

    def __contains__(self, item):
        return item in self._data

    def __len__(self):
        return len(self._data)

    def __iter__(self):
        return iter(self._data.keys())


class finalize:
    def __init__(self, obj, func, /, *args, **kwargs):
        self._weakref_to = None
        if isinstance(obj, (int, float, complex, str, bytes, list, dict, tuple)) or obj is None:
            _refuse(obj)
        else:
            self._weakref_to = obj
        self._func = func
        self._args = args
        self._kwargs = kwargs
        self.atexit = True
        self._alive = True
        __weak_keep(self, True)

    @property
    def alive(self):
        return self._alive

    def _weakref_lost(self):
        if __weak_is_exit() and not self.atexit:
            return
        self()

    def __call__(self, _=None):
        if not self._alive:
            return None
        self._alive = False
        __weak_keep(self, False)
        return self._func(*self._args, **self._kwargs)

    def detach(self):
        object = self._weakref_to
        if not self._alive or object is None:
            return None
        self._alive = False
        __weak_keep(self, False)
        return (object, self._func, self._args, self._kwargs)

    def peek(self):
        object = self._weakref_to
        if not self._alive or object is None:
            return None
        return (object, self._func, self._args, self._kwargs)
