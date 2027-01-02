def f(x): return x
print(hasattr(f, "cache"), getattr(f, "cache", "none"))
try: f.cache
except AttributeError as e: print(e)
def g(): return 1
try: print(g.calls)
except AttributeError as e: print("no", e)
g.calls = 2
print(g.calls)
if not hasattr(f, "n"): f.n = 0
f.n += 1
print(f.n, hasattr(f, "zzz"))
def h(): pass
try: print(h.never)
except AttributeError as e: print(e)
