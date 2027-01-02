class A:
    def hi(self): return "A.hi"
    def add(self, n): return n + 1
class B(A):
    def hi(self):
        s = super()
        return "B+" + s.hi()
    def add(self, n):
        parent = super()
        f = parent.add
        return f(n) * 2
    def both(self):
        sup = super(B, self)
        return [sup.hi(), sup.add(1)]
class C(B):
    def hi(self):
        base = super()
        def inner(): return base.hi()
        return inner()
b = B(); print(b.hi(), b.add(3), b.both())
print(C().hi())
