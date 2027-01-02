# sum() of objects, complex numbers and nothing.

def test_sum_obj():
    class V:
        def __init__(self, x): self.x = x
        def __add__(self, o): return V(self.x + (o if isinstance(o, int) else o.x))
        def __radd__(self, o): return V(self.x + (o if isinstance(o, int) else o.x))
    print(sum([V(1), V(2)]).x, sum([V(1), V(2)], V(5)).x, sum(V(i) for i in range(3)).x, sum((V(1),)).x)


test_sum_obj()


def test_sum_obj_empty():
    class V:
        def __init__(self, x): self.x = x
        def __add__(self, o): return V(self.x + o.x)
        def __radd__(self, o): return self if o == 0 else V(self.x + o.x)
        def __repr__(self): return f"V({self.x})"
    xs = [V(1)]; xs.pop()
    print(sum(xs), sum([V(1), V(2)]))


test_sum_obj_empty()


def test_sum_complex_mixed():
    print(sum([1, 2j, 3.5]), sum([1j, 2]), sum([True, 1j]), sum([1, 2.5, 3]), sum([2j, 1e16, 1.0, -1e16]))
    print(sum((1, 2j)), sum([1, 2j], 5), sum([1, 2j], 1.5))


test_sum_complex_mixed()


def test_sum_fractions():
    from fractions import Fraction
    from datetime import timedelta
    print(sum([Fraction(1, 2), Fraction(1, 3)]), sum([1, Fraction(1, 2)]), sum([timedelta(1), timedelta(2)], timedelta()))


test_sum_fractions()


def test_sum_empty_float():
    xs = [1.5]; xs.pop()
    print(sum(xs), str(sum(xs)), f"{sum(xs)} {sum(xs)!r}", repr(sum(xs)))
    print(sum(x * 1.0 for x in xs), sum([-0.0]), sum(x for x in [-0.0, -0.0]), sum([0.5]), sum(x/2 for x in range(3) if x > 5), sum(x/2 for x in range(3) if x > 1))


test_sum_empty_float()
