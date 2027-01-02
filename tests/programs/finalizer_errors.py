class A:
    def __init__(self, n): self.n = n
    def __del__(self): print("del", self.n)
def inner(a):
    b = A("b")
    raise KeyError(a.n)
def outer():
    c = A("c")
    try:
        inner(A("a"))
    finally:
        print("finally")
def keeps():
    d = A("d")
    try:
        outer()
    except KeyError as e:
        print("caught", e)
        return 1
    finally:
        print("last")
print(keeps())
saved = []
try:
    outer()
except KeyError as e:
    saved.append(e)
print("saved")
saved.clear()
print("cleared")
def gen():
    x = A("gx")
    for i in range(3):
        y = A("gy" + str(i))
        yield i
for v in gen():
    print("v", v)
    if v == 1: break
print("after gen")
class Bad:
    def __init__(self):
        self.a = A("part")
        raise ValueError("no")
    def __del__(self): print("bad del")
try: Bad()
except ValueError as e: print(e)
print("nested")
class Outer:
    def __init__(self): self.x = A("o.x"); self.y = [A("o.y0"), A("o.y1")]; self.z = {"k": A("o.z")}
    def __del__(self): t = A("temp in del"); print("outer del")
Outer()
print("calls")
def run(*args, **kw): print("run", len(args), len(kw))
run(A("p1"), A("p2"), k=A("p3"))
x = A("x1") if True else None
x = A("x2")
a = b = A("both"); a = None; print("one left"); b = None
def main():
    q = A("q")
    raise RuntimeError("end")
try: main()
except RuntimeError as e: print(e)
