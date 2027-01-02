import importlib
from importlib import import_module as load
import math as first


def area(x):
    lib = first
    other = lib
    return other.sqrt(x)


m = importlib.import_module("math")
js = load("json")
math = __import__("math")
print(m.pi, js.dumps([1]), math.e, area(9))
try:
    np = importlib.import_module("numpy_missing")
except ImportError as e:
    print(e.name, e)
    np = None
print(np is None)
try:
    fast = load("ujson_missing")
except ImportError:
    fast = load("json")
print(fast.loads("[1, 2]"))
