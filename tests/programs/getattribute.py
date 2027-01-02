class A:
    def __init__(self): self.x = 1; self.count = 0
    def __getattribute__(self, name):
        if name.startswith("secret"): raise AttributeError(name)
        if name == "magic": return 42
        return super().__getattribute__(name)
    def hello(self): return "hello"
a = A()
print(a.x, a.magic, a.hello())
try: a.secret1
except AttributeError as e: print("no", e)
print(hasattr(a, "secret"), getattr(a, "x"), getattr(a, "secret", 7))
class Log:
    def __init__(self): self.v = 5
    def __getattribute__(self, name):
        print("get", name)
        return object.__getattribute__(self, name)
    def f(self): return self.v
l = Log(); print(l.v); print(l.f())
l.v += 1
print(l.v)
class B:
    def __getattribute__(self, name):
        try: return super().__getattribute__(name)
        except AttributeError: return "default " + name
b = B(); b.y = 2
print(b.y, b.zzz)
class C:
    def __init__(self): self.a = 1
    def __getattribute__(self, name):
        return object.__getattribute__(self, name)
    def __getattr__(self, name): return "fallback " + name
print(C().a, C().q)
