class Meta(type):
    registry = []
    def __new__(mcs, name, bases, ns):
        cls = super().__new__(mcs, name, bases, ns)
        mcs.registry.append(name)
        return cls
class Base(metaclass=Meta): pass
class X(Base): pass
class Y(X): pass
print(Meta.registry, type(X) is Meta, type(X).__name__)
class Single(type):
    _inst = {}
    def __call__(cls, *args, **kw):
        if cls not in cls._inst:
            cls._inst[cls] = super().__call__(*args, **kw)
        return cls._inst[cls]
class DB(metaclass=Single):
    def __init__(self, n=1): self.n = n; print("init", n)
a = DB(5); b = DB(6)
print(a is b, b.n)
class WithInit(type):
    def __init__(cls, name, bases, ns):
        super().__init__(name, bases, ns)
        cls.tag = name.lower()
        print("made", name, len(bases))
class T(metaclass=WithInit): pass
class U(T): pass
print(T.tag, U.tag)
class Named(type):
    def hello(cls): return "hi " + cls.__name__
    @property
    def size(cls): return len(cls.__name__)
    def __len__(cls): return 3
    def __repr__(cls): return "<" + cls.__name__ + ">"
    def __iter__(cls): return iter([1, 2])
    def __getitem__(cls, k): return k * 2
    def __contains__(cls, k): return k == 1
class V(metaclass=Named): pass
print(V.hello(), V.size, len(V), V, list(V), V[4], 1 in V, 2 in V)
