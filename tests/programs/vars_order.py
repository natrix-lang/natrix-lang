class A:
    def __init__(self, k):
        if k: self.a = 1; self.b = 2
        else: self.b = 3; self.a = 4
print(vars(A(True)), vars(A(False)))
print(A(False).__dict__)
class B:
    def __init__(self): self.z = 1
    def more(self): self.y = 2; self.x = 3
    def other(self): self.x = 5; self.y = 6
b = B(); b.more(); print(vars(b)); c = B(); c.other(); print(vars(c), list(vars(c)))
for k, v in vars(c).items(): print(k, v)
del c.x; c.x = 1; print(vars(c))
