# Changes

## Unreleased

The first public version.

- Numbers, including integers without a limit and complex numbers, text, bytes, lists, dicts,
  sets, tuples and `None`
- Variables, results and containers that hold values of different types
- Functions with all kinds of parameters, closures, lambdas and decorators
- Classes with multiple inheritance, properties, descriptors and special methods,
  and attributes with computed names
- `match` with all kinds of patterns
- `hasattr`, `getattr` with a default, `vars`, `dir`, `callable`, `id`, `ascii` and `type(x)` of any value
- Formats that are only known when the program runs, also with `__format__`
- Exceptions, `with`, generators, `async` and `await`, also `async for`, `async with` and asynchronous generators
- Imports of your own files, `math`, and parts of `random`, `sys`, `time`, `os` and `io`
- `asyncio` with tasks, timeouts, queues, locks and task groups
- `deque`, `Counter`, `defaultdict` and `OrderedDict` from `collections`, most of `itertools`, and `datetime`
- `namedtuple` and `typing.NamedTuple`
- `dataclasses`, `enum`, `abc`, and most of `functools`
- Regular expressions with `re`
- `json`, with values whose types only show when the program runs
- Text and binary files
- Lists, tuples and dicts that hold others like themselves without an end, such as syntax trees
- `__eq__` is also asked in containers with values of other types, as in `5 in [obj]`
- `2 ** k` with a negative `k`, `range` beyond 64 bits, `zip(*rows, strict=True)`, and `sum` of
  objects with `__radd__` and of complex numbers with others
- Fixed: -9223372036854775808 and one special NaN turned into `None` where that was possible,
  `[nan] == [nan]` was false for the same NaN, and `sum` of no floats printed `0.0`
- Tracebacks, notes, exception groups with `except*`, and the option `--traceback`
- `except ImportError` for what does not exist, and imports of your own files in functions and blocks
- `argparse`, `logging`, `struct`, `decimal`, `unittest`, `subprocess`, `traceback`, `warnings`, `pprint`, `queue`,
  `difflib`, `uuid` and `secrets`; `io.StringIO`, `io.BytesIO`, `IntFlag`, `singledispatch`, Base85
- `zoneinfo`, `fold`, and your own classes for time zones with `tzinfo`
- `object_hook`, `default`, `cls` and the other hooks of `json`; `make_dataclass`, `UserDict`, `UserList`,
  `string.Formatter`, `NormalDist`, `timetuple`, BLAKE2 and SHAKE, `assertLogs`, `sys.getsizeof`, `sys.path` and
  `sys.modules`, other names for modules, encodings in `subprocess`, and equal numbers of different classes in one dict
- Fixed: `bytes(n)` gave too many bytes for an `n` that is not a constant, and `+` and `*`
  did not work with bytes that can be `None`
- Reference counting, and a search for objects that refer to each other in a circle
- `__del__`, the modules `gc` and `weakref`, and circles through generators, iterators and tasks
- The class that `__exit__` gets, `isinstance` and `issubclass` with classes in a variable, and
  errors that can be caught for texts and lists that are too large
- Metaclasses, `__getattribute__`, `super()` as a value and with arguments, and `vars(obj)` of any object
- Fixed: comparisons of variables that can be `None` did not ask `__eq__`, and classes made by
  several calls of a function shared their variables. Where they still do, there is a warning
- Modules that CPython can import, with `natrix build --module`
- On Windows and Linux with x86-64, making programs needs neither Rust nor a linker
- A demo page that compiles and runs programs in a browser, and compares their speed with CPython
