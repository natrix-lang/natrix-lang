import string


class Safe(string.Formatter):
    def get_value(self, key, args, kwargs):
        if isinstance(key, str):
            return kwargs.get(key, "<" + key + ">")
        return super().get_value(key, args, kwargs)

    def format_field(self, value, spec):
        if spec == "up":
            return str(value).upper()
        return super().format_field(value, spec)


f = Safe()
print(f.format("{a} {b:up} {0:>5} {missing}", 42, a=1.5, b="text"))
print(string.Formatter().format("{} {!r:>6} {{}}", "a", "b"))
print(string.Formatter().vformat("{0[1]} {n:{w}}", ([1, 2],), {"n": 3, "w": 4}))
print(list(string.Formatter().parse("x{a!r:>3}y{}z{{")))
try:
    string.Formatter().format("{} {1}", 1, 2)
except ValueError as e:
    print(e)
try:
    string.Formatter().format("{x}")
except KeyError as e:
    print("KeyError", e)
