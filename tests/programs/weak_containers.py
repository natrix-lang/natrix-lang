import weakref
class Node:
    def __init__(self, v): self.v = v; self.parent = None; self.kids = []
    def add(self, k): k.parent = weakref.ref(self); self.kids.append(k); return k
r = Node(1); k = r.add(Node(2)); print(k.parent().v); r = None; print(k.parent())
class Named(weakref.ref):
    pass
class Cache:
    def __init__(self): self.c = weakref.WeakValueDictionary()
    def get(self, n):
        o = self.c.get(n)
        if o is None:
            o = Node(n); self.c[n] = o; print("made", n)
        return o
c = Cache(); p = c.get(1); q = c.get(1); print(p is q); del p, q; c.get(1); print(len(c.c))
obs = weakref.WeakSet()
n1 = Node(7); obs.add(n1)
for o in obs: print(o.v)
o = None; n1 = None; print(len(obs), list(obs))
try: weakref.ref(None)
except TypeError as e: print(e)
m = Node(8); w = weakref.ref(m); print(w == weakref.ref(m))
d = weakref.WeakKeyDictionary(); d[m] = 1; m = None; print(len(d))
