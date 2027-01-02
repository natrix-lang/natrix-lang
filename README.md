<p align="center">
  <img src="docs/logo.png" alt="Natrix" width="360">
</p>

# Natrix

[![CI](https://github.com/natrix-lang/natrix-lang/actions/workflows/ci.yml/badge.svg)](https://github.com/natrix-lang/natrix-lang/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

An ahead-of-time compiler, written in Rust, from a subset of Python to native
executables. The executables need neither Python nor Rust to run.

**[Try the demo](https://natrix-lang.github.io/natrix-lang/)**: type Python, run it, compare its speed with
CPython, and see every stage of the compiler, down to machine code. All of it happens in your browser, where programs can do
everything but use files. For the real thing without installing anything,
[open a Codespace](https://codespaces.new/natrix-lang/natrix-lang).

```python
# examples/primes.py
def primes():
    found = []
    n = 2
    while True:
        if all(n % p for p in found):
            found.append(n)
            yield n
        n += 1


def take(count, items):
    for _, item in zip(range(count), items):
        yield item


print(*take(12, primes()))
print(sum(p * p for p in take(100, primes())))
```

```console
$ natrix build examples/primes.py -o primes
$ ./primes
2 3 5 7 11 13 17 19 23 29 31 37
8384727
```

There are no type annotations to write: types are worked out from how the program
uses its values. A variable, a list or the result of a function can also hold values of
different types, as in `[1, "a", 2.5]`; only such values carry their type along when the
program runs, which makes them slower. What the compiler accepts behaves as in CPython, which the tests
check. What it does not support is an error that points at the source, not a
different result; the few differences are listed in the
[issues labelled "limitation"](https://github.com/natrix-lang/natrix-lang/issues?q=is%3Aissue+label%3Alimitation).

> [!NOTE]
> This is a young project. It compiles programs that use plain Python and small parts
> of the standard library. It cannot import installed packages, such as `numpy`, and
> it does not replace CPython. But CPython can import what it compiles, see
> [Modules for CPython](#modules-for-cpython).

## Speed

| Program | CPython 3.13 | PyPy 8.1 | natrix |
| --- | ---: | ---: | ---: |
| `mandelbrot`: arithmetic with floats | 441 ms | 54 ms | 22 ms |
| `methods`: calling a method 3 million times | 435 ms | 40 ms | 24 ms |
| `sorting`: a list of a million numbers | 438 ms | 177 ms | 30 ms |
| `fib`: recursive calls | 235 ms | 54 ms | 19 ms |
| `matmul`: nested lists of floats | 160 ms | 45 ms | 14 ms |
| `sieve`: a list of 2 million flags | 155 ms | 64 ms | 23 ms |
| `dict_count`: a dict with numbers as keys | 364 ms | 62 ms | 56 ms |
| `tree`: a binary tree of objects | 146 ms | 102 ms | 35 ms |
| `word_count`: splitting text, a dict of words | 99 ms | 83 ms | 56 ms |
| Only starting: a program that prints 1 | 20 ms | 31 ms | 6 ms |

Best of 7 runs of the whole process, on Windows 11 with an Intel Core i5-1335U. These
are small programs that suit a compiler; measure your own. PyPy gets faster the longer a
program runs, and can overtake natrix, for example where a program makes many small
objects. `python benchmarks/run.py --pypy PROGRAM` repeats the comparison.

## Install

You need [Rust](https://rustup.rs) to install the compiler. On Windows and Linux with an
x86-64 processor, it does not need Rust afterwards: it contains the finished runtime, and adds
your program to it. On other systems, and for modules for CPython, `rustc` links the programs.

```
cargo install --git https://github.com/natrix-lang/natrix-lang natrix-lang
```

On Windows, install the Visual Studio C++ Build Tools as well, or use the toolchain
that brings its own linker: `rustup default stable-x86_64-pc-windows-gnu`.

## Use

```
natrix build FILE.py [-o OUTPUT]         compile to an executable
natrix build --module FILE.py            compile to a module that CPython can import
natrix run FILE.py [ARGUMENT...]         compile and run
natrix build|run --traceback ...         show the calls that led to an error, see below
natrix emit tokens|ast|ir|clif|asm FILE.py   print a stage of the compiler
```

Where `rustc` links the programs, the first build takes a few seconds longer, because it
compiles the runtime library.

An error that nothing catches ends the program with a traceback, like in Python. Programs without
any `try`, `with` or generator show only the line of the error, as they contain no checks for errors
at all. The option `--traceback` adds these checks.

Integers have no limit, as in Python. Small ones are kept in a machine word, and a
number that needs more than 63 bits switches to a larger form by itself.

## Modules for CPython

An app that uses FastAPI, Django or any other package runs with CPython. It can import its
slow parts as a compiled module:

```python
# matching.py
def distance(a: str, b: str) -> int:
    ...
```

```console
$ natrix build --module matching.py
$ python -c "import matching; print(matching.distance('kitten', 'sitting'))"
3
```

This makes `matching.pyd` on Windows and `matching.abi3.so` elsewhere. If it is next to
`matching.py`, Python takes the compiled one. [`examples/web`](examples/web) has an app
with FastAPI.

- Python can call the functions at the top level of the file whose parameters all have
  types: `int`, `float`, `bool`, `str`, `bytes`, `None`, `list[...]`, `dict[...]`, `set[...]`,
  `frozenset[...]`, `tuple[...]`, and combinations such as `int | None`. The compiler lists
  those that it leaves out. Other functions, and results, need no types.
- **Values are copied** on the way in and out. If a function changes a list that it got, the
  caller does not see that; return the list instead.
- Copying takes time. A module pays off if a call calculates for a while, not for tiny
  functions that are called very often.
- Exceptions arrive as those of Python, and Python can catch the classes that the module
  defines. `print` writes to `sys.stdout`.
- Classes, `*args`, `**kwargs`, generators and `async` functions work inside the module, but
  not between it and Python yet.
- Other threads of Python wait during a call.
- One file works with several versions of CPython on the same system; 3.13 and 3.14 are
  tested. Builds without the global interpreter lock are not supported.

## What works

- `int`, `float`, `complex`, `bool`, `str`, `bytes`, `bytearray`, `memoryview`, `None`; all arithmetic, bitwise,
  comparison (also chained) and boolean operators; `a if c else b`
- lists, including nested ones: indexing, slices (also `x[::2]`), `del`, `in`,
  `+`, `*`, `+=`, `==`, and the methods `append`, `clear`, `copy`, `count`, `extend`, `index`,
  `insert`, `pop`, `remove`, `reverse`, `sort`
- dicts, in insertion order: indexing, `del`, `in`, `==`, and the methods `clear`,
  `copy`, `get`, `items`, `keys`, `pop`, `popitem`, `setdefault`, `update`, `values`
- sets: `add`, `remove`, `discard`, `pop`, `update` and the other methods, `| & - ^`,
  `<=`, `in`, comprehensions; sets of numbers are printed in the same order as in Python;
  `frozenset`, also in sets and as dict keys
- `None` in place of any value: `d.get(key)`, `[1, None, 3]`, functions that sometimes
  return nothing
- strings: indexing, slices, `in`, `+`, `*`, `%`, unpacking (`a, b = s`) and all methods,
  such as `split`, `join`, `replace`, `find`, `strip`, `format` and `translate`
- tuples: indexing, slices, `+`, `*`, `count`, `index`, comparing, unpacking (`a, b = b, a`,
  also nested and in loops), as dict keys, and of any length: `tuple(some_list)`
- `x = y = 5`, `first, *rest = x`, `del x`, `del obj.x`, `x[a:b] = y`, `:=`
- `*` and `**` in calls, lists, dicts, sets and tuples: `f(0, *xs, **d)`, `zip(*rows)`, `[*a, *b]`, `{**d, "x": 1}`
- f-strings with formats (`f"{x:>8.2f}"`), `!r`, `!s`, `!a` and `=`; `format`, `repr`, `ascii`;
  formats that are only known when the program runs, also with attributes, items and `__format__`
- list, dict and set comprehensions
- generators: `yield`, `yield from`, `send`, `throw`, `close`, generator expressions, `iter`
  and `next`, also `iter(function, value)`; attributes of generators such as `gi_running`, but not `gi_code`; `enumerate`, `zip`, `map`, `filter`, `reversed` and the views of a dict also
  as values
- `async def`, `await`, `async for`, `async with`, asynchronous generators and comprehensions
- `asyncio`: tasks and futures with `cancel`, callbacks and names; `gather`, `wait`, `wait_for`, `timeout`,
  `as_completed`, `shield`, `TaskGroup`; `Queue`, `LifoQueue`, `PriorityQueue`, `Lock`, `Event`, `Condition`,
  `Semaphore`, `Barrier`; of the event loop only `time`, `create_task`, `create_future`, `call_soon`,
  `call_later` and `call_at`. Without `Runner`, `to_thread`, `loop.run_until_complete`, network streams and
  processes. If all tasks wait for each other, that is an error, where CPython waits forever
- `if`/`elif`/`else`, `while`, `for` over ranges, lists, tuples, strings, dicts,
  `enumerate`, `zip` and `reversed`, `break`, `continue`, loop `else`
- `match` with all kinds of patterns. `__match_args__` must be written out in the class
- functions, also nested ones, with recursion, `global` and `nonlocal`; `lambda`;
  decorators of functions, with and without arguments
- functions, methods, classes and builtins as values: `f = obj.method`,
  `table = {"+": add}`, `sort(key=len)`, `max(d, key=d.get)`, `map`, `filter`;
  `type` and `issubclass` as values; attributes of functions, such as `f.__doc__`, `f.calls = 0`,
  `del f.calls` and `f.__dict__`
- default values, keyword arguments, `*args`, `**kwargs`, `f(*items)`, `f(**options)`
- containers that hold others like themselves, such as `[1, [2, [3]]]` made by a parser, or a
  tree of dicts. Lists and dicts that hold themselves are never freed
- classes: attributes, methods, class variables, inheritance also from several classes,
  overriding, `super()`, `isinstance`, `issubclass`, `type(x)`, `is`;
  `@property` with setter and deleter, `@staticmethod`, `@classmethod` and other
  decorators of methods and classes; classes in
  classes and functions; new attributes from outside, as in `obj.x = 1`;
  other code in a class body; options of a class, as in `class A(B, kind=1)`
- classes in functions. Each call makes its own class variables where the compiler can tell which ones
  are meant; where it cannot, such as with `cls.x`, all calls share them, and there usually is a warning
- metaclasses with `__new__`, `__init__`, `__call__`, methods and properties for the classes, and
  `len(Class)`, `Class[key]`, `item in Class`, iteration and texts. In `__new__`, the namespace can
  only be changed with `namespace["name"] = value`; `type(name, bases, dict)` is not possible
- `getattr(obj, "x")`, `getattr(obj, "x", 0)` and `hasattr(obj, "x")`, also with a computed
  name, and `setattr` and `delattr` as statements.
  The compiler works out which names are possible; for a new attribute with a name that it
  cannot foresee, such as one from `input()`, the program raises a `TypeError`
- `obj.__dict__`: reading, `obj.__dict__[name] = value`, `del`, `in`, `get` and `update`.
  Anywhere else it is a copy, with the attributes in the order in which the object got them;
  changing the copy raises a `TypeError`, but `dict(obj.__dict__)` can be changed
- descriptors as class variables, with `__get__`, `__set__`, `__delete__` and `__set_name__`
- `dir(obj)`; `vars(obj)` where it is used at once, as in `vars(obj).items()`, or in `dict(vars(obj))`
- exceptions: `try` with `except`, `else` and `finally`, `raise`, `raise ... from`,
  `assert`, `with`, the builtin exception classes and subclasses of them, tuples of
  classes in variables; `args`, `__cause__`, `__context__`, `errno`, `strerror` and
  `filename` of an `OSError`, `value` of `StopIteration`, `code` of `SystemExit`; every
  runtime error except running out of memory can be caught; `add_note`, `__traceback__`,
  `with_traceback`, `sys.exc_info()`; `ExceptionGroup` and `except*`
- `__del__`, which runs when the last reference goes, as in CPython, also for circles; `gc.collect()`,
  `gc.enable()`, `gc.disable()`, `gc.isenabled()`; from `weakref`: `ref` with a callback, `WeakValueDictionary`,
  `WeakKeyDictionary`, `WeakSet`, `finalize` and `getweakrefcount`. A list that holds itself,
  as after `a.append(a)`, is never freed
- special methods: `__new__`, `__init__`, `__init_subclass__`, `__setattr__`, `__delattr__`, `__getattribute__`, `__str__`, `__repr__`, `__eq__`, `__lt__` and the
  other comparisons, `__hash__`, `__len__`, `__bool__`, `__contains__`,
  `__getitem__`, `__setitem__`, `__delitem__` (also with slices), `__getattr__`, `__iter__`, `__next__`,
  `__reversed__`, `__call__`, `__enter__`, `__exit__`, `__format__`, `__int__`,
  `__float__`, `__index__`, `__bytes__`, `__abs__`, `__round__`, `__divmod__`, `__neg__`, `__pos__`,
  `__invert__`, and `+ - * / // % ** @ & | ^ << >>` with their reflected and
  in-place forms; they can return `NotImplemented`
- modules: `import` of your own files and packages, also in functions and blocks; `except ImportError`
  for modules and names that do not exist; `math` and `cmath`; most of `random`, `time`, `os` and
  `os.path`; parts of `sys`; `deque`, `Counter`, `defaultdict`, `OrderedDict`, `UserDict` and `UserList` from
  `collections`; most of `itertools`; `datetime` with time zones;
  `zoneinfo`, which needs the files of the system, or on Windows the Python package `tzdata`.
  A module can get another name, as in `lib = json` or `lib = importlib.import_module("json")`, but it is no value
  that a function can take or a list can hold
- annotations, which only help to type empty containers; type parameters, as in `def first[T](...)`,
  `class Box[T]:` and `Box[int](1)`; `type Pair = ...` and other names for types, in annotations and
  `isinstance`; from `typing`: `TypeVar`, `Generic`, `Protocol`, `TypedDict`, `NewType`, `cast`,
  `overload`, `TYPE_CHECKING` and what only annotations use. Types have no value when the program
  runs, so `print(Pair)` does not work
- `namedtuple` and `typing.NamedTuple` at the top level of a file, with the names of the fields written out
- `dataclasses`: `@dataclass` with its options except `weakref_slot`, `field`, `asdict`, `astuple`, `replace`, `fields`,
  `is_dataclass`, `InitVar` and `KW_ONLY`. Only constant defaults can be read from the class, as in `Point.x`.
  `Point = make_dataclass("Point", [...])` works at the top level of a file, with the fields written out.
  Defaults cannot use other fields, and `asdict` does not work for classes that contain themselves
- `enum`: `Enum`, `IntEnum`, `StrEnum`, `Flag`, `IntFlag`, `auto` and `unique`, also with `str` or `int` as a base
  class; `Enum("Color", "RED GREEN")` at the top level of a file; not `__new__`
- `functools`: `reduce`, `partial`, `wraps`, `cache`, `lru_cache` and `cached_property`, `cmp_to_key` and
  `total_ordering`. Calls with named arguments only work for caches without a size. `singledispatch` at the
  top level of a file and `singledispatchmethod` in classes there, without `dispatch` and `registry`
- `abc`: `ABC`, `ABCMeta` and `abstractmethod`
- `copy`, also of objects that refer to themselves, but without `__copy__` and `__deepcopy__`; `pathlib`, where
  `PurePath` is the same as `Path`; `glob`, `fnmatch`, and parts of `shutil` and `tempfile`
- `csv` with the three dialects that Python has; `base64`; `binascii`;
  `hashlib` with MD5, SHA-1, SHA-2, SHA-3, SHAKE and BLAKE2 (`new` too, but without `last_node`); `struct`, `uuid`, `secrets`
- `fractions`; `statistics` of integers and floats, with `NormalDist`, but without `kde` and `median_grouped`;
  `contextmanager`, `suppress`, `closing`, `aclosing`, `asynccontextmanager`, `nullcontext`, `redirect_stdout`, `redirect_stderr`, `chdir` and
  `ExitStack` from `contextlib`
- `decimal` with contexts, rounding and signals
- `argparse` with groups, subcommands and the messages of Python; `logging` with handlers, formatters,
  filters and `basicConfig`; `warnings`; `traceback`; `pprint`; `difflib`; `unittest` with its command line
- `subprocess`: `run`, `Popen`, `call`, `check_output` and others, with UTF-8 for text if there is no `encoding`; `queue`, where waiting
  for something that cannot come is an error, as there is only one thread
- not `threading`, `multiprocessing` and `concurrent.futures`: two threads cannot use the objects of a compiled
  program at the same time. `asyncio` works
- `bisect`, `heapq` and `textwrap`; `string` with `Formatter`; `operator` without `length_hint`, and
  with `attrgetter` and `methodcaller` of names that are written out
- regular expressions: most of `re`, except for patterns of bytes, `\N{...}`
  and `Match.regs`. If a pattern has several groups, `findall` needs one that is a constant.
  Patterns that keep CPython busy for years end soon
- `json`: `loads`, `load`, `dumps`, `dump` and `JSONDecodeError`, also with `object_hook` and
  the other hooks, `default`, `cls`, `JSONEncoder` and `JSONDecoder`. Loaded data can be changed, but only hold what JSON can have:
  no tuples, sets or objects, and only strings as keys
- text and binary files: `open`, `with`, `for line in f`, `next(f)`, `read`, `readline`, `write`, `seek`,
  `truncate`, `buffer`, `detach` and others; `io.StringIO`, `io.BytesIO` and `io.UnsupportedOperation`; the encodings UTF-8, UTF-16, UTF-32,
  ASCII, and those with one byte for a character such as `latin-1` and `cp1252`
- `print` (with `sep`, `end`, `file`, `flush`), `int`, `float`, `str`, `bool`, `abs`, `len`, `list`,
  `sorted`, `sum`, `min`, `max`, `any`, `all`, `round`, `divmod`, `pow`, `ord`, `chr`,
  `tuple`, `input`, `bytes`, `complex`, `hex`, `oct`, `bin`, `callable`, `id`, `object()`, `dict(a=1)`; `__file__`

## Documentation

- [How the compiler works](docs/ARCHITECTURE.md)
- [What is missing or different](https://github.com/natrix-lang/natrix-lang/issues?q=is%3Aissue+label%3Alimitation), by topic
- [How to contribute](CONTRIBUTING.md)
- [Changes](CHANGELOG.md)

## License

Licensed under either of the [Apache License 2.0](LICENSE-APACHE) or the
[MIT license](LICENSE-MIT), at your option. Some algorithms follow those of CPython;
see the [third-party notices](THIRD-PARTY-NOTICES.md).

Unless you say otherwise, any contribution you submit for inclusion in this project,
as defined in the Apache-2.0 license, is licensed as above, without additional terms.
