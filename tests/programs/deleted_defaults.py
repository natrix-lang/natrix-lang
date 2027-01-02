from dataclasses import dataclass, field
import time
LIMIT = 5
def start(): return 7
@dataclass
class P:
    x: int
    y: int = LIMIT + 1
    z: int = start()
    t: tuple = (1, LIMIT)
    l: list = field(default_factory=list)
p = P(1, 2, 3)
del p.y; print(p.y)
del p.z; print(p.z)
p.y = 9; print(p.y, P.y, P.z)
del p.t; print(p.t)
del p.l
try: print(p.l)
except AttributeError as e: print(e)
del p.x
try: p.x
except AttributeError as e: print(e)
try:
    del p.y; del p.y
except AttributeError as e: print("twice", e)
print(p.y)
