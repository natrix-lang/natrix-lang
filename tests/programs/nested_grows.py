# Values of a new type in lists that hold others like themselves.

def test_widen_append():
    def build(n):
        x = []
        for i in range(n): x = [x, i]
        return x
    a = build(12)
    a.append((1, "z"))
    v = a[2]
    print(a, isinstance(v, tuple), len(v), v[1])
    for y in a:
        if isinstance(y, tuple): print("tuple", y[0])
        elif isinstance(y, list): print("list", len(y))
        else: print("other", y)


test_widen_append()


def test_widen_inner():
    def build(n):
        x = []
        for i in range(n): x = [x, i]
        return x
    a = build(12)
    inner = a[0][0]
    inner.append({1, 2})
    inner.append(2.5)
    w = a[0][0][2]
    print(isinstance(w, set), 2 in w, a[0][0][3] * 2)
    def walk(x):
        if isinstance(x, set): return sum(x)
        if isinstance(x, list): return sum(walk(i) for i in x)
        return x
    print(walk(a))


test_widen_inner()


def test_widen_alias():
    def build(n):
        x = []
        for i in range(n): x = [x, i]
        return x
    class Box:
        def __init__(self, x): self.x = x
    b = Box(build(11))
    c = b.x
    c[0] = "text"
    print(b.x[0].upper(), c)
    d = {"k": c}
    d["k"].append({"q": 1})
    print(b.x[2]["q"])


test_widen_alias()


def test_widen_param():
    def build(n):
        x = []
        for i in range(n): x = [x, i]
        return x
    def put(t, v): t.append(v)
    a = build(10)
    put(a, "s"); put(a, (1, 2)); put(a[0], 1.5)
    print(a[2] + "!", a[3][1], a[0][2] / 2)


test_widen_param()
