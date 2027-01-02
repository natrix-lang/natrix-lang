from collections import UserDict

# No class has `__missing__` here.
d = UserDict({"a": 1}, b=2)
d["c"] = d.get("x", 0) + d["a"]
print(d, d.pop("a"), d.get("a"), "b" in d)
try:
    d["a"]
except KeyError as e:
    print("KeyError", e)
