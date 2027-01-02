# Builtins with unpacked rows and values.

def test_zip_strict_rows():
    rows = [[1, 2], [3, 4], [5, 6]]
    print(list(zip(*rows, strict=True)))
    bad = [[1, 2], [3]]
    try: print(list(zip(*bad, strict=True)))
    except ValueError as e: print(e)
    print(list(zip(*bad, strict=False)))


test_zip_strict_rows()


def test_zip_strict_plain():
    a, b = [1, 2], [3]
    try: print(list(zip(a, b, strict=True)))
    except ValueError as e: print(e)
    try: print(list(zip(b, a, a, strict=True)))
    except ValueError as e: print(e)
    for x, y in zip(a, a, strict=True): print(x, y)


test_zip_strict_plain()


def test_zip_strict_rows_pairs():
    pairs = [(1, "a"), (2, "b")]
    print(list(zip(*pairs, strict=True)), list(zip(*pairs)))
    xs, ys = zip(*pairs, strict=True)
    print(xs, ys)


test_zip_strict_rows_pairs()


def test_max_values_one_b():
    vals = [[3, 1, 2]]
    print(max(*vals), min(*vals), max(*[4, 5]), min(*(7, 2)))


test_max_values_one_b()


def test_max_values_one_int():
    vals = [5]
    try: print(max(*vals))
    except TypeError as e: print(e)


test_max_values_one_int()


def test_map_str_two():
    rows = [[b"ab", b"cd"], ["utf-8", "ascii"]]
    print(list(map(lambda a, b: (a, b), *rows)))


test_map_str_two()


def test_set_in_set_of_frozensets():
    s = {frozenset({1, 2}), frozenset()}
    print({1, 2} in s, {3} in s, set() in s, {1, 2} not in s)
    t = {1}
    t.add(2)
    print(t in s)
    s.discard({1, 2}); print(len(s))
    try: s.remove({9})
    except KeyError as e: print(e)


test_set_in_set_of_frozensets()


def test_cyr():
    s = "Привет, Мир! ёЁ ґҐ ЇїІі ΑΒΓ ς Σ ὈΔΥΣΣΕΎΣ"
    print(s.upper(), s.lower(), s.title(), s.swapcase(), s.casefold(), s.capitalize())


test_cyr()
