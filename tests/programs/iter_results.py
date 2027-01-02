class A:
    def __iter__(self): return [1, 2].__iter__()
class B:
    def __init__(self): self.d = {"a": 1}
    def __iter__(self): return iter(self.d.items())
class C:
    def __iter__(self): return (x * x for x in range(3))
class D:
    def __iter__(self): return map(str, [1, 2])
class E:
    def __iter__(self): yield from "ab"
class F:
    def __iter__(self): return reversed([1, 2, 3])
class G:
    def __iter__(self): return zip([1], [2])
class H:
    def __iter__(self): return 5
class I:
    def __iter__(self): return [1, 2]
class J:
    def __init__(self): self.items = [3, 4]; self.it = iter(self.items)
    def __iter__(self): return self.it
class K:
    def __iter__(self): return iter(A())
class M:
    def __iter__(self): return enumerate("xy")
print(list(A()))
print(list(B()))
print(list(C()))
print(list(D()))
print(list(E()))
print(list(F()))
print(list(G()))
print(list(J()))
print(list(K()))
print(list(M()))
for v in A(): print(v)
def t(x):
    try: print(list(x))
    except TypeError as e: print(e)
t(H()); t(I())
try:
    for x in H(): print(x)
except TypeError as e: print(e)
try: print(next(iter(I())))
except TypeError as e: print(e)
class N:
    def __iter__(self): return self
    def __next__(self): raise StopIteration
print(list(N()))
class R:
    def __init__(self, k): self.k = k
    def __iter__(self):
        if self.k: return iter([1])
        return iter((2, 3))
print(list(R(1)), list(R(0)))
a, b = A(); print(a, b); print(*A(), 1 in A(), {*A()}, sorted(B()))
