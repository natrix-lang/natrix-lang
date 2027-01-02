# Objects with __eq__ in containers, compared with values that are not like them.

from dataclasses import dataclass
@dataclass
class D:
    x: int
print(5 in [D(5), 5], D(5) in [5, D(5)], [D(5), 1] == [5, 1])


def test_number_in_list():
    class V:
        def __init__(self, x): self.x = x
        def __eq__(self, o):
            if isinstance(o, V): return self.x == o.x
            return self.x == o
    print(5 in [V(5), 1], [V(5), 1] == [5, 1], [5, 1] == [V(5), 1], 1 in [V(5), 1], 7 in [V(5), 1])
    print([V(5), "a"].index(5), [V(5), 5, "a"].count(5))
    print((V(5), 1) == (5, 1), {"a": V(5), "b": 1} == {"a": 5, "b": 1})


test_number_in_list()


def test_unrelated_classes():
    class A:
        def __init__(self, x): self.x = x
        def __eq__(self, o): return self.x == o.x
    class B:
        def __init__(self, x): self.x = x
    print(A(1) in [B(1), B(2)] , [A(1)] == [B(1)], [B(1)] == [A(1)], B(1) in [A(1)])
    print([A(1), B(1)].index(B(1)))


test_unrelated_classes()


def test_siblings():
    class P:
        def __init__(self, x): self.x = x
    class A(P):
        def __eq__(self, o): return self.x == o.x
    class B(P):
        def __eq__(self, o): return self.x == o.x + 1
    print([A(1)] == [B(1)], [B(1)] == [A(0)], A(1) == B(1))


test_siblings()


def test_none():
    class V:
        def __init__(self, x): self.x = x
        def __eq__(self, o):
            print("eq", o is None)
            return o is None
    print(None in [V(1)], [V(1)] == [None], [None] == [V(2)], V(1) == None)


test_none()


def test_identity_first():
    class N:
        def __eq__(self, o): return False
    n = N()
    print(n in [n], [n] == [n], n == n, [n].index(n), [n].count(n), (n,) == (n,), {"a": n} == {"a": n})


test_identity_first()


def test_hash():
    class V:
        def __init__(self, x): self.x = x
        def __eq__(self, o):
            if isinstance(o, V): return self.x == o.x
            return self.x == o
        def __hash__(self): return hash(self.x)
    s = {V(5), 1, "a"}
    print(5 in s, 6 in s, V(1) in s, len({V(5), 5, 5.0}), {V(5): 1, "b": 2}[5])


test_hash()


def test_not_implemented():
    class V:
        def __init__(self, x): self.x = x
        def __eq__(self, o):
            if isinstance(o, int): return self.x == o
            if isinstance(o, str): return str(self.x) == o
            if not isinstance(o, V): return NotImplemented
            return self.x == o.x
    xs = [V(5), "a", 2.5, None, (1, 2), [1]]
    print(5 in xs, "5" in xs, 2.5 in xs, (1, 2) in xs, [1] in xs, None in xs, V(5) in xs, [2] in xs)
    print([V(1), 2, "3"] == [1, V(2), V(3)])


test_not_implemented()


def test_tuple_dict_set():
    class V:
        def __init__(self, x): self.x = x
        def __eq__(self, o):
            if isinstance(o, V): return self.x == o.x
            if isinstance(o, (int, float)): return self.x == o
            return NotImplemented
        def __hash__(self): return hash(self.x)
        def __repr__(self): return f"V({self.x})"
    print(5 in (V(5), 1), 5 in (V(5),), {V(5), 5}, {5: "a", V(5): "b"}, {1: V(2)} == {1: 2}, {V(3)} == {3}, {3} == {V(3)}, {V(3), "a"} <= {3, 4, "a"})
    xs = [V(1), 2, "x", None, 2.5]
    xs.remove(2); print(xs); xs.remove(1); print(xs, xs.count("x"), xs.index(None))
    print([[V(1)], [2]] == [[1], [V(2)]], ((V(1), "a"), 3) == ((1, "a"), V(3)))
    d = {"k": [V(1), 2]}
    print(d == {"k": [1, V(2)]}, d != {"k": [1, V(2)]}, d == {"k": [1, 3]})


test_tuple_dict_set()


def test_stdlib():
    from datetime import date, timedelta
    from fractions import Fraction
    from decimal import Decimal
    from collections import Counter, OrderedDict
    import uuid
    print(date(2020, 1, 1) in ["a", date(2020, 1, 1), 5], 5 in [date(2020, 1, 1), 5], timedelta(1) in [1, timedelta(1)])
    print(Fraction(3, 2) in [1, "x", 1.5], [1, Fraction(1, 3)].index(Fraction(1, 3)), [Decimal("1.5"), 1.5, "a"].count(1.5))
    print({Fraction(1, 2): 1, "a": 2}[0.5], {Decimal(1): "x", 2: "y"}[1], 2 in {Decimal(2), "a"})
    print([uuid.UUID(int=5), 5].index(5))


test_stdlib()


def test_fraction():
    from fractions import Fraction
    from decimal import Decimal
    print(1 in [Fraction(1), "a"], 0.5 in [Fraction(1, 2), 1], Decimal(2) in [2, Decimal(3)], [Fraction(1, 2)] == [0.5])


test_fraction()
