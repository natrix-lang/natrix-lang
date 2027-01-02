class V:
    def __init__(self, n): self.n = n
    def __eq__(self, o):
        print("eq", self.n, o.n); return self.n == o.n
    def __ne__(self, o):
        print("ne", self.n, o.n); return self.n != o.n
a, b, c = V(1), V(2), V(3)
print(a != b != c)
print(a != a != c)
print(a == a != c)
print([V(1)] != [V(1)])
class Only:
    def __ne__(self, o): return True
x = Only()
print(x != x, x == x, [x] != [x], x != 1)
