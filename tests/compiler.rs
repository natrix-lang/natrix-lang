//! End-to-end tests: compile to an executable, run it, check what it prints.
//!
//! The `.out` files next to `tests/programs/*.py` were written by CPython.

use natrix_lang::driver::{build_files, compile_files, compile_to_ir, TempDir};
use natrix_lang::modules::Sources;
use std::io::{ErrorKind, Write};
use std::process::{Command, Stdio};

/// Compiles and runs a program; returns stdout, stderr and the exit code.
/// `check` makes the program fail on reference counting mistakes.
fn run(source: &str, check: bool) -> (String, String, i32) {
    run_with(source, "", check)
}

fn run_with(source: &str, input: &str, check: bool) -> (String, String, i32) {
    run_files(&mut Sources::from_text("", source), input, check)
}

/// Runs a program in a folder of its own.
fn run_files(sources: &mut Sources, input: &str, check: bool) -> (String, String, i32) {
    run_with_arguments(sources, &[], input, check)
}

fn run_with_arguments(sources: &mut Sources, arguments: &[&str], input: &str, check: bool) -> (String, String, i32) {
    let dir = TempDir::new().unwrap();
    let program = dir.0.join("program").with_extension(std::env::consts::EXE_EXTENSION);
    std::thread::scope(|scope| {
        // As in `main.rs`: the compiler needs a larger stack than tests have.
        let build = || build_files(sources, &program, check).unwrap();
        let worker = std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(scope, build);
        worker.unwrap().join().unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    });
    let mut child = Command::new(&program);
    child.current_dir(&dir.0).args(arguments);
    child.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // On Linux, a program cannot start while any process can write to its file. One that
    // another test starts right now has that file for a moment too, until it is running.
    let mut tries = 0;
    let mut child = loop {
        match child.spawn() {
            Err(error) if error.kind() == ErrorKind::ExecutableFileBusy && tries < 500 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => break result.unwrap(),
        }
    };
    // Small enough for the pipe. A program that stops early need not read it.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let output = child.wait_with_output().unwrap();
    (
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap().trim_end().to_string(),
        output.status.code().unwrap_or(-1),
    )
}

/// The `.out` files come from Windows. CPython itself prints something else on other
/// systems in two cases: their math libraries round the last digit differently, and
/// errors of files have another name. `tests/compare.py` compares with the CPython of
/// the system, without these exceptions.
fn is_expected(found: &str, expected: &str) -> bool {
    if found == expected || cfg!(windows) {
        return found == expected;
    }
    let expected = expected.replace("[WinError ", "[Errno ");
    let split = |text: &str| -> Vec<String> {
        let end = |c: char| c.is_whitespace() || "()[]{},:|".contains(c);
        text.split_inclusive(end).map(str::to_string).collect()
    };
    let (found, expected) = (split(found), split(&expected));
    let is_close = |a: &str, b: &str| {
        let number = |text: &str| text.trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<f64>().ok();
        let has_all_digits = a.contains('.') && a.trim_start_matches(['-', '0', '.']).len() >= 15;
        matches!((number(a), number(b)), (Some(a), Some(b)) if has_all_digits && (a - b).abs() <= 1e-15 * b.abs())
    };
    found.len() == expected.len() && found.iter().zip(&expected).all(|(a, b)| a == b || is_close(a, b))
}

macro_rules! programs {
    ($($name:ident),* $(,)?) => {$(
        #[test]
        fn $name() {
            let source = include_str!(concat!("programs/", stringify!($name), ".py"));
            let expected = include_str!(concat!("programs/", stringify!($name), ".out")).replace("\r\n", "\n");
            for check in [true, false] {
                let (stdout, stderr, code) = run(source, check);
                assert_eq!((stderr.as_str(), code), ("", 0), "check: {check}");
                if !is_expected(&stdout, &expected) {
                    assert_eq!(stdout, expected, "check: {check}");
                }
            }
        }
    )*};
}
// One name per line, in alphabetical order, so that branches seldom conflict.
programs!(
    accessor_decorators,
    arguments,
    arithmetic,
    asking_attributes,
    asking_types,
    assert_logs,
    assignment,
    async_await,
    async_cancelling,
    async_classes,
    async_gather,
    async_generators,
    async_groups,
    async_iteration,
    async_managers,
    async_pools,
    async_queues,
    async_waiting,
    asyncio_circles,
    asyncio_together,
    attribute_hooks,
    base64_module,
    big_containers,
    big_everywhere,
    big_int_errors,
    big_ints,
    big_library,
    big_powers,
    binascii_module,
    bisect_module,
    bits,
    bound_methods,
    builtin_values,
    builtins_together,
    bytearrays,
    bytes,
    bytes_join_none,
    bytes_percent,
    bytes_slices,
    captured_defaults,
    captured_deletion,
    chain_map_counters,
    chain_map_defaults,
    chain_map_methods,
    chain_maps,
    changed_targets,
    circles,
    circles_in_use,
    class_hooks,
    class_iterators,
    class_values,
    classes,
    classes_as_values,
    closures,
    collections_together,
    collections_use,
    combinations,
    combined_features,
    combined_files,
    complex_math,
    complex_numbers,
    comprehensions,
    computed_attributes,
    contextlib_module,
    control_flow,
    conversions,
    copied_dict,
    copy_collections,
    copy_containers,
    copy_large,
    copy_objects,
    counters,
    csv_dicts,
    csv_reading,
    csv_writing,
    custom_exceptions,
    dataclasses_basic,
    dataclasses_frozen,
    dataclasses_more,
    date_sums,
    dates,
    dates_use,
    decimal_module,
    decorators,
    default_dicts,
    definitions_in_blocks,
    deleted_defaults,
    deleted_variables,
    deleted_variables_more,
    deques,
    deques_mixed,
    descriptor_names,
    descriptors,
    descriptors_more,
    descriptors_together,
    dict_ends,
    dict_order,
    dict_sizes,
    dicts,
    direct_numbers,
    encodings,
    enum_values,
    enums,
    equality_of_kinds,
    everything,
    exception_arguments,
    exception_attributes,
    exception_files,
    exception_flow,
    exceptions,
    exit_class,
    failing_functions,
    failing_methods,
    failure_points,
    fast_library,
    fast_loops,
    fast_paths,
    features_together,
    file_encodings,
    file_objects,
    files,
    filled_containers,
    finalizer_circles,
    finalizer_errors,
    finalizer_exit,
    finalizer_loops,
    finalizer_methods,
    finalizer_places,
    finalizer_variables,
    finalizers,
    float_methods,
    folders_and_hashes,
    format_at_run_time,
    fractions_module,
    frozensets,
    fstrings,
    function_attributes,
    function_attributes_deleted,
    function_attributes_more,
    function_exceptions,
    functions,
    functools_abc,
    functools_cache,
    functools_more,
    gc_module,
    generator_edges,
    generator_exceptions,
    generator_modules,
    generators,
    getattribute,
    hash_sizes,
    hashlib_module,
    hashlib_more,
    heapq_module,
    higher_order,
    import_choices,
    import_replaces,
    in_iterator_order,
    in_iterators,
    index_and_bytes,
    inheritance,
    int_flags,
    isinstance_branches,
    isinstance_types,
    isinstance_values,
    iter_results,
    iterator_values,
    iterators,
    itertools_module,
    json_change,
    json_combined,
    json_deep,
    json_dumps,
    json_errors,
    json_files,
    json_hooks,
    json_kinds,
    json_loads,
    json_or_ordered,
    json_totals,
    lazy_arguments,
    library_together,
    linked,
    lists,
    local_class_variables,
    local_classes,
    local_classes_more,
    logic,
    made_dataclasses,
    many_attributes,
    match_classes,
    match_effects,
    match_lengths,
    match_scopes,
    match_statement,
    math_floats,
    math_module,
    members,
    metaclasses,
    methods,
    missing_function_attributes,
    missing_keys,
    missing_keys_late,
    missing_keys_mixed,
    mixed,
    mixed_aliases,
    mixed_classes,
    mixed_equality,
    mixed_equality_kinds,
    mixed_flow,
    mixed_generators,
    mixed_lists,
    mixed_narrowing,
    mixed_none_objects,
    mixed_objects,
    mixed_operators,
    mixed_parser,
    mixed_shapes,
    mixed_trees,
    mixed_types,
    mixed_updates,
    module_names,
    more_builtins,
    named_tuples,
    nested_classes,
    nested_deep,
    nested_grows,
    nested_without_end,
    never_filled,
    none_comparisons,
    normal_dist,
    not_implemented,
    not_implemented_operators,
    number_extras,
    number_keys,
    number_texts,
    object_creation,
    object_dict,
    object_keys,
    object_protocols,
    operator_module,
    optional,
    optional_bytes,
    optional_functions,
    optional_generators,
    outside_attributes,
    own_time_zones,
    ownership,
    pathlib_module,
    pprint_module,
    primes,
    print_objects,
    print_str,
    print_unpacked,
    property_targets,
    protocols,
    random_extras,
    random_module,
    random_ranges,
    range_values,
    rare_numbers,
    regex,
    regex_patterns,
    regex_templates,
    repeated_definitions,
    set_arguments,
    set_objects,
    sets,
    several_bases,
    shared_class_variables,
    shared_class_variables_more,
    single_dispatch,
    slice_objects,
    slice_targets,
    small_modules,
    sort_kinds,
    special_numbers,
    statistics_module,
    streams,
    string_formatter,
    string_module,
    strings,
    struct_module,
    subclass_attributes,
    sums_of_kinds,
    super_values,
    sys_more,
    system_names,
    text,
    text_format,
    text_methods,
    textwrap_module,
    time_tuples,
    together,
    together_errors,
    together_tuples,
    tuple_conversions,
    tuple_failures,
    tuple_items,
    tuple_lengths,
    tuple_uses,
    tuples,
    tuples_long,
    tuples_of_text,
    type_checking,
    type_parameters,
    type_variables,
    typed_dicts,
    unequal_chains,
    unpacked_arguments,
    unpacked_both,
    unpacked_builtins,
    unpacked_numbers,
    unpacked_options,
    unpacked_print_options,
    unpacked_ranges,
    unpacked_rows,
    unpacked_values,
    unpacking,
    unrelated_equality,
    user_collections,
    user_dict_alone,
    vars_order,
    weak_containers,
    weak_references,
    wrapped_functions,
    wrong_argument_counts,
    zip_and_unpack,
    zone_files,
);

/// A traceback as one line, like in programs without `try`: with the last line of the
/// program in it, and the error.
fn short(stderr: &str) -> String {
    let Some(rest) = stderr.strip_prefix("Traceback (most recent call last):\n") else { return stderr.to_string() };
    let line = rest.rsplit_once("\", line ").map_or("?", |(_, line)| line.split(',').next().unwrap());
    let is_frame = |line: &str| line.starts_with("  ");
    let error: Vec<&str> = rest.lines().skip_while(|line| is_frame(line)).collect();
    format!("line {line}: {}", error.join("\n"))
}

