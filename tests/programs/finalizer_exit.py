import sys
class A:
    def __init__(self, n): self.n = n
    def __del__(self): print("del", self.n)
a = A(1); b = [A(2), A(3)]; c = {"x": A(4)}
def f():
    l = A(5)
    sys.exit(0)
f()
