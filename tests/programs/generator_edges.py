# Failures at every point of a generator, and generators in other features.
def boom(n, at):
    if n == at:
        raise ValueError("at " + str(n))
    return "v" + str(n)

def gen(at):
    a = boom(0, at)
    b = [a, boom(1, at)]
    yield a + boom(2, at)
    try:
        y = yield [b[0] + boom(3, at), b[1]][0]
        for w in [boom(4, at), a]:
            yield w + boom(5, at)
        yield from (boom(i, at) + a for i in range(6, 9))
    except KeyError:
        yield "never"
    finally:
        b.append(boom(9, at))
    d = {boom(10, at): b}
    for k, v in d.items():
        yield k + str(len(v))
    return

for at in range(12):
    out: list[str] = []
    try:
        for i, s in enumerate(gen(at)):
            out.append(s)
    except ValueError as e:
        print(e, len(out))
    else:
        print("fine", out)
for stop in range(8):
    g = gen(99)
    for i in range(stop):
        next(g)
    try:
        if stop % 2:
            print(g.throw(KeyError("k")))
        else:
            print(next(g) if stop else "none")
    except KeyError as e:
        print("key", e)
    del g

def consume(it, n):
    total = ""
    for a, (b, c) in zip(range(n), zip(it, map(str, it))):
        total += b + c + str(a)
    return total
print(consume(gen(99), 2))
print(consume((boom(i, 3) for i in range(9)), 1))
try:
    print(consume((boom(i, 3) for i in range(9)), 4))
except ValueError as e:
    print(e)
try:
    print(any(boom(i, 2) == "v5" for i in range(4)))
except ValueError as e:
    print(e)

# decorated generator, generator as argument, default, class hook
def logged(f):
    def inner(n):
        print("calling")
        return f(n)
    return inner
@logged
def ups(n):
    for i in range(n):
        yield str(i)
print("".join(ups(3)))

class Bag:
    def __init__(self, items):
        self.items = items
    def each(self):
        return (x for x in self.items)
    def items_twice(self):
        for x in self.each():
            yield x, x + x
b = Bag(["a", "b"])
print(dict(b.items_twice()), list(b.each()))

def with_default(n, sep="-"):
    yield sep * n
print(next(with_default(3)), next(with_default(n=2, sep="+")))
def many(*args, **kw):
    for a in args:
        yield a
    for k, v in kw.items():
        yield v
print(list(many(1, 2, z=3)))
f = lambda n: (i * n for i in range(3))
print(list(f(4)))
def two_types(x):
    yield x
    yield x
print(list(two_types(1)), list(two_types("s")), list(two_types([1.5])))
def lists():
    acc = []
    for i in range(3):
        acc.append(i)
        yield acc
print([len(x) for x in lists()], list(lists()))
def bools_floats():
    flag = True
    r = 0.5
    while r < 4:
        got = yield (flag, r)
        flag = not flag
        r *= 2
print(list(bools_floats()))
def loops():
    for i in range(3):
        for j in "ab":
            if j == "b" and i == 1:
                break
            if i == 2:
                continue
            yield str(i) + j
    else:
        yield "else"
print(list(loops()))
def wh(n):
    while (n := n - 1) > 0:
        yield n
    yield n
print(list(wh(3)))
g1 = (print("side", x) for x in [1])
next(g1)


def closing_another():
    other = counting_up()
    yield next(other)
    other.close()
    yield list(other)


def counting_up():
    yield 1
    yield 2


print(list(closing_another()))
