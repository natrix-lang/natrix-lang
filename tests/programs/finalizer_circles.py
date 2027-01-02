import gc
class Node:
    def __init__(self, name):
        self.name = name
        self.links = []
    def __del__(self):
        print("del", self.name, [n.name for n in self.links])
def ring(names):
    nodes = [Node(n) for n in names]
    for a, b in zip(nodes, nodes[1:] + nodes[:1]):
        a.links.append(b)
ring("abc")
print("made")
print(gc.collect())
print(gc.collect())
class Owner:
    def __init__(self):
        self.items = [1, 2, 3]
        self.gen = self.run()
        next(self.gen)
    def run(self):
        try:
            for x in self.items:
                yield x
        finally:
            print("closed", self.items)
o = Owner()
del o
print(gc.collect() > 0)
class Plain:
    def __init__(self):
        self.it = iter([self])
p = Plain(); del p
print(gc.collect() > 0)
class Back:
    def __init__(self, name): self.name = name; self.me = self
    def __del__(self):
        print("back", self.name)
        kept.append(self)
kept = []
Back("x"); Back("y")
gc.collect()
print(len(kept), kept[0].name, kept[0].me is kept[0])
kept.clear()
print(gc.collect())
print(gc.isenabled()); gc.disable(); print(gc.isenabled()); gc.enable()
print(gc.get_threshold())
def scope():
    n = Node("local")
    n.links.append(n)
    f = lambda: n
    n2 = Node("captured")
    def g(): return n2
    return g
h = scope()
print("scoped", h().name)
del h
print(gc.collect())
class Ctx:
    def __init__(self, n): self.n = n
    def __enter__(self): print("enter", self.n); return self
    def __exit__(self, *a): print("exit", self.n)
    def __del__(self): print("del ctx", self.n)
with Ctx(1) as c: print("in")
with Ctx(2): print("in 2")
print("after with")
