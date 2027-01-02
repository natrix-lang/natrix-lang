import weakref, gc, copy
class A:
    def __init__(self, n): self.n = n
    def __repr__(self): return f"A({self.n})"
a = A(1)
r = weakref.ref(a)
print(r() is a, r().n)
print(weakref.getweakrefcount(a))
del a
print(r() is None, r())
def gone(ref): print("gone", ref() is None)
b = A(2)
r1 = weakref.ref(b, gone); r2 = weakref.ref(b, lambda ref: print("second"))
b = None
print("--")
c = A(3)
rc = weakref.ref(c, gone)
del rc
del c
print("no callback")
cache = weakref.WeakValueDictionary()
x = A("x"); y = A("y")
cache["x"] = x; cache["y"] = y
print(len(cache), sorted(cache), cache["x"], cache.get("z"), "y" in cache)
del x
print(len(cache), list(cache.items()), cache.get("x", "none"))
try: cache["x"]
except KeyError as e: print("KeyError", e)
for k, v in cache.items(): print(k, v)
k = v = None
del y
print(len(cache), dict(cache))
class Key:
    def __init__(self, n): self.n = n
    def __eq__(self, o): return self.n == o.n
    def __hash__(self): return hash(self.n)
w = weakref.WeakKeyDictionary()
k1, k2 = Key(1), Key(2)
w[k1] = "one"; w[k2] = "two"
print(len(w), w[Key(1)], w[k2], Key(3) in w, k1 in w)
del k1
print(len(w), [k.n for k in w.keys()], list(w.values()))
s = weakref.WeakSet()
o1 = A("o1"); o2 = A("o2")
s.add(o1); s.add(o2); s.add(o1)
print(len(s), o1 in s, sorted(o.n for o in s))
del o1
print(len(s), [o.n for o in s])
def bye(name, extra=0): print("bye", name, extra)
f1 = A("f1")
fin = weakref.finalize(f1, bye, "f1", extra=5)
print(fin.alive)
del f1
print(fin.alive, fin())
f2 = A("f2")
fin2 = weakref.finalize(f2, bye, "f2")
fin2(); fin2()
print(fin2.alive)
f3 = A("f3"); fin3 = weakref.finalize(f3, bye, "at exit 3")
f4 = A("f4"); fin4 = weakref.finalize(f4, bye, "at exit 4")
f5 = A("f5"); fin5 = weakref.finalize(f5, bye, "never"); fin5.atexit = False
class Tree:
    def __init__(self, parent=None):
        self._parent = weakref.ref(parent) if parent is not None else None
        self.children = []
        if parent is not None: parent.children.append(self)
    @property
    def parent(self): return self._parent() if self._parent is not None else None
    def __del__(self): print("tree del", len(self.children))
t = Tree(); u = Tree(t); v2 = Tree(u)
print(u.parent is t, t.parent is None, v2.parent.parent is t)
del u, v2
print("drop tree"); del t
print("dropped")
class Cyc:
    def __init__(self): self.me = self
cy = Cyc(); rcy = weakref.ref(cy, gone); del cy
print(rcy() is not None); print(gc.collect() > 0); print(rcy())
class Subject:
    def __init__(self): self.obs = []
    def attach(self, o): self.obs.append(weakref.ref(o))
    def notify(self):
        for r in self.obs:
            o = r()
            if o is not None: o.update()
            else: print("dead observer")
class Ob:
    def __init__(self, n): self.n = n
    def update(self): print("update", self.n)
sub = Subject(); ob1 = Ob(1); ob2 = Ob(2)
sub.attach(ob1); sub.attach(ob2); sub.notify(); del ob1; sub.notify()
try: weakref.ref(5)
except TypeError as e: print(e)
try: weakref.ref([1])
except TypeError as e: print(e)
q1 = A("q"); print(weakref.ref(q1) == weakref.ref(q1), hash(weakref.ref(q1)) == hash(q1), {weakref.ref(q1): 1}[weakref.ref(q1)])
def deco():
    def inner(): return 1
    return inner
fn = deco(); rf = weakref.ref(fn); print(rf() is fn, rf()())
print("end")
