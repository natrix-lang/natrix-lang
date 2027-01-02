# Containers that nothing fills.

def test_empty_4():
    class S:
        def __init__(self): self.items = []; self.d = {}
    s = S(); print(s.items, s.d, len(s.items))
    for i in s.items: print(i)


test_empty_4()


def test_empty_10():
    groups = {}
    groups["a"] = []
    print(groups, groups["a"] == [], sorted(groups["a"]), sum(groups["a"]), max(groups["a"], default=None))


test_empty_10()


def test_empty_11():
    def f(xs=[]): return xs
    print(f(), f([1]), list(f()))


test_empty_11()


def test_empty_12():
    import json
    print(json.dumps([]), json.dumps({"a": [], "b": {}}), list(zip([], [1])), [x for x in []], dict([]), set([]), tuple([]), list(map(str, [])))


test_empty_12()


def test_empty_19():
    class A:
        def __init__(self): self.on = []; self.m = {}
        def fire(self, x):
            for f in self.on: f(x)
            for k in self.m: print(k)
            for k, v in self.m.items(): print(k, v)
            return [f(x) for f in self.on], {k: 1 for k in self.m}
    print(A().fire(3))


test_empty_19()


def test_empty_20():
    plugins = []
    names = [p.name for p in plugins]
    print(names, sum(1 for p in plugins), any(p.ok for p in plugins), sorted(names), ", ".join(names))


test_empty_20()


def test_empty_21():
    xs = []
    total = 0
    for x in xs: total += x
    else: print("else")
    print(total)


test_empty_21()
