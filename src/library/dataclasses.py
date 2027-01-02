# The compiler writes the methods of dataclasses, see `src/made_classes`. They use
# what is here.


class FrozenInstanceError(AttributeError):
    pass


class _Missing:
    pass


# The default of parameters whose value the class makes itself.
_MISSING = _Missing()


class _Data:
    """isinstance(x, _Data) is true for all dataclasses."""


class Field:
    def __init__(self, name):
        self.name = name


def dataclass():
    pass


def field():
    pass


def _check_hash(value):
    if isinstance(value, list):
        raise TypeError("unhashable type: 'list'")
    if isinstance(value, dict):
        raise TypeError("unhashable type: 'dict'")
    if isinstance(value, set):
        raise TypeError("unhashable type: 'set'")
    return None


def _dict_of(value):
    if isinstance(value, _Data):
        return value._dataclass_asdict()
    if isinstance(value, list):
        return [_dict_of(item) for item in value]
    if isinstance(value, dict):
        return {key: _dict_of(item) for key, item in value.items()}
    if isinstance(value, tuple):
        return tuple([_dict_of(item) for item in value])
    if isinstance(value, set):
        return value.copy()
    return value


def _tuple_of(value):
    if isinstance(value, _Data):
        return value._dataclass_astuple()
    if isinstance(value, list):
        return [_tuple_of(item) for item in value]
    if isinstance(value, dict):
        return {key: _tuple_of(item) for key, item in value.items()}
    if isinstance(value, tuple):
        return tuple([_tuple_of(item) for item in value])
    if isinstance(value, set):
        return value.copy()
    return value


def asdict(obj):
    if isinstance(obj, _Data):
        return obj._dataclass_asdict()
    raise TypeError("asdict() should be called on dataclass instances")


def astuple(obj):
    if isinstance(obj, _Data):
        return obj._dataclass_astuple()
    raise TypeError("astuple() should be called on dataclass instances")


def is_dataclass(obj):
    return isinstance(obj, _Data)


def fields(class_or_instance):
    raise TypeError("must be called with a dataclass type or instance")


def replace(obj):
    raise TypeError("replace() should be called on dataclass instances")


def make_dataclass(*args, **options):
    # The compiler replaces calls of it by classes, see `src/named_tuples.rs`.
    raise TypeError("make_dataclass() needs the fields at compile time")
