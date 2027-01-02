import gc
class N:
    def __init__(self): self.me = None; self.data = [1, 2]
def make():
    for i in range(1000):
        n = N(); n.me = n
make()
print(gc.collect() > 0, gc.isenabled())
gc.disable(); print(gc.isenabled()); gc.enable(); print(gc.isenabled())
print(gc.collect())
print(type(gc.get_count()), len(gc.get_count()))
