import gc, sys
from dataclasses import dataclass
class Base:
    def __init__(self, n): self.n = n
    def __del__(self): print("base del", self.n)
class Sub(Base):
    def __del__(self):
        print("sub del", self.n)
        super().__del__()
s = Sub(1); del s
b = Base(2); b.__del__(); print("called"); del b
@dataclass
class D:
    x: int
    def __del__(self): print("D del", self.x)
def f():
    d = D(5)
    def inner(): return d.x
    return inner
g = f(); print(g()); g = None; print("after g")
def gen():
    d = D(6)
    try:
        yield 1
        yield 2
    finally: print("finally")
it = gen(); print(next(it)); it = None; print("after it")
class Res:
    alive = 0
    def __init__(self): Res.alive += 1
    def __del__(self): Res.alive -= 1
rs = [Res() for _ in range(5)]; print(Res.alive); rs.pop(); print(Res.alive); rs.clear(); print(Res.alive)
class Node:
    def __init__(self, n): self.n = n; self.other = None
    def __del__(self): print("node", self.n)
a, b2 = Node(1), Node(2); a.other = b2; b2.other = a
del a, b2
print("collect"); gc.collect(); print("collected")
class Lazarus:
    def __del__(self): saved.append(self); print("saved")
saved = []
z = Lazarus(); del z; print(len(saved)); saved.clear(); print("gone")
def deep(n):
    d = D(n)
    if n: deep(n - 1)
    print("leave", n)
deep(2)
def err():
    d = D(9)
    raise KeyError("k")
try: err()
except KeyError as e: print("caught", e)
print("end caught")
x = {"k": D(10)}; x["k"] = D(11); print("replaced"); del x["k"]; print("deleted")
t = (D(12), D(13)); t = None
with_list = [D(14), D(15)]; with_list[0] = None; print("slot")
lam = (lambda o=D(16): o.x); print(lam()); del lam; print("lam gone")
