from collections import UserDict, UserList


class Lower(UserDict):
    def __setitem__(self, key, value):
        super().__setitem__(key.lower(), value)

    def __getitem__(self, key):
        return super().__getitem__(key.lower())


d = Lower({"A": 1, "b": 2})
d["C"] = 3
d.update(D=4)
print(d, d["a"], d.get("B"), d.get("zz", 9), len(d), "c" in d, list(d))
print(list(d.items()), sorted(d.values()), d.pop("c"), d)
del d["d"]
for k in d:
    print(k, d[k])
print(d == {"a": 1, "b": 2}, d.setdefault("Q", 5), d.data)
try:
    d["nope"]
except KeyError as e:
    print("KeyError", e)


class Default(UserDict):
    def __missing__(self, key):
        return key * 2


e = Default()
e["a"] = "b"
print(e["a"], e["xy"], e)
print(isinstance(e, dict), isinstance(e, UserDict), bool(UserDict()), UserDict(a=1) | {"b": 2})


class Stack(UserList):
    def push(self, x):
        self.append(x)

    def top(self):
        return self[-1]


s = Stack([1, 2])
s.push(3)
print(s, s.top(), len(s), s + [4], s[0:2], 2 in s, s == [1, 2, 3], type(s[:1]).__name__)
s.extend([9, 7])
s.sort()
s[0] = 5
print(s, s.index(9), s.count(5), s.pop(), list(s), [x for x in s], s * 2)
w = UserList("ab")
w.insert(0, "z")
w += ["q"]
print(w, UserList([1]) < UserList([2]), sorted(w))
