# The smallest integer and NaN, also where None is possible.

def test_min_int():
    xs = [1, None, -9223372036854775808]
    print(xs, min(x for x in xs if x is not None))
    d = {"a": -9223372036854775808}
    print(d.get("a"), d.get("b"))


test_min_int()


def test_min_int_2():
    def f(k):
        if k: return -2**63
        return None
    print(f(1), f(0))
    x = None
    for i in [3, -9223372036854775807]:
        x = i - 1
    print(x)
    import struct
    r = None
    if len("a") == 1:
        r = struct.unpack("<q", b"\0\0\0\0\0\0\0\x80")[0]
    print(r)
    n = None
    if r: n = int.from_bytes(b"\x80\0\0\0\0\0\0\0", "big", signed=True)
    print(n)


test_min_int_2()


def test_nan():
    import math
    nan = float("nan"); inf = float("inf")
    print([nan] == [nan], nan in [nan], nan == nan, [nan].index(nan), (nan, 1) == (nan, 1), {nan: 1}[nan], nan in {nan})
    print([float("nan")] == [float("nan")], float("nan") in [float("nan")], [math.nan] == [math.nan], math.nan in [nan], [inf-inf] == [inf-inf])
    xs = [nan, 1.0]; ys = list(xs); print(xs == ys, xs != ys, ys.count(nan), {"a": nan} == {"a": nan})
    print(len({nan, nan}), len({nan, float("nan")}))


test_nan()


def test_lit():
    x = None
    if len("a"): x = -9223372036854775808
    print(x)


test_lit()


def test_sub():
    def f():
        for i in range(-9223372036854775807, -9223372036854775806): return i - 1
    print(f())


test_sub()


def test_struct():
    import struct
    x = None
    if len("a"): x = struct.unpack("<q", b"\0\0\0\0\0\0\0\x80")[0]
    print(x)


test_struct()


def test_frombytes():
    x = None
    if len("a"): x = int.from_bytes(b"\x80\0\0\0\0\0\0\0", "big", signed=True)
    print(x)


test_frombytes()


def test_int_text():
    x = None
    if len("a"): x = int("-9223372036854775808")
    print(x)


test_int_text()


def test_list():
    xs = [-9223372036854775808, 2]
    ys = [None] + xs
    def first(xs):
        for x in xs: return x
    print(ys, first(xs), xs, next(iter(xs), None))


test_list()


def test_shift_invert():
    x = None
    k = 63
    if len("a"): x = ~(2**63-1)
    print(x, -1 << k)


test_shift_invert()


def test_hash_float():
    x = None
    if len("a"): x = int(-9.223372036854775808e18)
    print(x, round(-9.223372036854775808e18))


test_hash_float()


def test_nan_d():
    nan = float("nan")
    a = [1, nan, "x"]; print(nan in a, a.index(nan), a == list(a), a == [1, float("nan"), "x"], (nan,) == (nan,), (1, (nan, 2)) == (1, (nan, 2)))
    print([nan, 1.0].count(nan), max([nan, 1.0]), sorted([2.0, 1.0]), nan != nan, [nan] != [nan], [[nan]] == [[nan]])


test_nan_d()


def test_nan_e():
    nan = float("nan")
    x = nan + 1; print(x != x, -nan, abs(nan), float(nan) in [nan], str(float("nan")), repr(-float("nan")), hex(5))
    print([None, nan, 1.0].index(nan), {(nan, 1)} == {(nan, 1)}, set([nan]) == {nan}, nan in (1.0, nan), 1.0 in (nan, 1.0))


test_nan_e()


def test_nan_b():
    import json
    print(json.loads("[NaN]") == json.loads("[NaN]"))


test_nan_b()
