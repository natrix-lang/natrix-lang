import sys
import os
import json

try:
    import numpy_missing.linalg
except ImportError as e:
    print(e.name, e.path, e)
try:
    from math import nope
except ImportError as e:
    print(e.name, e.name_from, e.msg)
sys.path.insert(0, "libs")
sys.path.append("more")
print(len(sys.path) >= 3, sys.path[0], sys.path[-1], "json" in sys.modules, "numpy_missing" in sys.modules, "os" in sys.modules)


class A:
    pass


print([sys.getsizeof(x) for x in (0, 1, -5, 2**30, 2**60, 1.5, True, None, 1j)])
print([sys.getsizeof(x) for x in ("", "abc", "€uro", "😀")], sys.getsizeof(b"ab"), sys.getsizeof((1, 2)), sys.getsizeof([]), sys.getsizeof([1, 2, 3]))
for n in (0, 2, 5, 6, 11, 22, 100, 400, 90000):
    print(sys.getsizeof({i: 0 for i in range(n)}), sys.getsizeof({str(i): 0 for i in range(n)}), sys.getsizeof(set(range(n))), sys.getsizeof(list(range(n))))
print(sys.getsizeof({"a": 1}), sys.getsizeof(A()))
