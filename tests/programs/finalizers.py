import gc
class A:
    def __init__(self, n): self.n = n
    def __del__(self): print("del", self.n)
class Box:
    def __init__(self, *items): self.a, self.b = items
print("temp", A(1).n)
def f():
    x = A("fx"); y = A("fy"); z = A("fz")
    print("in f")
f()
l = [A("l1"), A("l2"), A("l3")]
l.clear(); print("-- clear")
l = [A("l1"), A("l2"), A("l3")]
del l[0:2]; print("-- slice")
l = []; print("-- rebound")
t = (A("t1"), A("t2")); del t; print("-- tuple")
d = {1: A("d1"), 2: A("d2")}; d[1] = A("d1b"); print("-- set item"); del d[2]; print('-- del item'); d = {}; print("-- dict")
b = Box(A("b1"), Box(A("b2"), A("b3"))); del b; print("-- box")
b = Box([A("x1"), A("x2")], A("x3")); del b; print("-- box2")
def g(x): raise ValueError("bad")
def h():
    a = A("h local")
    g(A("arg"))
try: h()
except ValueError as e: print("handler", e)
print("after handler")
try: h()
except ValueError: print("handler2")
print("after 2")
def k(a): print("k", a.n); a = None; print("k end")
k(A("karg")); print("--")
x = [A("c1").n, A("c2").n]; print(x)
for i in range(2): v = A(i)
print("loop done")
class R:
    def __del__(self):
        global saved
        saved = self; print("resurrect")
r = R(); del r; print("saved", saved is not None); saved = None; print("gone")
p = A("p"); q = A("q"); p.o = q; q.o = p
del p, q; print("circle"); print(gc.collect())
class N:
    def __init__(self): self.me = self
n = N(); del n; print(gc.collect())
n = N(); n.l = [1, n]; n.d = {1: n}; del n; print(gc.collect())
def gen():
    a = A("gen local")
    try: yield 1
    finally: print("gen closing")
s = gen(); next(s); del s; print("-- gen")
g1 = A("global1"); g2 = A("global2"); _g3 = A("global3"); a0 = A("global0")
c1 = A("circ1"); c2 = A("circ2"); c1.o = c2; c2.o = c1
print("end")
