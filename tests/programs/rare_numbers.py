# Negative exponents and loops over large numbers.

def test_neg_pow():
    k = -2
    print(2 ** k, 10 ** k, (-2) ** k)
    for i in range(-3, 4): print(2 ** i, end=" ")
    def power(b, e): return b ** e
    print(power(2, -1), power(2, 3), power(2.0, -1), power(True, -1))
    x = 5; x **= k; print(x)
    print([10 ** e for e in (-1, 0, 2)], {e: 2 ** e for e in [-1, 1]})


test_neg_pow()


def test_neg_pow_2():
    def scale(x, digits=-2): return x * 10 ** digits
    print(scale(5), scale(5, digits=3))
    class A:
        def up(self, e): return 2 ** e
    print(A().up(-1), A().up(4))
    try: print(0 ** k if (k := -1) else 1)
    except ZeroDivisionError as e: print(type(e).__name__)


test_neg_pow_2()


def test_pow_builtin():
    k = -2
    print(pow(2, k), pow(2, -1), pow(3, -1, 7), pow(2, k, 5) if False else 1)


test_pow_builtin()


def test_range_loop_big():
    for i in range(2**64, 2**64 + 3): print(i)
    for i in range(2**64, 2**64 - 3, -1): print(i)
    print(list(range(-2**65, -2**65 + 2)), [x % 7 for x in range(10**20, 10**20 + 3)])


test_range_loop_big()


def test_range_loop_big_var():
    def f(a, b):
        t = 0
        for i in range(a, b): t += i
        return t
    print(f(0, 10), f(10**30, 10**30 + 4))


test_range_loop_big_var()


def test_big_index():
    xs = [1, 2, 3]
    try: print(xs[2**70])
    except IndexError as e: print(e)
    try: print("abc"[2**70])
    except IndexError as e: print(e)
    print(xs[:2**70], xs[-2**70:], "abc"[1:2**80], (1, 2)[:10**30])
    try: print((1, 2, 3)[-10**30])
    except IndexError as e: print(e)


test_big_index()


def test_insert_pop_big():
    xs = [1, 2]
    xs.insert(2**62, 3); print(xs)
    try: xs.insert(2**70, 3); print(xs)
    except OverflowError as e: print(e)
    try: xs.pop(2**70)
    except (IndexError, OverflowError) as e: print(type(e).__name__, e)


test_insert_pop_big()
