class A:
    def __init__(self, n): self.n = n
    def __del__(self): print("del", self.n)
y = A("y")
def items(): return [("k", y)]
for k, v in items(): print(k, v.n)
k = v = None
y = None
print("-- 1")
y = A("y2")
v = y
print([v.n for v in [y]])
v = None; y = None
print("-- 2")
z = A("z")
def pairs():
    d = {"a": z}
    return [(k, q) for k, q in d.items() if q is not None]
pairs()
z = None
print("-- 3")
z = A("z2")
def last():
    for i, o in enumerate([z]): pass
    return o
last(); z = None
print("-- 4")
z = A("z3")
a, b = z, 1
a = None; z = None
print("-- 5")
z = A("z4")
z2 = [w for w in [z] if w.n][0]
z2 = None; z = None
print("-- 6")
