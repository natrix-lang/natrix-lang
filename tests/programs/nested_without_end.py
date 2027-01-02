# Lists, tuples and dicts that hold others like themselves, as deep as the program makes them.

def test_parser():
    def parse(s):
        def go(i):
            out = []
            while i < len(s) and s[i] != ")":
                if s[i] == "(":
                    sub, i = go(i + 1)
                    out.append(sub)
                elif s[i] == " ": i += 1
                else:
                    out.append(s[i]); i += 1
            return out, i + 1
        return go(0)[0]
    print(parse("(a (b c) (d (e)))"))


test_parser()


def test_lisp():
    def tokenize(s): return s.replace("(", " ( ").replace(")", " ) ").split()
    def read(tokens):
        t = tokens.pop(0)
        if t == "(":
            L = []
            while tokens[0] != ")": L.append(read(tokens))
            tokens.pop(0)
            return L
        try: return int(t)
        except ValueError: return t
    def ev(x, env):
        if isinstance(x, str): return env[x]
        if not isinstance(x, list): return x
        if x[0] == "if": return ev(x[2], env) if ev(x[1], env) else ev(x[3], env)
        args = [ev(a, env) for a in x[1:]]
        if x[0] == "+": return sum(args)
        if x[0] == "*":
            r = 1
            for a in args: r *= a
            return r
        return args[0] - args[1]
    ast = read(tokenize("(+ 1 (* 2 x) (if (- 1 1) 5 (+ 3 4)))"))
    print(ast, ev(ast, {"x": 10}))


test_lisp()


def test_linked_list():
    def build(n):
        x = None
        for i in range(n): x = [i, x]
        return x
    p = build(4); print(p)
    t = 0
    while p is not None: t += p[0]; p = p[1]
    print(t)


test_linked_list()


def test_tuple_tree():
    def tree(d): return (tree(d-1), d, tree(d-1)) if d else None
    def total(t):
        if t is None: return 0
        l, v, r = t
        return total(l) + v + total(r)
    print(tree(2), total(tree(5)))


test_tuple_tree()


def test_dict_trie():
    root = {}
    for w in ["ab", "ac", "b"]:
        n = root
        for c in w: n = n.setdefault(c, {})
        n["$"] = True
    print(root, "a" in root, root["a"]["b"]["$"])


test_dict_trie()


def test_huffman():
    import heapq
    def huff(freq):
        h = [[w, [s, ""]] for s, w in freq.items()]
        heapq.heapify(h)
        while len(h) > 1:
            lo = heapq.heappop(h); hi = heapq.heappop(h)
            for p in lo[1:]: p[1] = "0" + p[1]
            for p in hi[1:]: p[1] = "1" + p[1]
            heapq.heappush(h, [lo[0] + hi[0]] + lo[1:] + hi[1:])
        return sorted(h[0][1:])
    print(huff({"a": 5, "b": 2, "c": 1}))


test_huffman()


def test_huffman_tuples():
    import heapq
    def huff(f):
        h = [(w, i, s) for i, (s, w) in enumerate(sorted(f.items()))]
        heapq.heapify(h); k = len(h)
        while len(h) > 1:
            a = heapq.heappop(h); b = heapq.heappop(h)
            heapq.heappush(h, (a[0] + b[0], k, (a[2], b[2]))); k += 1
        codes = {}
        def walk(n, p):
            if isinstance(n, tuple): walk(n[0], p + "0"); walk(n[1], p + "1")
            else: codes[n] = p
        walk(h[0][2], "")
        return codes
    print(huff({"a": 5, "b": 2, "c": 1, "d": 1}))


test_huffman_tuples()


def test_json_nested():
    import json
    def nest(n):
        x = 1
        for i in range(n): x = [i, x, {"k": x}]
        return x
    print(json.dumps(nest(3)), json.loads(json.dumps(nest(2))) == nest(2))


test_json_nested()


def test_classes_in_tree():
    class Num:
        def __init__(self, v): self.v = v
        def __repr__(self): return f"Num({self.v})"
    def parse(ts):
        out = []
        while ts:
            t = ts.pop(0)
            if t == "(": out.append(parse(ts))
            elif t == ")": return out
            elif t.isdigit(): out.append(Num(int(t)))
            else: out.append(t)
        return out
    t = parse(list("(1a(2b)3)"))
    print(t)
    def add(t):
        if isinstance(t, Num): return t.v
        if isinstance(t, list): return sum(add(x) for x in t)
        return 0
    print(add(t))


test_classes_in_tree()


def test_calc_tuples():
    def expr(s, i):
        l, i = term(s, i)
        while i < len(s) and s[i] in "+-":
            op = s[i]; r, i = term(s, i + 1); l = (op, l, r)
        return l, i
    def term(s, i):
        l, i = atom(s, i)
        while i < len(s) and s[i] in "*/":
            op = s[i]; r, i = atom(s, i + 1); l = (op, l, r)
        return l, i
    def atom(s, i):
        if s[i] == "(":
            e, i = expr(s, i + 1); return e, i + 1
        if s[i] == "-":
            e, i = atom(s, i + 1); return ("neg", e), i
        j = i
        while j < len(s) and s[j].isdigit(): j += 1
        return int(s[i:j]), j
    def ev(e):
        if isinstance(e, int): return e
        if e[0] == "neg": return -ev(e[1])
        op, a, b = e
        x, y = ev(a), ev(b)
        return x + y if op == "+" else x - y if op == "-" else x * y if op == "*" else x // y
    t, _ = expr("2*(3+4)-5*-(1+1)", 0)
    print(t, ev(t))


test_calc_tuples()


def test_flatten_generator():
    def flat(x):
        for i in x:
            if isinstance(i, (list, tuple)): yield from flat(i)
            else: yield i
    def build(n): return [n, build(n - 1), (n, "x")] if n else [0]
    b = build(3)
    print(b, list(flat(b)))


test_flatten_generator()


def test_merge_dicts():
    def merge(a, b):
        out = dict(a)
        for k, v in b.items():
            if k in out and isinstance(out[k], dict) and isinstance(v, dict): out[k] = merge(out[k], v)
            else: out[k] = v
        return out
    print(merge({"a": {"b": 1, "c": {"d": 2}}, "x": 1}, {"a": {"c": {"e": 3}}, "y": [1]}))


test_merge_dicts()


def test_nested_mutate():
    x = []
    cur = x
    for i in range(4):
        n = [i]; cur.append(n); cur = n
    print(x); x[0][1][1].append("z"); print(x, len(x[0]))
    x[0] = 5; print(x); x.insert(0, [[[]]]); print(x, x[::-1], x + [1], sorted([3, 1]), x * 2)


test_nested_mutate()


def test_bst_lists():
    def insert(t, v):
        if not t: return [v, [], []]
        if v < t[0]: t[1] = insert(t[1], v)
        else: t[2] = insert(t[2], v)
        return t
    def walk(t): return walk(t[1]) + [t[0]] + walk(t[2]) if t else []
    t = []
    for v in [5, 2, 8, 1, 9]: t = insert(t, v)
    print(t, walk(t))


test_bst_lists()


def test_pattern_match():
    def simp(e):
        match e:
            case ("+", 0, x) | ("+", x, 0): return simp(x)
            case (op, a, b): return (op, simp(a), simp(b))
            case _: return e
    print(simp(("+", 0, ("*", ("+", 0, 1), "x"))))


test_pattern_match()
