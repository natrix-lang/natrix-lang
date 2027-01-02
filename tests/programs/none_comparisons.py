class P:
    def __init__(self, n): self.n = n
    def __eq__(self, o):
        if o is None: 
            print("with none"); return self.n == 0
        return self.n == o.n
    def __hash__(self): return self.n
def find(n):
    return P(n) if n >= 0 else None
a = find(0); b = find(-1); c = find(3)
print(a == b, b == a, a == c, b == None, c == b, b == b)
print(a != b, b != a)
print([find(0)] == [find(-1)], [None, find(0)] == [None, None])
print(find(0) in [find(-1)], find(-1) in [find(0)], [find(0), None].index(None))
def same(x, y): return x == y
print(same(find(0), find(-1)), same(find(-1), find(0)))
d = {1: find(0)}
print(d.get(2) == d.get(1), d.get(1) == d.get(2))
class Q:
    def __eq__(self, o): return isinstance(o, Q)
q = Q() if a else None
n = None if a else Q()
print(q == n, n == q, q != n)
class L:
    def __init__(self, v): self.v = v
    def __lt__(self, o): return self.v < o.v
m = L(1) if a else None; k = None if a else L(2)
try: print(m < k)
except (TypeError, AttributeError) as e: print(type(e).__name__, e)
