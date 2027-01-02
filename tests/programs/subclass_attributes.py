class Base:
    def __init__(self): self.a = 1
    def show(self): return self.val
class One(Base):
    def __init__(self): super().__init__(); self.val = 1
class Two(Base):
    def __init__(self): super().__init__(); self.val = "two"
for o in [One(), Two()]: print(o.val, o.show())
class S1(Base):
    def set(self): self.extra = 1
class S2(Base):
    def set(self): self.extra = 2
for s in [S1(), S2()]:
    s.set(); print(s.extra)
