# How the compiler works

```
source -> lexer -> parser -> modules -> semantic -> ir -> codegen (Cranelift) -> driver (link with runtime) -> executable
```

`natrix emit` prints what the stages make of a program, and the
[demo](https://natrix-lang.github.io/natrix-lang/) shows the same in a browser.

| Stage | Where | What it does |
| --- | --- | --- |
| Lexer | `src/lexer` | Splits the text into tokens, including indentation. |
| Parser | `src/parser` | Builds the syntax tree, without types. |
| Modules | `src/modules.rs` | Joins a program and the files it imports. |
| Semantic | `src/semantic` | Works out types and builds a typed tree. Almost all compile-time errors come from here. |
| IR | `src/ir` | Turns the typed tree into basic blocks and decides who owns each object. |
| Codegen | `src/codegen` | Translates the IR for Cranelift, which writes an object file. |
| Driver | `src/driver.rs` | Runs the stages, and writes the executable. |
| Linker | `src/linker` | Adds the object file to the finished runtime. |
| Runtime | `src/runtime` | Strings, lists, dicts, files, errors and so on, written in Rust with the standard library only. |

The runtime is not a dependency but text inside the compiler. On Windows and Linux with x86-64,
`build.rs` compiles it to a finished executable when the compiler itself is built, once for normal
programs and once for `--check`. It lacks only the program: a table in it has the addresses of all
functions that programs can call, and an empty place for where the program starts. `src/linker`
adds the sections of the object file to a copy and fills in the addresses, so no `rustc` and no
linker are needed, and building is faster.

Elsewhere, and for modules for CPython, `rustc` compiles the runtime on the first build, and links
it with the object file. The result is kept in `natrix-runtime` next to the compiler's executable.
The table in `src/runtime/mod.rs` tells the code generator the signature of each function,
and must match the functions themselves.

`src/parser/matching.rs` turns a `match` statement into `if` statements while parsing, so the
later stages do not know patterns. Their conditions call functions such as `match@sequence`, which
`src/semantic/matching.rs` types. Where the types already decide a condition, only the cases that
are possible are compiled, as for `isinstance`. If the subject is a variable that cannot change
meanwhile, the patterns look at the variable itself, so that they narrow its type.

## Types

Functions have no declared types, so each is compiled once for every
combination of argument types it is called with. `add(1, 2)` becomes native
integer addition, and `add("a", "b")` a separate function. Methods work the same
way. Which method a call runs is decided at compile time, unless subclasses
override it; then the class of the object selects it at run time.

The type of a function value says which functions it can be. So `apply(f, x)` is
compiled separately for each `f`, and calls it directly. Only where a variable can
hold several functions does the value select one at run time. Nested functions get
the variables they use as extra arguments; those that can still change are shared
through a cell on the heap. See `src/semantic/scopes.rs` and
`src/semantic/functions.rs`.

## Mixed types

Where different types meet, as in `[1, "a"]` or a function that returns an `int` or a
`str`, the type is `Type::Mixed`, a list of the possible types. Only these values are
boxed: a `PyMixed` (`src/runtime/mixed.rs`) holds the kind of the value and the value, and
`None` is a null pointer. All other values stay as they are, so programs that do not mix
types do not pay for this.

`src/semantic/mixed.rs` types an operation on a mixed value once for each type that it can
have, and the program selects one of them when it runs. A combination that Python does not
allow becomes the `TypeError` or `AttributeError` that Python raises; if no combination
works, that is a compile-time error. `isinstance(x, int)` narrows the type of a local
variable `x` until it is assigned again.

A mixed type has at most one list type, one dict type and so on: `[1]` and `["a"]` in one
variable are both `list[int or str]`, from where they are made.

A type that would contain itself without an end, such as that of a syntax tree made of lists,
becomes a `Type::Nested` once it is deeper than `MAX_DEPTH` (`src/semantic/nested.rs`). It has
the types of the leaves and says whether there are lists, tuples and dicts; the items of these
are values of the nested type again, so its members are made when they are asked for. Only the
part that repeats changes, so `tuple[int, nested]` stays a tuple of two. Two different nested
types never share a container. A list that holds itself, as after `a.append(a)`, works and
prints as `[1, [...]]`, but is never freed.

## Equality in containers

`x in [...]`, `==` of containers and dict lookups compare values in the runtime, which has to
call `__eq__` of the program, also where the other value is an integer or an object of another
class. `src/semantic/equality.rs` notes which classes meet which other types in containers. For
these, it compiles `__eq__` once more, with a mixed type for the other value. Classes that only
meet themselves cost nothing more. If `__eq__` does not compile for the other type, comparing
them raises `NotImplementedError` rather than giving a wrong answer.

The same object is equal to itself in containers, as in CPython. For floats, which are no
objects here, `float("nan")` and `math.nan` put a number into the NaN that tells them apart, so
`x in [x]` is true and `float("nan") in [float("nan")]` is not. The results of calculations such
as `inf - inf` have no number, and never equal anything.

## Tuples

The type of a tuple normally has the type of each item, `Type::Tuple`, so the items can
differ and `t[0]` needs no check. Where the length is only known when the program runs, as in
`tuple(some_list)`, `t[i:]` or a tuple that grows in a loop, the type is `Type::Row`, which has
one type for all items. Both look the same in memory (`PyTuple`), so a tuple with a fixed
length can be used as a `Row` once its items have the right types, and comparing, hashing and
printing do not tell them apart.

## Large integers

What cannot need more than 64 bits, such as a length or the variable of a loop over a
range, is a plain machine number, `Type::Int`. The results of arithmetic have the type
`Type::Big`: a 63-bit number in the machine word itself, or a pointer to its digits; see
`src/runtime/bigint.rs`. The code generators do operations on small ones without a call
(`small_ints`), so programs that never need large numbers are almost as fast as with
machine numbers.

## Modules

`src/modules.rs` joins a program and the files it imports into one syntax tree, before
types are worked out: global names of a module `shapes` get the ending `¦shapes`, and
its statements go where it is first imported. The rest of the compiler does not know
about modules. The line number in a position also holds the number of the file.

`src/rebinding.rs` finds what a name means at each statement, if an import or several
definitions can give it a meaning. It follows the statements in the order in which they
run. A function gets what the name means whenever the function can run. The loader gives
each function and class in a block, and each one that shares its name, a number, as in
`areaꟷ2`, and replaces the name by the one that counts. If only the running program
knows which, the loader adds a variable that holds the function or class. A module cannot
be held, and a base class must be known, so there the name is an error.

Library modules are Python files in `src/library`, embedded in the compiler. What they
cannot do themselves they get from functions of the runtime in `src/runtime/library.rs`:
a call of `__math_sin(x)` there runs `py_math_sin`. To add one, list it in `NATIVES` in
`src/runtime/mod.rs`. Errors inside a library module are reported at the line of the
program that called it. A function `_chain_from_iterable` in one is what programs call
`chain.from_iterable`.

An attribute has one type for all objects of a class, so a deque of numbers and one of tuples
would get in each other's way. Therefore each place in a program that names one of the classes
in `collections` gets its own copy of the class. If objects of two copies meet, for example in
one variable, the program is loaded and typed again with one copy for both places. See
`src/copies.rs`.

Some things only exist when Python runs a program, so the loader replaces them by ordinary code
that it can type: imports that fail (`src/missing.rs`), `singledispatch` (`src/dispatch.rs`),
`Enum("Color", "RED GREEN")` (`src/enum_calls.rs`), `attrgetter` (`src/getters.rs`), the tests
of `unittest` (`src/testcases.rs`), and functions whose results depend on a format or option that is
written out, such as `struct.unpack` (`src/formats.rs`). `struct.pack("<Ihd", …)` even becomes a
function that writes each value at its place, and `Decimal("1.25")` gets its digits and exponent.

A named tuple becomes an ordinary class right after parsing, see `src/named_tuples.rs`. Its
method `@tuple` returns the fields as a tuple, and the type checker calls it (`tuple_in`) where
Python treats a named tuple as a tuple: for unpacking, slices, `+` and so on.
`make_dataclass` becomes a class with `@dataclass` there too. Before that, `src/module_names.rs`
turns `lib = json` and `importlib.import_module("json")` into import statements, because a
module is no value.

What only says something to type checkers is removed by `src/typing.rs`: first what is under
`if TYPE_CHECKING:`, before the imports are loaded, and then type variables, aliases and the like.
It knows what each name means in its scope, also if it comes from another file (`Names`). In
annotations, aliases are replaced by what they stand for, and a `TypedDict` by a dict. A protocol
becomes an ordinary class with a hidden method that names its members; `isinstance` then accepts
all classes that have these.

Dataclasses, enums, abstract classes and `total_ordering` are completed in the same way, see
`src/made_classes`. This happens after the imports of a file are loaded, because a base class
can be in another file; `Registry` keeps what later classes need to know. The added methods have
the position of the class, which is how the type checker tells them from others. It knows a few
of them by name: `Color(1)` calls `_enum_find`, and a loop over `Color` gets `_enum_members`.
An assignment to an attribute of a frozen object becomes a call that raises the error.
Objects of an `IntEnum` or `StrEnum` are equal to their values also in containers and as keys;
for that, the runtime knows which attribute has the value (`resolve_value`).

The engine for regular expressions is `src/runtime/regex.rs`. It parses a pattern into a tree,
makes a list of instructions from it, and runs these with a stack of what it can still try.
If a match takes many steps, it starts to remember where it has failed (`Seen`), because it would
fail there again; so matching does not take exponential time. A place includes the groups
that the pattern refers to. `src/runtime/patterns.rs` and `src/library/re.py` make the module `re`
from it. What `findall` and `split` return depends on the groups of the pattern, but types must
be known at compile time. So `src/patterns.rs` uses the same parser to look at patterns that are
constants, and picks a variant such as `_findall_tuples`. At run time, that checks the pattern again.
The class that `Pattern.groupindex` returns is in `src/library/_mappingproxy.py`, which is only loaded
for programs with the word `groupindex`.

`json.loads` returns a `Type::Json`: a mixed value (see above) that is a bool, number or text, or
a list or dict of such values, each of which can also be `None`. The type contains itself, so its
members are made when they are asked for (`Type::members`), and everything that works for mixed
types works for it. A list that a program puts into loaded data gets the item type `Json` from the
start (`refine`), so it stays the same object and is not copied. A dict from JSON always has
strings as keys; using it with others is an error. In programs that import `json`, a type
of JSON values that would contain itself without an end becomes `Json` as well (`Type::limited`), so
functions that return a changed copy of any value work. The runtime reads JSON (`src/runtime/json.rs`), and
`src/library/json.py` writes it, for the types that the program uses.

Two rare things differ from CPython: a condition such as `(?(1)...)` inside group 1 is an error,
because its result in CPython depends on what was tried before, and `match` with an `endpos`
before `pos` always finds nothing.

`src/library/_builtins.py` has functions for uses of builtins and operators that are easier
to write in Python: `sum(items, start)`, `x in range(...)` and `a ** -b`. `replace_builtin`
in `src/modules.rs` puts calls of them into the program. It also has the class `slice`, which
objects get for `x[a:b]`.

Questions about a value, such as `hasattr(x, "name")`, `callable(x)`, `type(x) is int`, `vars(x)` and
`dir(x)`, are answered in `src/semantic/builtins.rs`. The types mostly decide them, so they cost nothing,
and what an answer rules out is not compiled. For a mixed value, a function is compiled that asks once for
each type. If the answer depends on what the types do not say, such as the order in which attributes are
assigned, that is a compile error. `src/semantic/builtin_names.rs` has the names of the attributes that
the builtin types have in CPython.

Formats that are not written in the call are read when the program runs: by the runtime
(`src/runtime/text.rs`) for plain values, and by `src/library/_format.py` if a value has a `__format__`
or attributes that the format could ask for. That remembers the last format it has read.

An empty container such as `[]` gets the type of its items from what the program puts in.
That can also happen in a function it is passed to: `specialize_in` in `src/semantic/mod.rs`
compiles the function for a container of unknown items once nothing else says what they are,
and the parameter then gets the type from the body. What nothing ever fills holds integers.

`range(...)` in a loop just counts. Elsewhere it makes an object of the class in
`src/library/_range.py`, which is also what `range` is as a value.

Loops count with machine numbers, and a power of integers is an integer. `src/powers.rs` finds
the rare places where the program itself shows that this is not enough, such as `10 ** k` after
`k = -2`, or `range(2 ** 64, n)`, and calls a function of `_builtins.py` there. Where it cannot
see that, as with an exponent from `input()`, a negative exponent is an error.

## Attributes of functions

`f.calls = 0` assigns a variable that belongs to the function: a module variable, or for a
nested function one of the function around it, which the nested one captures. So each call of
the outer function has its own. The analysis finds these attributes with the types, and then
starts again, like for classes. A small generated function reads or assigns each one, so
`function_attribute` in `src/semantic/functions.rs` works for a value that can be one of
several functions in the same way as a call.

## Classes

If code outside of a class assigns an attribute that no method assigns, the analysis notes it
and starts again with that attribute (`analyze_types` in `src/semantic/mod.rs`).
`src/modules.rs` turns `setattr(obj, "x", value)` into such an assignment. If the value
might change what the name of the object means, or the object is not a name, a hidden variable holds it meanwhile.

`src/semantic/special.rs` changes the syntax tree before the analysis, so that the rest needs to
know little about these features:

- A descriptor in a class variable becomes a property that calls its `__get__`, `__set__` and
  `__delete__`. There are two copies of `__get__`, for objects and for the class itself.
- `__setattr__` and `__delattr__` get a copy for each attribute name, in which conditions on the
  name are decided. So `self.x = 1` has its own types for each `x`.
- Uses of `object.__dict__` become calls that `src/semantic/attributes.rs` types. The whole dict is a
  copy with a mark. Only in programs that make such copies, a change of a dict checks for it.
  Objects of classes that can be asked for the whole dict note in a hidden attribute in which order they
  get the others (`ORDER` in `src/semantic/typed.rs`).
- `__getattribute__` gets a copy for each attribute name that the program reads. In it,
  `super().__getattribute__(name)` is the plain attribute.
- A variable that gets a new value after `del` gets another name from there on, and so its own type.

Before that, other modules remove more features from the syntax tree:

- `src/semantic/metaclasses.rs`: the methods of a metaclass become class methods of the classes that
  use it. Statements after such a class call what was `__new__` and `__init__`, when the class exists already.
- `src/semantic/supers.rs`: `super()` in a variable, in a function inside of a method, and with arguments.
- `src/semantic/class_variables.rs`: each call of a function makes its classes anew in Python. If that
  makes a difference, the variables of such a class move to an object that each call makes.

`src/semantic/attributes.rs` handles attributes whose names are computed. It follows the expression
for the name back to the texts that it can come from: constants, loops over lists, arguments of
calls, f-strings. The result is a comparison with each name that fits, and one typed access for each.

An error in a round of the analysis that is not the last may only come from types that are not
complete yet. It is kept, the rest of its block is skipped, and it only counts if it is still
there when the types no longer change.

A class in a function gets a name such as `f.<locals>.C` and is one class for the whole
program, however often the function runs. The variables of the function that its methods use
are kept in hidden attributes of each object, which `ExprKind::New` sets before `__init__`
runs. Methods read them first. If such a variable can change after the class is defined, the
analysis starts again with the variable in an object, which the function and the methods share
(`share_variables` in `src/semantic/special.rs`).

`return NotImplemented` raises a hidden exception. The analysis knows which methods can do
that (`Instance::declines`), and only calls of those catch it, see `with_fallback` in
`src/semantic/classes.rs`.

## Generators

A generator function becomes two: one that makes the generator object, and one that runs
the body from one `yield` to the next. What the body still needs after a `yield` is
kept in the object, see `src/ir/suspend.rs`. Loops over `enumerate(x)` and similar
calls, and calls such as `sum(x for x in y)`, need no object. Coroutines are generators
too. An asynchronous generator is the same object: when its body stops, either there is a value, or
it waits for something, and then what runs it waits too.

`src/runtime/tasks.rs` has what `asyncio` needs: tasks, futures, timers, `gather` and the event loop,
whose whole state is in one struct. `src/library/asyncio.py` builds the rest on top of that, such as
queues, locks and timeouts. Callbacks and timeouts are tasks too, which the program does not see.

## Making programs faster
Cranelift improves the code within a function. Two steps before it work on the IR, so the demo
page has them too:

- `src/ir/inline.rs` copies small functions into those that call them, which saves the call. A
  function that calls itself is copied into itself twice.
- `src/ir/loops.rs` looks up things once before a loop that cannot change in it, such as the list
  `a[i]` in a loop over `k` with `a[i][k]`, and the length of a list. It only does so if nothing
  in the loop could change a list, and if an error would still come at the same point. It also
  finds indexes that cannot be negative.

The code generator treats some functions of the runtime as if they were instructions, such as
those for small integers (`small_ints`), reference counts and the length of a `range`. It writes
the usual case in place and only calls the function for the others.

## Memory management

Strings, lists, tuples, dicts and objects are reference counted: `src/ir/mod.rs` decides
who owns what and `src/runtime/rt.rs` does the counting. A string with a single owner grows in
place, so `s += x` in a loop takes linear time. To verify the counting, run

```
cargo run -- run --check FILE.py
```

which fails if an object is used after it was freed, or is never freed.

Objects that refer to each other in a circle, such as a parent and child that
know each other, keep each other's counts up. The compiler knows from the types of
the attributes which classes can be part of a circle, and tracks their objects. When
there are many more of them than after the last search, the runtime looks for those
that only other tracked objects refer to, and frees them; see `collect_circles` in
`src/runtime/rt.rs`. Programs without such classes do not pay for this.

A circle can lead through a generator that waits at a `yield`. Its compiled code knows what it owns in each
state: `src/ir/suspend.rs` notes this (`Function.owned`), and the description of the generator tells the runtime.
Tasks can be part of a circle too (`visit_task`), but asynchronous generators are not searched.

### `__del__` and weak references

Releasing a value never runs code of the program, since compiled code relies on that in many places.
Instead, `free_object` puts an object with `__del__` in a queue, and compiled code calls
`py_checkpoint` where the program can run code: after statements, around calls, and after expressions
that freed something (`src/ir/finalizers.rs`). `src/runtime/finalizers.rs` then calls the methods. An object
that is still unused after that is freed, and one that `__del__` stored somewhere lives on.

- `Checkpoints` in `src/ir/finalizers.rs` decides how much of this a program gets. Without `__del__`,
  `weakref` and circles through generators there is none, and the generated code is the same as if this did not exist.
- Variables of a function that an exception leaves go to the exception, because in CPython its traceback keeps them.
- At the end of the program, `py_finish` runs what `weakref.finalize` registered, looks for circles,
  and finalizes the other objects in the order in which they were made.
- The attribute `_weakref_to` in `src/library/weakref.py` does not own its object. The object has a list of the
  attributes that refer to it, in a hidden part before its header that only classes of such objects have.

## Errors

In a program with a `try`, `with` or generator, compiled code checks for a pending exception
after everything that can fail, and releases what it was using on the way to the
handler; see `src/ir/unwind.rs`. Other programs contain no such checks: their first
error ends them, unless `--traceback` adds the checks.

For tracebacks, each function notes its name and line in the error when the error passes
through it, which costs nothing as long as there is none. `src/runtime/exceptions.rs` keeps
these notes and prints them. `src/parser/star.rs` turns `except*` into an ordinary `except`,
with functions of `src/library/_groups.py` that split the group.

## Modules for CPython

`natrix build --module` compiles a small program that imports the file, so all stages work as
usual. `src/python.rs` writes this program as Python code: for each function that CPython can
call, one that converts the arguments as the annotations say, calls it, and converts the
result as its type says. `src/library/_python.py` has the functions for that. The function
`_x_call` picks one by its number, and is the only one that is exported.

`src/runtime/python.rs` is added to the runtime for modules. It finds the functions of
CPython when it is loaded, so building needs no files of Python. It only uses the stable
ABI. To the compiled code, objects of CPython are numbers. References to temporary ones are
kept until the end of the call.

The code at the top level runs once, when the module is imported, and its variables then
stay. For each call, the stack limit is set to that of the current thread. A pending
exception becomes one of CPython at the end of the call.

`tests/modules.py` compares modules with the same files in CPython.

## The demo page

The page in `playground` compiles and runs programs in the browser. It has two parts, both
compiled to WebAssembly:

- `playground/src` is the compiler. A browser cannot run the machine code that Cranelift
  makes, so `playground/src/wasm.rs` translates the IR to WebAssembly instead. The page shows
  Cranelift's code all the same.
- `playground/runtime` is the runtime, from the same files as in executables. What it needs
  from the operating system is in `src/runtime/system.rs`, and comes from the page.

Pointers have 32 bits in WebAssembly, so the places of fields differ; the runtime checks that
they are where the code generator expects them. `playground/web/run.js` joins a program and the
runtime, which share one memory. A worker runs it, and the page ends the worker to stop it.

After each run, `playground/web/compare.js` measures the program with natrix and with CPython,
which comes from [Pyodide](https://pyodide.org) on the jsDelivr CDN. Both are WebAssembly, so
the comparison is fair, but its numbers are not those of native programs. If someone asks for
it, the page also loads [RustPython](https://rustpython.github.io), an interpreter written in
Rust, and measures it in `playground/web/third.js`. `build.py` downloads its official build for
WASI, whose functions are in `playground/web/rustpython.js`. It has no `os`, `random` or `asyncio`.

Differences to executables: there are no files, the last digits of some functions of `math` can
differ, and recursion cannot go as deep.

`python playground/build.py` builds the page and runs the examples and most test programs in it.
It needs Node.js, the target `wasm32-unknown-unknown` and the component `rust-src`.
`.github/workflows/pages.yml` publishes the page. A new instruction in the IR needs code in both
`src/codegen` and `playground/src/wasm.rs`.
