import gc
class T:
    def __init__(self, n): self.n = n; self.cb = None
    def __del__(self): print("del", self.n)
def setup():
    t = T(1)
    t.cb = lambda: t.n
    return t.cb()
print(setup()); print("before"); gc.collect(); print("after")
class G:
    def __init__(self, n): self.n = n; self.it = self.walk()
    def walk(self):
        yield self.n
        yield self.n + 1
    def __del__(self): print("del G", self.n)
g = G(5); print(next(g.it)); del g; gc.collect(); print("g gone")
class Stack:
    def __init__(self): self.items = []
    def __enter__(self): print("enter"); return self
    def __exit__(self, *a): print("exit")
    def __del__(self): print("stack del")
with Stack() as s: s.items.append(1)
s = None; print("x")
with Stack(): print("body")
print("y")
def f(a, b=None):
    a = None
    print("in f")
f(T(7)); print("z")
def ret(): return T(8)
ret(); print("dropped")
q = [ret() for _ in range(2)]; q = q[:1]; print("sliced"); q += [ret()]; q.pop(0); print("popped")
for o in [T(20), T(21)]: print("loop", o.n)
o = None; print("end loop")
d = {1: T(30)}; d.pop(1); print("dp"); d[2] = T(31); d.clear(); print("dc")
s2 = {T(40)}; s2.clear(); print("sc")
def g2():
    try: raise ValueError(T(50))
    except ValueError as e: print("exc", e.args[0].n)
g2(); print("after exc")
x = T(60) if d else T(61); x = None
import functools
p = functools.partial(lambda t: t.n, T(70)); print(p()); p = None; print("partial")
