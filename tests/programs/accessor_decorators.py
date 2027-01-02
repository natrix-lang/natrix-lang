import functools
def log(f):
    @functools.wraps(f)
    def inner(*a):
        print("call", f.__name__, len(a)); return f(*a)
    return inner
def twice(f):
    def inner(self): return f(self) * 2
    return inner
class A:
    def __init__(self, r): self.r = r
    @property
    @log
    def area(self): return self.r * 3
    @property
    @twice
    @log
    def size(self): return self.r
    @staticmethod
    @log
    def make(n): return A(n)
    @classmethod
    @log
    def build(cls, n): return cls(n + 1)
a = A(2)
print(a.area, a.size, A.make(5).r, A.build(5).r)
def outer(p):
    return p
class B:
    @outer
    @property
    def x(self): return 5
    @outer
    @staticmethod
    def s(n): return n + 1
    @outer
    @classmethod
    def c(cls): return cls.__name__
print(B().x, B.s(1), B.c(), B().c())
def reg(f):
    names.append(f.__name__); return f
names = []
class C:
    @reg
    @staticmethod
    def one(): return 1
    @staticmethod
    @reg
    def two(): return 2
print(C.one(), C.two(), names)
