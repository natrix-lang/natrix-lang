# Each call of a function makes its classes anew, with variables of their own.
def counter(n):
    class Counter:
        count = 0
        items = []
        start = n
        double = start * 2

        def __init__(self):
            Counter.count += 1
            self.items.append(n)

        def total(self):
            return self.count + sum(Counter.items)

    return Counter


A = counter(1)
B = counter(2)
A()
a = A()
b = B()
print(A.count, B.count, A.items, B.items, A.start, B.start, A.double, B.double)
print(a.count, b.count, a.total(), b.total(), a.start)


def sums():
    class Local:
        total = 0

        def add(self, k):
            Local.total += k
            return Local.total

    x = Local()
    x.add(1)
    return x.add(2)


print(sums(), sums())


def tagged(v):
    class T:
        tag = v
        kind = "constant"

        def get(self):
            return T.tag, T.kind

    return T()


x, y = tagged("a"), tagged("b")
print(x.get(), y.get(), x.tag, y.tag, y.kind)


def nested(depth):
    class Level:
        seen = [depth]

    if depth:
        inner = nested(depth - 1)
        Level.seen.extend(inner.seen)
    return Level()


print(nested(3).seen)


def own(n):
    class Own:
        made = 0
        name = n

        def __init__(self):
            type(self).made += 1

        def get(self):
            return self.__class__.name, type(self).made

    return Own


C, D = own("c"), own("d")
c = C()
C()
d = D()
print(c.get(), d.get(), C.made, D.made)