/// Each program prints "start" and must then fail with the given message.
macro_rules! runtime_errors {
    ($($name:ident: $source:expr => $message:expr;)*) => {$(
        #[test]
        fn $name() {
            let (stdout, stderr, code) = run(&format!("print('start')\n{}\n", $source), true);
            assert_eq!((stdout.as_str(), short(&stderr).as_str(), code), ("start\n", $message, 1));
        }
    )*};
}
runtime_errors! {
    changed_copy_of_dict: "class A: pass\na = A()\na.x = 1\ndef f(d): d['x'] = 2\nf(a.__dict__)"
        => "line 5: TypeError: this copy of __dict__ cannot be changed; change the object or use dict(obj.__dict__)";
    computed_attribute_missing: "class A: pass\nname = 'x'\ngetattr(A(), name)"
        => "line 4: AttributeError: 'A' object has no attribute 'x'";
    computed_attribute_unforeseen: "import sys\nclass A: pass\nsetattr(A(), sys.platform[:0] + 'q', 1)"
        => "line 4: TypeError: the compiled program cannot create the attribute 'q', because its name is computed";
    misfitting_function: "def f(a): return a\ndef g(a, b): return a\nfor h in [f, g]: h(1)"
        => "line 4: TypeError: g() missing 1 required positional argument: 'b'";
    set_remove: "s = {(1, 'a')}\ns.remove((2, 'b'))"
        => "line 3: KeyError: (2, 'b')";
    set_remove_set: "s = {1}\nsets = {frozenset([2])}\nsets.remove(s)"
        => "line 4: KeyError: {1}";
    set_pop_empty: "s = {1}\ns.pop()\ns.pop()"
        => "line 4: KeyError: 'pop from an empty set'";
    set_changed_in_loop: "s = {1, 2, 3}\nfor x in s:\n  s.add(x + 10)"
        => "line 3: RuntimeError: Set changed size during iteration";
    set_with_none: "d = {1: {2}}\nprint({1} - d.get(3))"
        => "line 3: TypeError: unsupported operand type(s) for -: 'set' and 'NoneType'";
    none_plus_int: "d = {'a': 1}\nprint(d.get('b') + 1)"
        => "line 3: TypeError: unsupported operand type(s) for +: 'NoneType' and 'int'";
    none_updated: "x = {'a': 1}.get('b')\nx += 1"
        => "line 3: TypeError: unsupported operand type(s) for +=: 'NoneType' and 'int'";
    none_joined: "xs = ['a', None]\nprint(','.join(xs))"
        => "line 3: TypeError: sequence item 1: expected str instance, NoneType found";
    none_sorted: "xs = [3, None, 1]\nxs.sort()"
        => "line 3: TypeError: '<' not supported between instances of 'NoneType' and 'int'";
    none_indexed: "d = {'a': [1]}\nprint(d.get('b')[0])"
        => "line 3: TypeError: 'NoneType' object is not subscriptable";
    none_unpacked: "d = {'a': (1, 2)}\np, q = d.get('b')"
        => "line 3: TypeError: cannot unpack non-iterable NoneType object";
    key_unpacked: "d = {'a': 1}\nfor k, v in d:\n  pass"
        => "line 3: ValueError: not enough values to unpack (expected 2, got 1)";
    format_without_values: "print('{} {}'.format(1))"
        => "line 2: IndexError: Replacement index 1 out of range for positional args tuple";
    format_attribute: "class A:\n  def x(self): pass\nform = '{0.x}' * 2\nprint(form.format(A()))"
        => "line 5: NotImplementedError: this attribute in a format needs a format that is a constant";
    translated_to_float: "print('ab'.translate({97: 1.5}))"
        => "line 2: TypeError: character mapping must return integer, None or str";
    maketrans_lengths: "print(str.maketrans('ab', 'c'))"
        => "line 2: ValueError: the first two maketrans arguments must have equal length";
    none_method: "d = {'a': 'x'}\nprint(d.get('b').upper())"
        => "line 3: AttributeError: 'NoneType' object has no attribute 'upper'";
    smallest_int_with_none: "xs = [None, 1]\nxs.append(-9223372036854775807 - 1)"
        => "line 3: OverflowError: -9223372036854775808 cannot be used where None is possible";
    tuple_order: "print((1, 'a') < (1, 2))"
        => "line 2: TypeError: '<' not supported between instances of 'str' and 'int'";
    object_not_in_dict: "class A:\n  def __hash__(self): return 1\n  def __repr__(self): return 'an A'\nd = {A(): 1}\nprint(d[A()])"
        => "line 6: KeyError: an A";
    hash_fails: "class A:\n  def __hash__(self): return 1 // 0\nd = {A(): 1}"
        => "line 3: ZeroDivisionError: integer division or modulo by zero";
    property_without_setter: "class A:\n  def __init__(self): self.n = 1\n  @property\n  def x(self): return 1\n  @x.setter\n  def x(self, v): self.n = v\nclass B(A):\n  @property\n  def x(self): return 2\nfor a in [A(), B()]:\n  a.x = 5"
        => "line 12: AttributeError: 'B' object has no attribute 'x'";
    object_yields_too_few: "class A:\n  def __init__(self): self.n = 0\n  def __iter__(self): return self\n  def __next__(self):\n    self.n += 1\n    if self.n > 2: raise StopIteration\n    return self.n\na, b, c = A()"
        => "line 9: ValueError: not enough values to unpack (expected 3, got 2)";
    next_at_the_end: "class A:\n  def __next__(self):\n    raise StopIteration('over')\n    return 1\nnext(A())"
        => "line 4: StopIteration: over";
    call_does_not_fit: "class A:\n  def __init__(self, a=1): self.a = a\nclass B(A):\n  def __init__(self): super().__init__(2)\nclass C(A):\n  def __init__(self): self.c = 1\nclass D(B, C): pass\nB()\nD()"
        => "line 5: TypeError: C.__init__() does not accept these arguments";
    stop_iteration: "g = iter([1])\nnext(g)\nnext(g)" => "line 4: StopIteration";
    unhandled_in_generator: "def f():\n  yield 1\n  yield 1 // 0\nfor x in f(): pass" => "line 4: ZeroDivisionError: integer division or modulo by zero";
    nothing_sent: "def f():\n  x = yield 1\n  return x + 1\ng = f()\nnext(g)\ntry: g.send(4)\nexcept StopIteration: pass\nlist(f())" => "line 4: TypeError: unsupported operand type(s) for +: 'NoneType' and 'int'";
    failed_run: "import asyncio\nasync def f():\n  await asyncio.sleep(0)\n  raise ValueError('no')\nasyncio.run(f())" => "line 5: ValueError: no";
    no_event_loop: "import asyncio\nasync def f(): pass\nc = f()\nc.close()\nasyncio.get_running_loop()" => "line 6: RuntimeError: no running event loop";
    unpack_list_too_short: "def f(a, b): return a\nx = [1]\nf(*x)"
        => "line 4: TypeError: f() missing 1 required positional argument: 'b'";
    unpack_list_too_long: "def f(a, b=1): return a\nx = [1, 2, 3]\nf(*x)"
        => "line 4: TypeError: f() takes from 1 to 2 positional arguments but 3 were given";
    unpack_unknown_name: "def f(a, b=1): return a\nd = {'a': 1, 'c': 2}\nf(**d)"
        => "line 4: TypeError: f() got an unexpected keyword argument 'c'";
    unpack_missing_name: "def f(a, *, b): return a\nd = {'a': 1}\nf(**d)"
        => "line 4: TypeError: f() missing 1 required keyword-only argument: 'b'";
    unpack_twice: "def f(a, b=1): return a\nd = {'a': 1}\nf(1, **d)"
        => "line 4: TypeError: f() got multiple values for argument 'a'";
    attribute_of_none: "class A:\n  def __init__(self):\n    self.next = None\na = A()\na.next = A()\nprint(a.next.next.next)"
        => "line 7: AttributeError: 'NoneType' object has no attribute 'next'";
    method_of_none: "class A:\n  def f(self): return 1\nx = None\nif 1 > 2: x = A()\nx.f()"
        => "line 6: AttributeError: 'NoneType' object has no attribute 'f'";
    unset_attribute: "class A:\n  def __init__(self, n):\n    if n: self.v = n\nA(1).v\nprint(A(0).v)"
        => "line 6: AttributeError: 'A' object has no attribute 'v'";
    method_of_other_subclass: "class A: pass\nclass B(A):\n  def go(self): return 1\nfor x in [B(), A()]:\n  x.go()"
        => "line 6: AttributeError: 'A' object has no attribute 'go'";
    order_with_none: "class A:\n  def __lt__(self, o): return NotImplemented\nx = [A(), None]\nprint(x[0] < x[1])"
        => "line 5: TypeError: '<' not supported between instances of 'A' and 'NoneType'";
    negative_len: "class A:\n  def __len__(self): return -1\nprint(len(A()))"
        => "line 4: ValueError: __len__() should return >= 0";
    zero_division: "x = 0\nprint(1 / x)" => "line 3: ZeroDivisionError: division by zero";
    zero_modulo: "x = 0\nprint(1 % x)" => "line 3: ZeroDivisionError: integer modulo by zero";
    zero_step: "x = 0\nfor i in range(1, 2, x):\n  pass"
        => "line 3: ValueError: range() arg 3 must not be zero";
    none_is_not_callable: "f = None\nif 1 > 2: f = len\nf('a')"
        => "line 4: TypeError: 'NoneType' object is not callable";
    unbound_captured: "def f():\n  def g(): return v\n  r = g()\n  v = 1\n  return r\nprint(f())"
        => "line 3: NameError: 'v' is used before it is assigned";
    max_by_key_of_nothing: "xs: list[int] = []\nprint(max(xs, key=lambda v: -v))"
        => "line 3: ValueError: max() iterable argument is empty";
    unbound_local: "def f(a):\n  if a:\n    x = 1\n  return x\nprint(f(0))"
        => "line 5: UnboundLocalError: 'x' is used before it is assigned";
    unbound_global: "def f():\n  return x\nif len('') == 1:\n  x = 1\nprint(f())"
        => "line 3: NameError: 'x' is used before it is assigned";
    unbound_loop_variable: "for i in range(0):\n  pass\nprint(i)"
        => "line 4: NameError: 'i' is used before it is assigned";
    index_error: "x = [1]\nprint(x[1])" => "line 3: IndexError: list index out of range";
    negative_index_error: "x = [1]\nprint(x[-2])" => "line 3: IndexError: list index out of range";
    assignment_index_error: "x = [1]\nx[1] = 2" => "line 3: IndexError: list assignment index out of range";
    pop_empty: "x = [1]\nx.pop()\nx.pop()" => "line 4: IndexError: pop from empty list";
    key_error: "d = {'a': 1}\nprint(d['b'])" => "line 3: KeyError: 'b'";
    pop_key_error: "d = {1: 1}\nd.pop(2)" => "line 3: KeyError: 2";
    delete_index_error: "x = [1]\ndel x[1]" => "line 3: IndexError: list assignment index out of range";
    string_index_error: "x = 'ab'\nprint(x[2])" => "line 3: IndexError: string index out of range";
    remove_missing: "x = ['a']\nx.remove('b')" => "line 3: ValueError: list.remove(x): x not in list";
    index_missing: "x = ['a']\nx.index('b')" => "line 3: ValueError: 'b' is not in list";
    empty_separator: "'a'.split('')" => "line 2: ValueError: empty separator";
    empty_max: "x = [1]\nx.pop()\nmax(x)" => "line 4: ValueError: max() iterable argument is empty";
    dict_changed: "d = {1: 1}\nfor k in d:\n  d[k + 1] = 1"
        => "line 3: RuntimeError: dictionary changed size during iteration";
    unpack_too_few: "x = [1]\na, b = x" => "line 3: ValueError: not enough values to unpack (expected 2, got 1)";
    unpack_too_many: "x = [1, 2, 3]\na, b = x" => "line 3: ValueError: too many values to unpack (expected 2)";
    unpacked_tuple_too_short: "def f(xs):\n  a, b = tuple(xs)\nf([1])" => "line 3: ValueError: not enough values to unpack (expected 2, got 1)";
    tuple_index_error: "x = (1, 2)\nfor i in range(3):\n  y = x[i]" => "line 4: IndexError: tuple index out of range";
    tuple_key_error: "d = {(1, 'a'): 2}\nd[2, 'a']" => "line 3: KeyError: (2, 'a')";
    bad_format: "x = 1.5\nf'{x:d}'" => "line 3: ValueError: Unknown format code 'd' for object of type 'float'";
    bad_format_spec: "f'{1:abc}'" => "line 2: ValueError: Invalid format specifier 'abc' for object of type 'int'";
    bad_string_format: "f\"{'a':+}\"" => "line 2: ValueError: Sign not allowed in string format specifier";
    bad_int: "int(' 4x')" => "line 2: ValueError: invalid literal for int() with base 10: ' 4x'";
    bad_float: "float('1_.5')" => "line 2: ValueError: could not convert string to float: '1_.5'";
    end_of_input: "input()" => "line 2: EOFError: EOF when reading a line";
    bad_chr: "chr(-1)" => "line 2: ValueError: chr() arg not in range(0x110000)";
    bad_ord: "ord('ab')" => "line 2: TypeError: ord() expected a character, but string of length 2 found";
    round_nan: "round(float('nan'))" => "line 2: ValueError: cannot convert float NaN to integer";
    no_inverse: "pow(2, -1, 4)" => "line 2: ValueError: base is not invertible for the given modulus";
    negative_shift: "x = -1\n1 << x" => "line 3: ValueError: negative shift count";
    zero_slice_step: "x = 0\n[1][::x]" => "line 3: ValueError: slice step cannot be zero";
    unpack_rest_too_few: "x = [1]\na, *b, c = x"
        => "line 3: ValueError: not enough values to unpack (expected at least 2, got 1)";
    substring_missing: "'abc'.index('z')" => "line 2: ValueError: substring not found";
    percent_too_few: "'%d %d' % (1,)" => "line 2: TypeError: not enough arguments for format string";
    percent_too_many: "'%d' % (1, 2)" => "line 2: TypeError: not all arguments converted during string formatting";
    percent_wrong_type: "'%d' % 'a'" => "line 2: TypeError: %d format: a real number is required, not str";
    percent_unknown: "'%q' % 1" => "line 2: ValueError: unsupported format character 'q' (0x71) at index 1";
    percent_key: "'%(a)s' % {'b': 1}" => "line 2: KeyError: 'a'";
    deleted_local: "def f(x):\n  if x: del x\n  return x\nf(0)\nf(1)"
        => "line 4: UnboundLocalError: 'x' is used before it is assigned";
    deleted_global: "x = 'a' * 2\ndef f():\n  global x\n  del x\nf()\nprint(x)"
        => "line 7: NameError: 'x' is used before it is assigned";
    deleted_twice: "x = 'a' * 2\nfor i in range(2):\n  del x" => "line 4: NameError: 'x' is used before it is assigned";
    raised: "def f():\n  raise ValueError('bad')\nf()" => "line 3: ValueError: bad";
    raised_outside: "def f():\n  raise\nf()" => "line 3: RuntimeError: No active exception to reraise";
    raised_with_list: "xs = ['a', 'b']\nraise ValueError(*xs)" => "line 3: ValueError: ('a', 'b')";
    raised_system_error: "raise OSError(2, 'gone', 'a.txt')" => "line 2: FileNotFoundError: [Errno 2] gone: 'a.txt'";
    unsupported_file: "import sys\nsys.stdout.read()" => "line 3: io.UnsupportedOperation: not readable";
    raised_without_text: "raise ValueError" => "line 2: ValueError";
    raised_custom: "class E(Exception):\n  def __str__(self): return 'text'\nraise E(1)" => "line 4: E: text";
    failed_assert: "assert 1 > 2, 'math'" => "line 2: AssertionError: math";
    // The same in programs that can catch errors.
    not_caught: "try:\n  raise KeyError('x')\nexcept ValueError:\n  pass" => "line 3: KeyError: 'x'";
    not_caught_builtin: "def f(x): return [x][x]\ntry:\n  f(0)\nfinally:\n  f(1)"
        => "line 2: IndexError: list index out of range";
    raised_again: "try:\n  [1][1]\nexcept IndexError:\n  raise" => "line 3: IndexError: list index out of range";
    raise_none: "e = ValueError()\nif len('') == 0: e = None\ntry:\n  raise e\nexcept ValueError:\n  pass"
        => "line 5: TypeError: exceptions must derive from BaseException";
    failing_text: "class E(Exception):\n  def __str__(self): raise ValueError()\ntry:\n  raise E()\nexcept ValueError:\n  pass"
        => "line 5: E: <exception str() failed>";
    exit_with_text: "raise SystemExit('bye')" => "bye";
    sort_with_none: "class A:\n  def __lt__(self, o): return True\nx = [A(), None]\nx.sort()"
        => "line 5: TypeError: '<' not supported between instances of 'NoneType' and 'A'";
    sorted_tuples_with_none: "class A:\n  def __lt__(self, o): return NotImplemented\nx = [(1, None), (1, A())]\nsorted(x)"
        => "line 5: TypeError: '<' not supported between instances of 'A' and 'NoneType'";
    uncaught_recursion: "def f(n):\n  if n < 0:\n    return 0\n  return 1 + f(n + 1)\ntry:\n  f(0)\nfinally:\n  pass"
        => "line 5: RecursionError: maximum recursion depth exceeded";
    endless_recursion: "def f(n):\n  if n < 0:\n    return 0\n  return 1 + f(n + 1)\nprint(f(0))"
        => "RecursionError: maximum recursion depth exceeded";
}

