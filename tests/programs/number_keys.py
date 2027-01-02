from decimal import Decimal
from fractions import Fraction
d = {Decimal(1): "a", 2: "b"}
print(d[1], d[Decimal(2)], len({Decimal(1), 1, 1.0}), 1 in d)
e = {Decimal("2.50"): "x", Fraction(7, 2): "y", 0.1: "z", 10 ** 30: "big", float("inf"): "inf"}
print(e[2.5], e[3.5], e.get(Fraction(1, 10)), e.get(Decimal("0.1")), e[Decimal("1e30")], e[Decimal("Infinity")], len(e))
print([1, 2.5] == [Decimal(1), Decimal("2.5")], len({0, Decimal("-0.0"), Decimal("3"), 3.0}))
print("%d %5.1f %s %i%% %-4d| %.2e" % (Decimal("1.7"), Decimal("2.25"), Decimal(3), Decimal(4), Fraction(9, 2), Fraction(1, 3)))
print("%d" % Decimal("-7.9"))
i = Decimal("2")
h = Fraction(1, 2)
print(2.0 in {i: 1}, 2 in {i: 1}, 2 in {i}, i in {2: 1}, i in {2, 3}, i in {2.0: 1}, 0.5 in {h: 1}, h in {0.5}, {i: 5}.get(2), {2: 5}.get(i), {h: 1}[0.5])
n = Decimal(-1)
print(-1 in {n: 1}, n in {-1: 1}, -2 in {n}, Fraction(-2) in {-2, 5}, n in [1, -1], 7 in [n], [1, 2].count(2), float("-inf") in {Decimal("-Infinity"): 1})
