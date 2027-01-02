import json
from collections import OrderedDict
from datetime import date, datetime
from decimal import Decimal


class Point:
    def __init__(self, x, y):
        self.x = x
        self.y = y

    def __repr__(self):
        return f"Point({self.x!r}, {self.y!r})"


def hook(d):
    if "x" in d and "y" in d:
        return Point(d["x"], d["y"])
    return d


text = '{"a": [{"x": 1, "y": 2.5}, {"x": "s", "y": null}], "b": {"c": 3}, "p": {"x": 1, "y": 2}}'
data = json.loads(text, object_hook=hook)
print(data)
print(data["p"].x + 1, data["a"][0].y, type(data["b"]).__name__)
for item in data["a"]:
    print(item.x, isinstance(item, Point))


class Encoder(json.JSONEncoder):
    def default(self, o):
        if isinstance(o, Point):
            return {"x": o.x, "y": o.y}
        if isinstance(o, (date, datetime)):
            return o.isoformat()
        if isinstance(o, set):
            return sorted(o)
        return super().default(o)


print(json.dumps([Point(1, 2), date(2024, 5, 6), {3, 1}], cls=Encoder))
print(json.dumps({"p": Point(1, 2)}, cls=Encoder, indent=2, sort_keys=True))
print(Encoder().encode({"a": Point(3, 4)}))
try:
    json.dumps([1j], cls=Encoder)
except TypeError as e:
    print(e)
prices = json.loads('{"price": 1.10, "n": 3, "l": [2.50]}', parse_float=Decimal)
print(prices, prices["price"] + prices["l"][0])
print(json.loads('[1, 2.5, "x", NaN, -Infinity]', parse_int=float, parse_constant=lambda c: "<" + c + ">"))
print(json.loads('{"b": 1, "a": {"z": 2, "z": 3}}', object_pairs_hook=lambda pairs: pairs[0][0]))
print(json.loads('{"b": 1, "a": {"z": 2, "z": 3}}', object_pairs_hook=OrderedDict))
print(json.loads('"a\tb"', strict=False))
try:
    json.loads('[1, {"a" 2}]', object_hook=hook)
except json.JSONDecodeError as e:
    print(e)
dec = json.JSONDecoder()
print(dec.decode('{"q": [1, 2]}'))
print(dec.raw_decode('{"q": 1}  tail'), dec.raw_decode('xx[1, 2]yy', 2))
print(json.JSONEncoder(indent=1).encode([1, {"a": None}]))


class AsPoint(json.JSONDecoder):
    def __init__(self, *args, **kwargs):
        super().__init__(object_hook=self.make, *args, **kwargs)

    def make(self, d):
        return tuple(sorted(d)) if d else None


print(json.loads('[{"b": 1, "a": 2}, {}]', cls=AsPoint))
print(json.loads(r'["\u0000f1", "\u0000", "f2", 1.5, 3, [4.5, "\u0000s"]]', parse_float=lambda text: "<" + text + ">"))