#[test]
fn exit_codes() {
    for (argument, code) in [("3", 3), ("", 0), ("None", 0)] {
        for prefix in ["", "try: pass\nfinally: pass\n"] {
            let source = format!("{prefix}print('start')\nraise SystemExit({argument})\n");
            assert_eq!(run(&source, true), ("start\n".into(), "".into(), code), "{source}");
        }
    }
}

#[test]
fn input_reads_lines() {
    let source = "n = int(input('n? '))\nprint(sum([int(input()) for i in range(n)]), [input('> ')], [input()])\n";
    let (stdout, stderr, code) = run_with(source, "2\n3\r\n 4 \n\né end", true);
    assert_eq!((stdout.as_str(), stderr.as_str(), code), ("n? > 7 [''] ['é end']\n", "", 0));
}

#[test]
fn large_output_is_complete() {
    let (stdout, _, _) = run("for i in range(100000):\n  print(i)\n", false);
    assert_eq!(stdout, (0..100000).map(|i| format!("{i}\n")).collect::<String>());
}

fn error(source: &str) -> String {
    // The compiler runs with a larger stack than tests have.
    let compile = || match compile_to_ir(source) {
        Err(e) => format!("{}:{} {}", e.pos.line, e.pos.col, e.message),
        Ok(_) => panic!("compiled without an error"),
    };
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new().stack_size(16 << 20).spawn_scoped(scope, compile);
        worker.expect("a thread starts").join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

#[test]
fn generator_errors() {
    assert_eq!(error("async def f():\n  yield 1\n  return 2\n"), "3:3 'return' with value in async generator");
    assert_eq!(error("async def f():\n  yield from [1]\n"), "2:3 'yield from' inside an async function");
    assert_eq!(error("async def f():\n  yield 1\nfor x in f(): pass\n"), "3:10 only 'async for' can go through an asynchronous generator");
    assert_eq!(error("def f():\n  return [x async for x in y]\n"), "2:13 'async for' outside an async function");
    assert_eq!(error("def f():\n  async with x: pass\n"), "2:3 'async with' outside an async function");
    let run = |body: &str| format!("import asyncio\nasync def f():\n  {body}\nasyncio.run(f())\n");
    assert_eq!(error(&run("async for x in [1]: pass")), "3:18 'async for' needs an object with __aiter__, not list[int]");
    assert_eq!(error(&run("await 5")), "3:3 cannot await int");
    assert_eq!(error("next([1])\n"), "1:6 next() needs an iterator, not list[int]; use iter() to get one");
    assert_eq!(error("def f(): yield 1\nprint(len(f()))\n"), "2:7 len() does not support iterator[int] here");
    assert_eq!(error("asyncio.run(5)\n"), "1:1 name 'asyncio' is not defined");
    assert_eq!(error("import asyncio\nasyncio.run(5)\n"), "2:8 in this call of a library function: a coroutine was expected, not int");
    assert!(error("import asyncio\nasyncio.open_connection('a', 1)\n").contains("'asyncio.open_connection' is not supported yet"));
    assert_eq!(error("import asyncio as aio\nasyncio.run(5)\n"), "2:1 name 'asyncio' is not defined");
    assert_eq!(error("import asyncio as aio\nprint(aio)\n"), "2:7 'aio' is a module, which can only be used as in 'aio.something'");
    assert_eq!(error("import asyncio as aio\naio.run = 5\n"), "2:1 'asyncio.run' cannot be changed");
}

#[test]
fn function_value_errors() {
    assert_eq!(error("x = 5\nx()\n"), "2:1 this is int, which cannot be called");
    assert_eq!(error("m = super\n"), "1:5 function 'super' can only be called, not used as a value");
    assert_eq!(error("def f(): return 1\nf()\nprint(f.x)\n"), "3:8 function has no attribute 'x', and nothing assigns it");
    assert_eq!(error("len.x = 1\n"), "1:1 'len' cannot have the attribute 'x', because it is not a function written in Python");
    assert_eq!(error("def f(): return 1\nf()\ndel f.x\n"), "3:1 cannot delete the attribute 'x' of a function");
    assert_eq!(error("def f(): return 1\ndef g(): f.b = 1\nf()\ng()\nf.a = 2\nprint(f.__dict__)\n"),
        "6:8 the order of the attributes in __dict__ of 'f' depends on how the program runs; assign them one after the other, next to the function");
    assert_eq!(error("f = len\nprint(isinstance(1, f))\n"), "2:21 'len' is not a class");
    assert_eq!(error("for i in range(3):\n  f = lambda: 1\n  f.n = i\nprint(f.n)\n"), "2:7 a lambda in a loop outside of functions cannot have attributes");
    assert_eq!(error("f = [1].foo\n"), "1:8 list[int] has no attribute 'foo'");
    assert_eq!(error("sorted([1, 2], key=lambda v: None)\n"), "1:20 the key is None, which has no order");
    assert_eq!(error("def f():\n  def g(a): return a\n  g(1, 2)\nf()\n"), "3:3 'g' takes 1 argument(s), got 2");
    assert_eq!(
        error("def f():\n  nonlocal q\n  q = 1\nf()\n"),
        "1:1 no variable 'q' for 'nonlocal' in the functions around this one"
    );
    assert_eq!(error("class A:\n  @len\n  def f(self): pass\n"), "2:4 len() does not support function here");
}

/// What `__del__` raises goes no further, and it also runs after an error that nothing catches.
#[test]
fn errors_and_finalizers() {
    let class = "class A:\n  def __init__(self, n): self.n = n\n  def __del__(self):\n    print('del', self.n)\n    if self.n == 1: raise ValueError('in del')\n";
    let source = format!("{class}a = A(1)\ndel a\nprint('on')\ndef f():\n  b = A(2)\n  raise KeyError(3)\nc = A(4)\nf()\n");
    let (stdout, stderr, code) = run(&source, true);
    assert_eq!((stdout.as_str(), code), ("del 1\non\ndel 2\ndel 4\n", 1));
    assert!(stderr.starts_with("Exception ignored in: <function A.__del__ at 0x"), "{stderr}");
    assert!(stderr.contains("ValueError: in del\nTraceback"), "{stderr}");
    assert!(stderr.ends_with("KeyError: 3"), "{stderr}");
}

/// Classes of several calls that still share a variable are no silent mistake.
#[test]
fn warnings_about_shared_class_variables() {
    let warnings = |source: &str| compile_to_ir(source).unwrap().1;
    let shared = |function: &str, class: &str, variable: &str| {
        format!("each call of '{function}' makes another class '{function}.<locals>.{class}' in Python, but here they all share its variable '{variable}'; keep it in the objects instead")
    };
    let class = "def make(n):\n  class C:\n    tag = n\n    @classmethod\n    def get(cls): return cls.tag\n  return C()\n";
    assert_eq!(warnings(&format!("{class}a, b = make(1), make(2)\nprint(a.get())\n")), [format!("line 2: {}", shared("make", "C", "tag"))]);
    assert_eq!(warnings(&format!("{class}for i in range(2): print(make(i).get())\n")), [format!("line 2: {}", shared("make", "C", "tag"))]);
    // This runs only once.
    assert!(warnings(&format!("{class}print(make(1).get())\n")).is_empty());
    // These have variables of their own.
    let own = "def make(n):\n  class C:\n    tag = n\n    def get(self): return type(self).tag\n  return C()\na, b = make(1), make(2)\nprint(a.get(), b.get())\n";
    assert!(warnings(own).is_empty());
    assert_eq!(run(own, true), ("1 2\n".into(), String::new(), 0));
    let data = "from dataclasses import dataclass\ndef make(n):\n  @dataclass\n  class C:\n    x: int = n\n  return C()\nprint(make(1), make(2))\n";
    assert_eq!(warnings(data), [format!("line 3: {}", shared("make", "C", "x"))]);
}

/// Functions that wrap each other need only so many specializations.
#[test]
fn endless_wrapping() {
    let recursive = "def pw(x, n):\n  def go(f, k):\n    return f(x) if k == 0 else go(lambda v: f(v) + 1, k - 1)\n  return go(lambda v: v, n)\nprint(pw(1, 50))\n";
    assert_eq!(run(recursive, true), ("51\n".into(), String::new(), 0));
    let looped = "def compose(f, g): return lambda x: f(g(x))\nf = lambda x: x\nfor i in range(20): f = compose(f, lambda x: x + 1)\nprint(f(0))\n";
    assert_eq!(run(looped, true), ("20\n".into(), String::new(), 0));
}

#[test]
fn class_errors() {
    let class = "class A:\n  def __init__(self, n): self.n = n\n  def f(self): return 1\n";
    let error_in = |line: &str| error(&format!("{class}{line}\n"));
    assert_eq!(error_in("A(1).z"), "4:5 'A' has no attribute 'z', and nothing assigns it");
    assert_eq!(error_in("A(1).z()"), "4:5 'A' has no method 'z'");
    assert_eq!(error_in("A()"), "4:1 'A.__init__' takes 1 argument(s), got 0");
    assert_eq!(error_in("A(1) < A(2)"), "4:8 cannot compare A with A, because '__lt__' is not defined");
    assert_eq!(error_in("A(1) + 1"), "4:6 unsupported operand types for +: A and int");
    assert!(error_in("g = A(1).f\ng.x").contains("function has no attribute 'x'"));
    assert_eq!(error_in("print(1 is 1)"), "4:7 use == to compare int with int");
    assert_eq!(error("class A(B): pass\n"), "1:1 the base class 'B' is not defined before this class");
    assert_eq!(error("a = A()\nclass A: pass\n"), "1:5 'A' is used before it is defined");
    assert_eq!(error("class A:\n  def __length_hint__(self): return 1\n"), "2:3 the special method '__length_hint__' is not supported yet");
    let meta = "class M(type):\n  def __new__(mcs, name, bases, space):\n";
    assert_eq!(error(&format!("{meta}    space.pop('x')\n    return super().__new__(mcs, name, bases, space)\nclass A(metaclass=M): x = 1\n")),
        "3:10 a metaclass can only change the namespace of a class with 'namespace[\"name\"] = value' in '__new__'");
    assert_eq!(error(&format!("{meta}    return super().__new__(mcs, name + 'x', bases, space)\nclass A(metaclass=M): pass\n")),
        "3:19 here, '__new__' can only pass on the name, base classes and namespace that it got");
    assert_eq!(error("class M(type): pass\nA = M('A', (), {})\n"), "2:5 calling a metaclass to make a class is not supported; use a 'class' statement");
    assert_eq!(error("class M(type):\n  def __getattr__(cls, name): return 1\nclass A(metaclass=M): pass\n"),
        "2:3 the special method '__getattr__' of a metaclass is not supported");
    assert_eq!(error("class A:\n  def __str__(self): return 5\nA()\n"), "2:3 'A.__str__' must return str, not int");
    assert_eq!(error("class A:\n  def __eq__(self, o): return True\nd = {A(): 1}\n"),
        "3:6 A cannot be a dict key, because its class defines __eq__ but not __hash__");
}

#[test]
fn class_member_errors() {
    let class = "class A:\n  @property\n  def x(self): return 1\n  @staticmethod\n  def f(a): return a\n";
    let error_in = |line: &str| error(&format!("{class}{line}\n"));
    assert_eq!(error_in("A().x = 5"), "6:1 the property 'x' of 'A' cannot be assigned, because it has no setter");
    assert_eq!(error_in("a = A()\na.x, b = 1, 2"), "7:2 the property 'x' of 'A' cannot be assigned, because it has no setter");
    assert_eq!(error_in("del A().x"), "6:1 the property 'x' of 'A' cannot be deleted, because it has no deleter");
    assert_eq!(error_in("A.y = 1\ndel A.f"), "7:6 the class variable 'f' of 'A' cannot be deleted");
    assert_eq!(error_in("del A.f"), "6:6 the class variable 'f' of 'A' cannot be deleted");
    assert_eq!(error_in("A().x()"), "6:4 this is int, which cannot be called");
    assert_eq!(error_in("A.f(1, 2)"), "6:2 'A.f' takes 1 argument(s), got 2");
    assert_eq!(error_in("print(A.y)"), "6:8 class 'A' has no variable 'y'");
    assert_eq!(error_in("A()()"), "6:1 'A' has no method '__call__'");
    assert_eq!(error_in("for i in A(): pass"), "6:10 cannot iterate over A, because it has no '__iter__'");
    assert_eq!(error("class A: pass\nclass B(A): pass\nclass C(A, B): pass\n"),
        "3:1 the base classes of 'C' contradict each other about their order");
    assert_eq!(error("class A:\n  def __hash__(self): return 'x'\nd = {A(): 1}\n"), "2:3 'A.__hash__' must return int, not str");
    assert_eq!(error("class A:\n  def __iter__(self): return A()\nfor x in A(): pass\n"),
        "3:10 '__iter__' returns an object of 'A', which has no '__next__'");
    assert_eq!(error("a = 1 @ 2\n"), "1:7 unsupported operand types for @: int and int");
}

#[test]
fn attribute_builtin_errors() {
    let error_in = |line: &str| error(&format!("class A: pass\na = A()\nn = 'x'\n{line}\n"));
    let form = "setattr() is only supported as in setattr(object, \"name\", value)";
    assert_eq!(error_in("setattr(*[a, 'x', 1])"), "4:1 TypeError: setattr() does not accept these arguments");
    for call in ["setattr(a, 'x')", "setattr(a, 'x', value=1)"] {
        assert_eq!(error_in(call), format!("4:1 {form}"));
    }
    assert_eq!(error_in("y = setattr(a, n, 1)"), "4:5 setattr is only supported as a statement of its own");
    assert_eq!(error_in("getattr(a, 5)"), "4:12 TypeError: attribute name must be string, not 'int'");
    for change in ["b['q'] = 1", "b['q'] += 1", "del b['q']", "b.update(q=1)"] {
        assert!(error_in(&format!("b = a.__dict__\n{change}")).contains("this variable holds a copy of '__dict__'"), "{change}");
    }
    for name in ["a b", "class", "", "\u{fb01}", "__class__"] {
        assert_eq!(error_in(&format!("setattr(a, '{name}', 1)")), format!("4:12 setattr() does not support the name {name:?}"));
    }
    assert_eq!(error_in("y = setattr(a, 'x', 1)"), "4:5 setattr() is only supported as a statement of its own");
    assert_eq!(error_in("f = lambda: setattr(a, 'x', 1)"), "4:13 setattr() is only supported as a statement of its own");
    assert_eq!(error_in("getattr(a, 'x', default=1)"), "4:1 getattr() is only supported as in getattr(object, \"name\")");
    assert_eq!(error_in("hasattr(a)"), "4:1 TypeError: hasattr() does not accept these arguments");
    assert_eq!(run("class A: pass\na = A()\nn = 'x'\nprint(hasattr(a, n))\n", true), ("False\n".into(), "".into(), 0));
    assert_eq!(error_in("import math\nhasattr(math, 'zz')"), "5:1 whether the module 'math' has 'zz' is not known here");
}

#[test]
fn path_of_the_file() {
    let source = "import os, other\nprint(os.path.isabs(__file__), os.path.exists(__file__), os.path.basename(__file__))\nprint(other.path())\n";
    let (_dir, mut sources) = folder(&[("main.py", source), ("other.py", "import os\ndef path(): return os.path.basename(__file__)\n")]);
    assert_eq!(run_files(&mut sources, "", true), ("True True main.py\nother.py\n".into(), "".into(), 0));
}

#[test]
fn vars_and_dir_errors() {
    let class = "class A:\n  def __init__(self):\n    self.x = 1\n    self.y = 2\na = A()\n";
    assert!(error(&format!("{class}v = vars(a)")).starts_with("6:5 vars() can only be used at once here"));
    assert!(error("vars()").starts_with("1:1 vars() without an argument is not possible"));
    assert!(error("dir()").starts_with("1:1 dir() without an argument is not possible"));
    assert!(error("print(vars(5))").ends_with("vars() argument must have __dict__ attribute, which int has not"));
    // The attribute would come last in Python.
    assert_eq!(run(&format!("{class}del a.x\na.x = 3\nprint(vars(a))"), true), ("{'y': 2, 'x': 3}\n".into(), String::new(), 0));
    // Other code adds an attribute before __init__ has ended.
    let passed = "class A:\n  def __init__(self):\n    setup(self)\n    self.y = 2\ndef setup(a): a.x = 1\nprint(vars(A()))";
    assert_eq!(run(passed, true), ("{'x': 1, 'y': 2}\n".into(), String::new(), 0));
    let branches = "class A:\n  def __init__(self, n):\n    if n:\n      self.x = 1\n      self.y = 2\n    else:\n      self.y = 1\n      self.x = 2\nprint(vars(A(1)), vars(A(0)))";
    assert_eq!(run(branches, true), ("{'x': 1, 'y': 2} {'y': 1, 'x': 2}\n".into(), String::new(), 0));
    assert_eq!(error("class A:\n  n: int\nprint(dir(A()))"), "3:7 dir() does not support 'A'");
    assert_eq!(error("class A[T]: pass\nprint(dir(A()))"), "2:7 dir() does not support 'A'");
}

/// `object.__dict__` is a copy. Changing it would not change the object, so that is an error.
#[test]
fn changed_copies_of_dict() {
    let changes = [
        "d['x'] = 5", "d['x'] += 5", "del d['x']", "d.update({'x': 3})", "d.update(x=3)", "d.pop('x')", "d.pop('x', 0)", "d.setdefault('z', 3)",
        "d.clear()", "d |= {'x': 2}", "d.popitem()", "f = d.update; f({'x': 2})", "d['x'], other = 4, 5",
    ];
    let mut source = String::from("class P:\n  def __init__(self): self.x = 1; self.y = 2\n  def fields(self): return self.__dict__\np = P()\n");
    for (i, change) in changes.iter().enumerate() {
        source += &format!("def change{i}(d): {change}\ntry: change{i}(p.fields())\nexcept TypeError as e: print(e)\n");
    }
    source += "print(p.fields())\n";
    let message = "this copy of __dict__ cannot be changed; change the object or use dict(obj.__dict__)\n";
    assert_eq!(run(&source, true), (message.repeat(changes.len()) + "{'x': 1, 'y': 2}\n", String::new(), 0));
}

#[test]
fn local_class_errors() {
    assert_eq!(error("def f():\n  n = 0\n  class A:\n    def g(self): return n\n  if (n := 1): pass\n  return A().g()\nf()\n"),
        "4:5 a method cannot use the variable 'n' of a function around its class, because it can change after the class is defined; keep it in an object or a list");
    assert_eq!(error("def f():\n  global A\n  class A: pass\nf()\n"),
        "3:3 'A' is the name of a class and of something else in this function, which is not supported");
    assert_eq!(error("def f(x):\n  class A:\n    @staticmethod\n    def g(): return x\n  return A.g()\nf(1)\n"),
        "3:5 only methods that get an object can use the variable 'x' of a function around their class");
}

#[test]
fn not_implemented_errors() {
    assert_eq!(error("def f(): return NotImplemented\nf()\n"),
        "1:17 NotImplemented can only be returned by the methods for operators and comparisons");
    assert_eq!(error("class A:\n  def __eq__(self, o):\n    try: return NotImplemented\n    finally: pass\nA() == A()\n"),
        "3:17 'return NotImplemented' in a 'try' or 'with' block is not supported yet");
}

#[test]
fn exception_errors() {
    assert_eq!(error("raise 5\n"), "1:7 only exceptions can be raised, not int");
    assert_eq!(error("class A: pass\nraise A()\n"), "2:7 only exceptions can be raised, not A");
    assert_eq!(error("raise\n"), "1:1 'raise' without an exception can only be used in an 'except' block");
    assert_eq!(error("try: pass\nexcept Foo: pass\n"), "2:8 'Foo' is not an exception class");
    assert_eq!(error("class A: pass\ntry: pass\nexcept (ValueError, A): pass\n"), "3:21 'A' is not an exception class");
    assert_eq!(error("try: pass\nexcept ValueError as e: pass\nprint(e)\n"), "3:7 name 'e' is not defined");
    assert_eq!(error("with 5: pass\n"), "1:6 'with' needs an object with __enter__ and __exit__, not int");
    assert_eq!(error("class A: pass\nwith A(): pass\n"), "2:6 'A' has no method '__enter__'");
    assert_eq!(error("raise OSError('x', 2)\n"), "1:15 argument 1 of an OSError must be an int here, not str");
    assert_eq!(error("def f():\n  raise ValueError from 5\nf()\n"), "2:25 only an exception or None can follow 'from', not int");
    assert_eq!(error("x = 5\ntry: pass\nexcept x: pass\n"), "3:8 'except' needs an exception class or a tuple of them, not int");
    assert_eq!(error("class A: pass\nx = (KeyError, A)\ntry: pass\nexcept x: pass\n"), "4:8 'A' is not an exception class");
    assert_eq!(error("x = (KeyError, OSError)\ntry: pass\nexcept (x, ValueError): pass\n"),
        "3:9 'except' needs an exception class or a tuple of them, not tuple[function, function]");
    assert_eq!(error("e = ValueError()\ne.args = 5\n"), "2:1 the attribute 'args' must be a tuple here, not int");
    assert_eq!(error("raise ValueError(text='x')\n"), "1:7 'ValueError' takes no arguments with names");
}

#[test]
fn programs_that_catch_nothing_have_no_checks() {
    let checks = |source: &str| {
        let (module, _) = compile_to_ir(source).unwrap();
        module.to_string().contains("CHECK_RAISED")
    };
    assert!(!checks("def f(x):\n  raise ValueError\nf(1)\n"));
    assert!(checks("def f(x):\n  raise ValueError\ntry: f(1)\nexcept ValueError: pass\n"));
}

/// `hasattr` and the like catch errors, also in a program that does not.
#[test]
fn questions_about_unset_attributes() {
    let class = "class A:\n  def __init__(self, n):\n    self.x = 1\n    if n: self.y = 2\na = A(0)\n";
    for (asked, answer) in [
        ("hasattr(a, 'y')", "False"),
        ("getattr(a, 'y', 5)", "5"),
        ("vars(a)", "{'x': 1}"),
        ("[n for n in dir(a) if n[0] != '_']", "['x']"),
    ] {
        let source = format!("{class}print({asked})\n");
        assert_eq!(run(&source, true), (format!("{answer}\n"), "".into(), 0), "{asked}");
    }
    let stops = "def f(): return next(it)\nit = iter([1, 2])\nprint(list(iter(f, 9)), list(zip(*[iter([1]), iter([2, 3])])))\n";
    assert_eq!(run(stops, true), ("[1, 2] [(1, 2)]\n".into(), "".into(), 0));
}

/// The library mentions exceptions, but that alone must not cost anything.
#[test]
fn programs_without_objects_have_no_classes() {
    let classes = |source: &str| {
        let (module, _) = compile_to_ir(source).unwrap();
        module.to_string().contains("py_class_define")
    };
    assert!(!classes("x = '42'\nprint(int(x), [1][0])\n"));
    assert!(!classes("def f(x):\n  return x + 1\nprint(f(1))\n"));
    assert!(classes("raise ValueError('no')\n"));
    assert!(classes("try: print(1)\nexcept ValueError: pass\n"));
    assert!(classes("class A: pass\nprint(A() is None)\n"));
}

#[test]
fn argument_errors() {
    let call = |source: &str| error(&format!("def f(a, b=1, *, c=2): return a\ndef g(*r, **k): return len(k)\n{source}\n"));
    assert_eq!(call("f()"), "3:1 'f' takes 1 to 2 argument(s), got 0");
    assert_eq!(call("f(1, 2, 3)"), "3:1 'f' takes 1 to 2 argument(s), got 3");
    assert_eq!(call("f(b=2)"), "3:1 'f' needs a value for 'a'");
    assert_eq!(call("f(1, a=2)"), "3:8 'f' gets two values for 'a'");
    assert_eq!(call("f(1, d=2)"), "3:8 'f' has no parameter 'd'");
    assert_eq!(call("f(*5)"), "3:3 '*' in a call needs a tuple or a list, not int");
    assert_eq!(call("f(**5)"), "3:5 '**' in a call needs a dict with strings as keys, not int");
    assert_eq!(error("def f(a, /): return a\nf(a=1)\n"), "2:1 'f' needs a value for 'a'");
    assert_eq!(error("class A:\n  def __init__(self, n=1): self.n = n\nA(m=2)\n"), "3:5 'A.__init__' has no parameter 'm'");
}

#[test]
fn type_errors() {
    assert_eq!(error("print(1 + 'a')\n"), "1:9 unsupported operand types for +: int and str");
    assert_eq!(error("print(1 < 'a')\n"), "1:11 cannot compare int with str");
    assert_eq!(error("print(y)\n"), "1:7 name 'y' is not defined");
    assert_eq!(error("f(1)\n"), "1:1 function 'f' is not defined");
    assert_eq!(error("f()\ndef f():\n  pass\n"), "1:1 'f' is called before it is defined");
    assert_eq!(error("def f(a):\n  pass\nf()\n"), "3:1 'f' takes 1 argument(s), got 0");
    assert_eq!(error("x = None\nprint(x + 1)\n"), "2:9 unsupported operand types for +: None and int");
    assert_eq!(error("def f():\n  return f()\nf()\n"),
        "2:10 cannot infer what 'f' returns; does it always call itself?");
    assert_eq!(error("def f():\n  x = x + 1\nf()\n"), "2:7 cannot infer the type of 'x'");
}

/// A variable, a result and the items of a container can have several types.
#[test]
fn types_can_be_mixed() {
    let shows = |source: &str, shown: &str| {
        assert_eq!(run(source, true), (format!("{shown}\n"), String::new(), 0), "{source}");
    };
    shows("x = 0\nx = 1.5\nprint(x)\n", "1.5");
    shows("x = 'a'\nfor i in range(2): x = i\nprint(x + 1)\n", "2");
    shows("def f(a):\n  if a:\n    return 1\nx = 'a'\nx = f(1)\nprint(x)\n", "1");
    shows("def f(n):\n  try:\n    return 1 // n\n  except ZeroDivisionError:\n    return 'a'\nprint(f(1), f(0))\n", "1 a");
    shows("x = []\ny = x\ny.append(1)\nx.append('a')\nprint(y)\n", "[1, 'a']");
    shows("d = {1: 'a', 'b': 2}\nd['c'] = None\nprint(d, d.get(5, 2.5))\n", "{1: 'a', 'b': 2, 'c': None} 2.5");
    shows("class A:\n  def __init__(self, n): self.n = n\na = A(1); a.n += 0.5; print(a.n); a.n = 'x'; print(a.n)\n", "1.5\nx");
    shows("a, *b = 1, 2, 'x'\nprint(a, b)\n", "1 [2, 'x']");
    shows("t = (1, 'a')\ni = 1\nfor x in t: print(x, t[i])\n", "1 a\na a");
    shows("def g(*r, **k): return k\nprint(g(a=1, b='x'))\n", "{'a': 1, 'b': 'x'}");
    shows("f = lambda a: a\nif len('abcd') > 3: f = lambda a: str(a) + '!'\nprint(f(1))\n", "1!");
    shows("x = 'a b'.split()\nx.append(1)\nprint(x)\n", "['a', 'b', 1]");
}

/// What a value of several types cannot do shows when the program runs.
#[test]
fn mixed_types_fail_like_in_python() {
    let fails = |line: &str, message: &str| {
        let (_, stderr, code) = run(&format!("x = [1, 'a', None, [2]]\ni = len(x) - 3\n{line}\n"), true);
        assert_eq!((stderr.as_str(), code), (format!("line 3: {message}").as_str(), 1), "{line}");
    };
    fails("x[i] + 1", "TypeError: can only concatenate str (not \"int\") to str");
    fails("x[i - 1] + x[i]", "TypeError: unsupported operand type(s) for +: 'int' and 'str'");
    fails("x[i + 1] + 1", "TypeError: unsupported operand type(s) for +: 'NoneType' and 'int'");
    fails("x[i - 1].upper()", "AttributeError: 'int' object has no attribute 'upper'");
    fails("len(x[i - 1])", "TypeError: object of type 'int' has no len()");
    fails("x[i][0] = 'b'", "TypeError: 'str' object does not support item assignment");
    fails("for y in x[i - 1]: pass", "TypeError: 'int' object is not iterable");
    fails("x[i] < x[0]", "TypeError: '<' not supported between instances of 'str' and 'int'");
    // What no type can do is still found by the compiler.
    assert!(error("x = [1, 'a']\nx[0].nope()\n").contains("nope"));
    assert!(error("x = [1, 'a']\nx[0] @ 2\n").contains("unsupported operand types for @"));
}

/// These are never freed, see `docs/ARCHITECTURE.md`.
#[test]
fn containers_in_themselves() {
    let source = "a = [1]\na.append(a)\nprint(a, a[1][1][0], a == a, a in a)\nd = {'k': 1}\nd['self'] = d\nprint(d)\n";
    let equal = "b = [1]\nb.append(b)\ntry: print(a == b)\nexcept RecursionError as e: print(e)\n";
    let output = "[1, [...]] 1 True True\n{'k': 1, 'self': {...}}\nmaximum recursion depth exceeded in comparison\n";
    assert_eq!(run(&format!("{source}{equal}"), false).0, output);
}

#[test]
fn list_type_errors() {
    assert_eq!(error("x = [1]\nx['a'] = 1\n"), "2:3 indices must be int, not str");
    assert_eq!(error("for c in 123:\n  pass\n"), "1:10 cannot iterate over int");
}

#[test]
fn dict_type_errors() {
    assert_eq!(error("d = {[1]: 2}\n"), "1:6 list[int] cannot be a dict key, because it can change");
    assert_eq!(error("d = {1: 1}\nfor k, v in d:\n  pass\n"),
        "2:5 cannot unpack int");
    assert_eq!(error("x = 'abc'.startswith((1, 'a'))\n"), "1:23 expected a tuple of str here, found int in it");
    assert_eq!(error("x = 'abc'.translate('x')\n"), "1:21 translate() needs a dict like that from str.maketrans(), not str");
    assert_eq!(error("x = 'abc'\nx[0] = 'b'\n"), "2:1 strings cannot be changed");
    assert_eq!(error("x = [i for i in range(3)]\nprint(i)\n"), "2:7 name 'i' is not defined");
}

#[test]
fn tuple_type_errors() {
    assert_eq!(error("a, b = 1, 2, 3\n"), "1:1 cannot unpack 3 values into 2 targets");
    assert_eq!(error("t = (1, 2)\nt[0] = 3\n"), "2:1 tuples cannot be changed");
    assert_eq!(error("t = (1, 2)\nt[2]\n"), "2:3 a tuple of 2 items has no item 2");
    assert_eq!(error("d = {(1, [2]): 3}\n"), "1:7 tuple[int, list[int]] cannot be a dict key, because it can change");
    assert_eq!(error("x = f'{[1]:>5}'\n"), "1:8 list[int] does not support formats; convert it with str() first");
    // Would need an endless number of specializations.
    assert!(error("def f(x, n):\n  if n:\n    f([x], n - 1)\nf(1, 5)\n").contains("nested too deeply"));
    assert!(error("def f(x, n):\n  if n:\n    f((x, 1), n - 1)\nf(1, 5)\n").contains("nested too deeply"));
}

#[test]
fn everyday_type_errors() {
    assert_eq!(error("x = 1.5 << 1\n"), "1:9 unsupported operand types for <<: float and int");
    assert_eq!(error("a, *b, c = (1,)\n"), "1:1 cannot unpack 1 values into at least 2 targets");
    assert_eq!(error("frozenset([1]).add(2)\n"), "1:15 frozenset[int] has no method 'add'");
    assert_eq!(error("{frozenset([1])}.add({1})\n"), "1:22 set[int] cannot be in a set, because it can change");
    assert_eq!(error("{1} in {frozenset([1]): 2}\n"), "1:1 set[int] cannot be a dict key, because it can change");
    assert_eq!(error("x = [1]\ntuple(x)[0] = 2\n"), "2:1 tuples cannot be changed");
    assert_eq!(error("'a'.nope()\n"), "1:4 method 'nope' of str with 0 argument(s) is not supported yet");
    assert_eq!(error("(x := 1) + (x := 'a')\n"), "1:10 unsupported operand types for +: int and str");
    assert_eq!(error("[i := 0 for i in range(3)]\n"), "1:2 ':=' cannot assign to 'i' here");
    assert_eq!(error("print(*nope(1))\n"), "1:8 function 'nope' is not defined");
}

#[test]
fn functions_are_specialized_per_argument_types() {
    let (module, _) = compile_to_ir("def f(a):\n  return a\nf(1)\nf(2)\nf(1.5)\n").unwrap();
    assert_eq!(module.functions.iter().filter(|f| f.name == "f").count(), 2);
}

#[test]
fn uncalled_functions_are_reported() {
    let (_, warnings) = compile_to_ir("def f(a):\n  return a\n").unwrap();
    assert_eq!(warnings, ["line 1: function 'f' is never called, so it was not type-checked or compiled"]);
}

#[test]
fn system_module() {
    let source = include_str!("programs/system_module.py");
    let input = include_str!("programs/system_module.in").replace("\r\n", "\n");
    let expected = include_str!("programs/system_module.out").replace("\r\n", "\n");
    for check in [true, false] {
        assert_eq!(run_with(source, &input, check), (expected.clone(), "".into(), 0), "check: {check}");
    }
}

/// Programs of several files.
macro_rules! import_tests {
    ($($name:ident: $folder:literal;)*) => {$(
        #[test]
        fn $name() {
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/programs/", $folder, "/main.py");
            let source = std::fs::read_to_string(path).unwrap();
            let expected = include_str!(concat!("programs/", $folder, "/main.out")).replace("\r\n", "\n");
            for check in [true, false] {
                let result = run_files(&mut Sources::new(path, &source), "", check);
                assert_eq!(result, (expected.clone(), "".into(), 0), "check: {check}");
            }
        }
    )*};
}
import_tests! {
    imports: "imports";
    import_clashes: "import_clashes";
    import_classes: "import_classes";
    typing_modules: "typing_modules";
}

/// Sources of a program in a new folder, with other files next to it.
fn folder(files: &[(&str, &str)]) -> (TempDir, Sources) {
    let dir = TempDir::new().unwrap();
    for (name, text) in files {
        std::fs::write(dir.0.join(name), text).unwrap();
    }
    let sources = Sources::new(&dir.0.join(files[0].0).to_string_lossy(), files[0].1);
    (dir, sources)
}

/// Removes the temporary folders from paths, also from those in the `repr` of a text.
fn without_folders(text: &str) -> String {
    let mut text = text.to_string();
    let folder = std::env::temp_dir();
    let start = folder.join("natrix-").to_string_lossy().into_owned();
    // On macOS the folder is a link, and programs see where it leads.
    let real = folder.canonicalize().unwrap_or(folder).join("natrix-").to_string_lossy().into_owned();
    let single = std::path::MAIN_SEPARATOR_STR;
    for (start, separator) in [(real, single), (start.replace('\\', "\\\\"), "\\\\"), (start, single)] {
        while let Some(at) = text.find(&start) {
            let rest = text[at..].split_at(start.len()).1;
            let Some(length) = rest.find(separator) else { break };
            text.replace_range(at..at + start.len() + length + separator.len(), "");
        }
    }
    text
}

/// Runs the programs in a file in `tests/cases`. Each starts with `### name`, and its
/// other files with `--- name`. The `.out` file has the exit code and the output of
/// CPython, and its errors, without paths and without marks below the lines.
fn run_cases(programs: &str, expected: &str) {
    let split = |text: &str| -> Vec<(String, String)> {
        let text = text.replace("\r\n", "\n");
        let parts = format!("\n{text}").split("\n### ").skip(1).map(str::to_string).collect::<Vec<_>>();
        parts.iter().map(|part| part.split_once('\n').unwrap()).map(|(a, b)| (a.into(), b.into())).collect()
    };
    // Only Windows always calls it `python`.
    let python = if cfg!(windows) { "python" } else { "python3" };
    let programs = programs.replace("\"python\"", &format!("\"{python}\""));
    for ((name, program), (same, expected)) in split(&programs).into_iter().zip(split(expected)) {
        assert_eq!(name, same);
        let mut files = vec![("main.py", String::new())];
        for line in program.lines() {
            match line.strip_prefix("--- ") {
                Some(file) => files.push((file, String::new())),
                None => {
                    let text = &mut files.last_mut().unwrap().1;
                    text.push_str(line);
                    text.push('\n');
                }
            }
        }
        let arguments = program.lines().find_map(|line| line.strip_prefix("# args: ")).unwrap_or("");
        let arguments: Vec<&str> = arguments.split_whitespace().collect();
        let dir = TempDir::new().unwrap();
        for (file, text) in &files {
            let path = dir.0.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let mut sources = Sources::new(&dir.0.join("main.py").to_string_lossy(), &files[0].1);
        let (stdout, stderr, code) = run_with_arguments(&mut sources, &arguments, "", true);
        // `unittest` prints how long it took.
        let without_time = |line: &str| match line.split_once(" in ") {
            Some((start, _)) if start.starts_with("Ran ") => start.to_string(),
            _ => line.to_string(),
        };
        // The expected output has names of files without folders, as the folders change.
        let plain = |text: &str| without_folders(&text.replace("\r\n", "\n")).replace(python, "python");
        let (stdout, stderr) = (plain(&stdout), plain(&stderr));
        let stderr: Vec<String> = stderr.lines().map(without_time).collect();
        let (output, errors) = expected.split_once("--- errors\n").unwrap_or((&expected, ""));
        let found = format!("{code}\n{stdout}");
        assert_eq!((found.trim_end(), stderr.join("\n").trim_end()), (output.trim_end(), errors.trim_end()), "case '{name}'");
    }
}

macro_rules! cases {
    ($($(#[$only:meta])* $test:ident: $name:literal;)*) => {$(
        #[test]
        $(#[$only])*
        fn $test() {
            run_cases(include_str!(concat!("cases/", $name, ".txt")), include_str!(concat!("cases/", $name, ".out")));
        }
    )*};
}
cases! {
    argparse_cases: "argparse";
    // With backslashes and the messages of Windows
    #[cfg(windows)]
    folder_cases: "folders";
    import_cases: "imports";
    logging_cases: "logging";
    subprocess_cases: "subprocess";
    traceback_cases: "tracebacks";
    unittest_cases: "unittest";
    warning_cases: "warnings";
}

#[test]
fn patterns_that_python_rejects() {
    let case = |pattern: &str| error(&format!("match [1]:\n    case {pattern}: pass\n"));
    assert_eq!(case("x | 2"), "2:10 name capture 'x' makes remaining patterns unreachable");
    assert_eq!(case("_: pass\n    case 2"), "2:10 wildcard makes remaining patterns unreachable");
    assert_eq!(case("[x] | {'a': y}"), "2:10 alternative patterns bind different names");
    assert_eq!(case("[x, x]"), "2:14 multiple assignments to name 'x' in pattern");
    assert_eq!(case("[*a, *b]"), "2:15 multiple starred expressions in sequence pattern");
    assert_eq!(case("*a"), "2:10 a pattern with a star must be in a sequence");
    assert_eq!(case("{1: a, True: b}"), "2:17 mapping pattern checks duplicate key");
    assert_eq!(case("{x: 1}"), "2:11 mapping pattern keys may only match literals and attribute lookups");
    assert_eq!(case("int(real=1, real=2)"), "2:22 attribute name repeated in class pattern: real");
    assert_eq!(case("int(real=1, 2)"), "2:22 positional patterns follow keyword patterns");
    assert_eq!(case("f'a'"), "2:10 patterns may only match literals and attribute lookups");
    assert_eq!(case("1 + 2"), "2:14 imaginary number required in complex literal");
    assert_eq!(case("1 as _"), "2:15 cannot use '_' as a target");
    assert_eq!(error("match 3:\n    pass\n"), "2:5 expected 'case', found 'pass'");
    assert_eq!(error("match 3\n"), "1:8 expected ':', found end of line");
    let class = "class P:\n  __match_args__ = ('a',)\n  def __init__(self): self.a = 1\nmatch P():\n  case ";
    assert_eq!(error(&format!("{class}P(1, 2): pass\n")), "5:10 TypeError: P() accepts 1 positional sub-pattern (2 given)");
    assert_eq!(error(&format!("{class}P(1, a=2): pass\n")), "5:15 TypeError: P() got multiple sub-patterns for attribute 'a'");
    assert_eq!(error("match 3:\n  case int(1, 2): pass\n"), "2:12 TypeError: int() accepts 1 positional sub-pattern (2 given)");
}

#[test]
fn errors_name_the_imported_file() {
    let (_dir, mut sources) = folder(&[("main.py", "import other\nprint(other.f(0))\n"), ("other.py", "\ndef f(n):\n  return 1 // n\n")]);
    let expected = "other.py, line 3: ZeroDivisionError: integer division or modulo by zero";
    assert_eq!(run_files(&mut sources, "", true), ("".into(), expected.into(), 1));

    let class = "class Bad(Exception): pass\ndef f(): raise Bad('no')\n";
    let (_dir, mut sources) = folder(&[("main.py", "import other\nother.f()\n"), ("other.py", class)]);
    assert_eq!(run_files(&mut sources, "", true), ("".into(), "other.py, line 2: other.Bad: no".into(), 1));

    let (_dir, mut sources) = folder(&[("main.py", "import other\n"), ("other.py", "x = 1\nx < 'a'\n")]);
    let error = compile_files(&mut sources).err().unwrap();
    let shown = sources.render(&error).replace('\\', "/");
    assert!(shown.contains("/other.py:2:5: error: cannot compare int with str"), "{shown}");
}

#[test]
fn errors_in_library_modules_belong_to_the_caller() {
    let run = |source: &str| short(&run(source, true).1);
    assert_eq!(run("import math\nprint(math.sqrt(-1))\n"), "line 2: ValueError: math domain error");
    assert_eq!(run("import math\n\nprint(math.factorial(-1))\n"), "line 3: ValueError: factorial() not defined for negative values");
    assert_eq!(run("import math\nfs = [math.factorial, math.isqrt]\nfs[0](-2)\n"), "line 3: ValueError: factorial() not defined for negative values");
    assert_eq!(run("def f():\n  open('missing')\nf()\n"), "line 2: FileNotFoundError: [Errno 2] No such file or directory: 'missing'");
}

#[test]
fn leaving_the_program() {
    let source = "import sys\ndef f(n):\n  if n > 0:\n    return n\n  print('bad', file=sys.stderr)\n  sys.exit(n)\nprint(f(1))\nf(-3 + 1)\n";
    let (stdout, stderr, code) = run(source, true);
    // Unix only keeps eight bits of the code.
    assert_eq!((stdout.as_str(), stderr.as_str(), code as u8), ("1\n", "bad", 254));
    // The same after finalizers.
    let (stdout, _, code) = run(&format!("class A:\n  def __del__(self): print('del')\na = A()\n{source}"), true);
    assert_eq!((stdout.as_str(), code as u8), ("1\ndel\n", 254));
    assert_eq!(run("import sys\nsys.exit('message')\n", true), ("".into(), "message".into(), 1));
    // Files that are still open are written out.
    let source = "import sys\nf = open('a.txt', 'w')\nf.write('text')\nif len(sys.argv) > 5: sys.exit()\nf = open('b.txt', 'w')\nprint(open('a.txt').read())\n";
    assert_eq!(run(source, true), ("text\n".into(), "".into(), 0));
}

#[test]
fn import_errors() {
    assert!(error("import numpy\n").starts_with("1:8 there is no module 'numpy': neither a file next to the program"));
    assert_eq!(error("import math\nmath.pi = 3\n"), "2:1 'math.pi' cannot be changed");
    assert_eq!(error("import math\nmath.foo(1)\n"), "2:5 'math.foo' is not supported yet, or does not exist");
    assert_eq!(error("from math import foo\n"), "1:18 'math.foo' is not supported yet, or does not exist");
    assert_eq!(error("import math\nx = [math]\n"), "2:6 'math' is a module, which can only be used as in 'math.something'");
    assert_eq!(error("import math\nmath.sqrt('a')\n"), "2:11 this must be float, not str");
    assert_eq!(error("import random\nrandom.choices('ab', 3)\n"), "2:7 in this call of a library function: cannot iterate over int");
    assert_eq!(error("import random\nrandom.sample('ab', 2, [1, 1])\n"), "2:7 'sample' takes 2 argument(s), got 3");
    assert_eq!(error("print(1, file=5)\n"), "1:15 print() needs an object with a method 'write' here, not int");
    assert_eq!(error("def f(math):\n  return math.pi\nimport math\nf(1)\n"), "2:14 int has no attribute 'pi'");
    assert!(error("import threading\n").starts_with("1:8 there is no module 'threading': compiled programs have only one thread"));
    let (_dir, mut sources) = folder(&[("main.py", "import main\n")]);
    assert_eq!(compile_files(&mut sources).err().unwrap().message, "'main' is the main file of this program, which cannot be imported");
}

/// An import or definition replaces what had its name before. If only the running program
/// shows what that is, and it cannot be the value of a variable, that is an error.
#[test]
fn import_clash_errors() {
    let own = "def sqrt(x): return 'own'\n";
    for (source, name) in [
        // A module is no value
        ("import sys\nif len(sys.argv) > 5:\n  import math as sqrt\nprint(sqrt(4))\n", "sqrt"),
        // A base class must be known
        ("import sys\nif len(sys.argv) > 5:\n  class A: pass\nelse:\n  class A: pass\nclass B(A): pass\n", "A"),
        // A builtin up to the import
        ("def f(): return pow(2, 3)\nprint(f())\nfrom math import pow\n", "pow"),
        ("import math\ndef f():\n  global math\n  math = 3\nprint(math.pi)\n", "math"),
        ("def f():\n  import math\n  def g(): return math.pi\n  print(g())\n  math = 3\nf()\n", "math"),
    ] {
        let message = error(&format!("{own}{source}"));
        assert!(message.contains(&format!("'{name}' can be one of several things here")), "{source}: {message}");
    }
    assert_eq!(error("def f():\n  print(sqrt(4))\n  from math import sqrt\nf()\n"), "2:9 'sqrt' is used before it is imported or defined");
    assert_eq!(error("print(math.pi)\nimport math\n"), "1:7 name 'math' is not defined");
    let other = "import sys\ndef sqrt(x): return 1\nif len(sys.argv) > 5:\n  import math as sqrt\n";
    let (_dir, mut sources) = folder(&[("main.py", "import other\nprint(other.sqrt(4))\n"), ("other.py", other)]);
    assert!(compile_files(&mut sources).err().unwrap().message.contains("'sqrt' can be one of several things here"));
}

#[test]
fn collection_errors() {
    let import = "from collections import deque, Counter\n";
    assert_eq!(error(&format!("{import}print(deque([1]) < [2])\n")), "2:20 cannot compare deque with list[int]");
    assert_eq!(error(&format!("{import}d = deque([1, 2])\nprint(d[0:1])\n")), "3:8 cannot slice deque");
    assert_eq!(error("from collections import foo\n"), "1:25 'collections.foo' is not supported yet, or does not exist");
}

#[test]
fn named_tuple_errors() {
    let import = "from collections import namedtuple\nP = namedtuple('P', 'x y')\n";
    let message = |rest: &str| error(&format!("{import}{rest}\n"));
    assert_eq!(message("p = P(1, 2)\np.x = 3"), "4:1 can't set attribute 'x' of a named tuple; '_replace(x=...)' returns a changed one");
    assert_eq!(message("p = P(1, 2)\np.z = 3"), "4:1 'P' has no attribute 'z', and a named tuple cannot get new ones");
    assert_eq!(message("print(P(1, 2) < 5)"), "3:17 cannot compare tuple[int, int] with int");
    for wrong in ["Q = namedtuple('Q', 'a a')", "Q = namedtuple('Q', 'a def')", "Q = namedtuple('Q', '_a')", "Q = namedtuple('Q', input())",
        "def f():\n    Q = namedtuple('Q', 'a')\n    return Q(1)\nprint(f())", "print(namedtuple('Q', 'a')(1))", "print(P(1))", "print(P(1, 2).z)"] {
        assert!(!message(wrong).is_empty());
    }
}

/// Mistakes in classes that the loader completes, and what is not supported there.
#[test]
fn made_class_errors() {
    let data = |rest: &str| error(&format!("from dataclasses import *\n{rest}\n"));
    assert_eq!(
        data("@dataclass\nclass A:\n    x: list = []"),
        "4:15 ValueError: mutable default <class 'list'> for field x is not allowed: use default_factory"
    );
    assert_eq!(data("@dataclass\nclass A:\n    x: int = 1\n    y: int"), "2:1 TypeError: non-default argument 'y' follows default argument 'x'");
    assert_eq!(data("@dataclass\nclass A:\n    x: int = 1\n    y: int = x"), "5:14 using a field of a dataclass in the body of the class is not supported");
    let bases = "@dataclass\nclass A:\n    x: int\n@dataclass(frozen=True)\nclass B(A):\n    y: int";
    assert_eq!(data(bases), "5:1 TypeError: cannot inherit frozen dataclass from a non-frozen one");
    assert_eq!(data("print([dataclass])"), "2:8 dataclass only works as a decorator of a class");
    let member = |rest: &str| error(&format!("from enum import *\nclass C(Enum):\n    A = 1\n    B = 2\n{rest}\n"));
    assert_eq!(member("C.A = 5"), "5:1 AttributeError: cannot reassign member 'A'");
    assert_eq!(member("C.A.name = 'x'"), "5:1 AttributeError: <enum 'Enum'> cannot set attribute 'name'");
    assert_eq!(member("class D(C):\n    Z = 1"), "5:1 TypeError: <enum 'D'> cannot extend an enum that has members");
    assert_eq!(member("@unique\nclass D(Enum):\n    X = 1\n    Y = 1"), "5:1 ValueError: duplicate values found in <enum 'D'>: Y -> X");
    for wrong in ["print(C.A < C.B)", "print(C.Z)", "class D(Enum):\n    X = 1\n    X = 2", "class D(Enum):\n    X = 'a'\n    Y = auto()", "print(auto())"] {
        assert!(!member(wrong).is_empty());
    }
    assert!(!error("class M: pass\nclass A(metaclass=M): pass\n").is_empty());
}

/// `reduce` without anything to start with.
#[test]
fn reduce_of_nothing() {
    let source = "from functools import reduce\nxs: list[int] = []\nreduce(lambda a, b: a + b, xs)\n";
    let (out, message, _) = run(source, true);
    assert!(out.is_empty() && message.contains("TypeError: reduce() of empty iterable with no initial value"), "{message}");
}

/// CPython would need years for these.
#[test]
fn patterns_that_try_everything() {
    let source = r#"import re
print(re.match(r"(a+)+$", "a" * 5000 + "b"), re.search(r"(x+x+)+y", "x" * 200), re.match(r"(a|a)*b", "a" * 5000))
print(re.match(r"(a?){40}a{40}", "a" * 40).span(), re.match(r"^(\w+\s?)*$", "word " * 1000 + "!"))
print(re.match(r"(a*)*\1b", "a" * 60), re.fullmatch(r"(?:a|b|ab)*c", "ab" * 5000), re.match(r"((a|b)*?)*c", "ab" * 500))
print(re.match(r"(?:(a)|b)*", "ab" * 200000).span(), len(re.findall("(?:a|b)*?c", "ab" * 50 + "c")))
"#;
    let expected = "None None None\n(0, 40) None\nNone None None\n(0, 400000) 1\n";
    assert_eq!(run(source, true), (expected.into(), String::new(), 0));
}

/// The compiler does not know the number of groups in these.
#[test]
fn patterns_that_are_not_constant() {
    let source = r#"import re
def attempt(pattern, text):
    try:
        print(re.findall(pattern, text))
    except NotImplementedError as e:
        print(e)
    try:
        print(re.split(pattern, text))
    except NotImplementedError as e:
        print(e)
for pattern in ["a", "(a)", "(a)(b)", "(a)|b"]:
    attempt(pattern, "ab")
def known(change):
    pattern = "(a)(b)"
    if change:
        pattern = "c"
    try:
        print(re.findall(pattern, "abc"))
    except NotImplementedError as e:
        print(e)
known(False)
known(True)
"#;
    let constant = "is only supported if the pattern is a constant";
    let expected = format!(
        "['a']\n['', 'b']\n['a']\n['', 'a', 'b']\nfindall() with more than one group {constant}\n['', 'a', 'b', '']\n['a', '']\n\
         split() with a group that is not in each match {constant}\n[('a', 'b')]\n\
         findall() is only supported if the number of groups does not change\n"
    );
    assert_eq!(run(source, true), (expected, String::new(), 0));
}

/// What `emit clif` and `emit asm` print, and the demo page shows.
#[test]
fn listings() {
    let (module, _) = compile_to_ir("def twice(n):\n    return n + n\nprint(twice(4))").unwrap();
    let (_, listing) = natrix_lang::codegen::compile(&module, true).unwrap();
    for text in [&listing.clif, &listing.asm] {
        assert!(text.contains("; twice\n"), "{text}");
    }
    assert!(listing.asm.contains("py_print_str") && !listing.asm.contains("userextname"), "{}", listing.asm);
}

#[test]
fn functions_for_python() {
    use natrix_lang::python::exports;
    let notes = |text: &str| exports("m", text).unwrap().notes.into_iter().map(|(pos, note)| format!("{} {note}", pos.line)).collect::<Vec<_>>();
    let known = "def f(x: int): return x\n";
    assert_eq!(notes(known), Vec::<String>::new());
    assert_eq!(notes(&format!("{known}def _g(x): return x\n")), Vec::<String>::new());
    assert_eq!(notes(&format!("{known}def g(x): return x\n")), ["2 Python cannot call 'g': the parameter 'x' needs a type, as in 'x: int'"]);
    assert_eq!(notes(&format!("{known}def g(x: list[C]): return x\n")), ["2 Python cannot call 'g': the type 'C' of the parameter 'x' is not supported here yet"]);
    assert_eq!(notes(&format!("{known}def g(*x: int): return x\n")), ["2 Python cannot call 'g': parameters such as *args are not supported here yet"]);
    assert_eq!(notes(&format!("{known}async def g(): pass\n")), ["2 Python cannot call 'g': async functions cannot be called from Python yet"]);
    let error = |text: &str| exports("m", text).err().unwrap().message;
    assert!(error("x = 1\n").contains("there is nothing that Python could call: the file has no functions"));
    assert!(error("def g(x): return x\n").contains("the parameter 'x' needs a type"));
    // The last definition counts.
    assert_eq!(exports("m", &format!("{known}def f(a: str): return a\n")).unwrap().count, 1);
}

#[test]
fn json_limits() {
    let load = "import json\ndata = json.loads('{}')\n";
    let error = |rest: &str| error(&format!("{load}{rest}"));
    assert_eq!(error("data['x'] = (1, 2)"), "3:1 cannot put tuple[int, int] into a dict[str, JSON value or None]");
    assert_eq!(error("data['x'] = {1}"), "3:1 cannot put set[int] into a dict[str, JSON value or None]");
    let message = "4:9 a dict from JSON has strings as keys, but this is used as dict[int or str, JSON value or None]; copy it with a loop";
    assert_eq!(error("if isinstance(data, dict):\n    d = data\n    d[5] = 1"), message);
    assert_eq!(error("json.loads('1', parse_flot=str)"), "3:28 'loads' has no parameter 'parse_flot'");
    let (_, message, code) = run(&format!("{load}json.loads('[nothing]')"), true);
    assert_eq!((short(&message).as_str(), code), ("line 3: json.JSONDecodeError: Expecting value: line 1 column 2 (char 1)", 1));
    let (_, message, code) = run(&format!("{load}data[5] = 1"), true);
    assert_eq!((short(&message).as_str(), code), ("line 3: TypeError: the keys of JSON values are strings, not int", 1));
}

/// A dict or list that can also be something else, where the runtime needs one.
#[test]
fn mixed_containers() {
    let source = "import sys\nmany = len(sys.argv) > 5\ndata = [1] if many else {'p': 1}\n";
    let program = "rest = {'h': 5}\nrest.update(data)\nprint(rest, {**data, 'z': 1}, dict(data))\nrest.update({'a': 1} if many else 5)";
    let (out, message, _) = run(&format!("{source}{program}"), true);
    assert_eq!(out, "{'h': 5, 'p': 1} {'p': 1, 'z': 1} {'p': 1}\n");
    assert_eq!(short(&message), "line 7: TypeError: 'int' object is not iterable");
    let unreachable = "def f():\n    x = 5 if many else [1]\n    return x\n    x[0] = 2\nprint(f())";
    assert_eq!(run(&format!("{source}{unreachable}"), true).0, "[1]\n");
}

/// The object of the method is passed after the arguments, whose types differ.
#[test]
fn methods_as_values_with_mixed_arguments() {
    let source = "d = {'b': 1, 5: 2}\nprint(max(d, key=d.get), sorted(d, key=d.get))\nget = {'b': 1}.get\nprint([get(k) for k in ['b', 5, None]])\n";
    assert_eq!(run(source, true).0, "5 ['b', 5]\n[1, None, None]\n");
}

/// Types have no value when the program runs.
#[test]
fn typing_errors() {
    let value = |name: &str| format!("'{name}' is a type that only exists in annotations here, so it cannot be used as a value");
    assert_eq!(error("from typing import TypeVar\nT = TypeVar('T')\nprint(T)\n"), format!("3:7 {}", value("T")));
    assert_eq!(error("Pair = tuple[int, int]\nprint(Pair)\n"), format!("2:7 {}", value("Pair")));
    assert_eq!(error("type Pair = int\nprint(Pair)\n"), format!("2:7 {}", value("Pair")));
    assert_eq!(error("from typing import Callable\nH = Callable[..., int]\nH(3)\n"), "3:1 'H' is a type that cannot be called");
    assert_eq!(error("from typing import List\nList[int]()\n"), "2:5 TypeError: Type List cannot be instantiated; use list() instead");
    assert_eq!(error("x = ...\n"), "1:5 '...' only works as a statement of its own, and in types");
    assert_eq!(error("class A[T, T]: pass\n"), "1:12 duplicate type parameter 'T'");
    assert_eq!(error("class A(kind=3): pass\n"), "1:14 TypeError: A.__init_subclass__() takes no keyword arguments");
    assert_eq!(error("from typing import TypedDict\nclass A(TypedDict):\n  x = 3\n"), "3:3 a TypedDict can only contain annotations, as in 'name: str'");
    let protocol = "from typing import Protocol, runtime_checkable\n";
    let message = "TypeError: Instance and class checks can only be used with @runtime_checkable protocols";
    assert_eq!(error(&format!("{protocol}class P(Protocol):\n  def f(self): ...\nisinstance(3, P)\n")), format!("4:15 {message}"));
    let message = "isinstance() cannot tell whether list[int] has the members of the protocol 'P'";
    assert_eq!(error(&format!("{protocol}@runtime_checkable\nclass P(Protocol):\n  def count(self, x): ...\nisinstance([1], P)\n")), format!("5:17 {message}"));
}
