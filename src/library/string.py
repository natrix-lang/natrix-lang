from _format import _Part, _converted, _follow, _parse, _steps

ascii_lowercase = "abcdefghijklmnopqrstuvwxyz"
ascii_uppercase = "ABCDEFGHIJKLMNOPQRSTUVWXYZ"
ascii_letters = ascii_lowercase + ascii_uppercase
digits = "0123456789"
hexdigits = "0123456789abcdefABCDEF"
octdigits = "01234567"
punctuation = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~"
whitespace = " \t\n\r\v\f"
printable = digits + ascii_letters + punctuation + whitespace


def capwords(s, sep=None):
    if sep is None:
        return " ".join([word.capitalize() for word in s.split()])
    return sep.join([word.capitalize() for word in s.split(sep)])


class Template:
    def __init__(self, template):
        self.template = template

    def _parts(self):
        # Pairs of a text and the name after it. The third is how the name is written,
        # or "" if there is none, and "$" for one that is not valid.
        text = self.template
        parts = []
        start = 0
        while True:
            at = text.find("$", start)
            if at < 0:
                parts.append((text[start:], "", ""))
                return parts
            before = text[start:at]
            braces = text[at + 1:at + 2] == "{"
            first = at + 2 if braces else at + 1
            end = first
            while end < len(text) and (text[end] == "_" or text[end].isascii() and text[end].isalnum()):
                end += 1
            name = text[first:end]
            if text[at + 1:at + 2] == "$":
                parts.append((before + "$", "", ""))
                start = at + 2
            elif name == "" or name[0].isdigit() or braces and text[end:end + 1] != "}":
                parts.append((before, str(at), "$"))
                start = at + 1
            else:
                start = end + 1 if braces else end
                parts.append((before, name, text[at:start]))

    def _invalid(self, at):
        before = self.template[:at]
        line = before.count("\n") + 1
        column = at - before.rfind("\n")
        raise ValueError(f"Invalid placeholder in string: line {line}, col {column}")

    def is_valid(self):
        return all([written != "$" for _, _, written in self._parts()])

    def get_identifiers(self):
        names = []
        for _, name, written in self._parts():
            if len(written) > 1 and name not in names:
                names.append(name)
        return names

    def substitute(self, /, *mapping, **values):
        out = []
        for before, name, written in self._parts():
            out.append(before)
            if written == "$":
                self._invalid(int(name))
            elif written:
                if name in values:
                    out.append(str(values[name]))
                elif mapping:
                    out.append(str(mapping[0][name]))
                else:
                    raise KeyError(name)
        return "".join(out)

    def safe_substitute(self, /, *mapping, **values):
        out = []
        for before, name, written in self._parts():
            out.append(before)
            if written:
                if written != "$" and name in values:
                    out.append(str(values[name]))
                elif mapping and written != "$" and name in mapping[0]:
                    out.append(str(mapping[0][name]))
                else:
                    out.append(written)
        return "".join(out)


# The parts of the formats that were used last
_KNOWN: dict[str, list[_Part]] = {}


class Formatter:
    def format(self, format_string, /, *args, **kwargs):
        return self.vformat(format_string, args, kwargs)

    def vformat(self, format_string, args, kwargs):
        used: set[int | str] = set()
        result = self._fill(format_string, args, kwargs, used, 2, [0])
        self.check_unused_args(used, args, kwargs)
        return result

    # `following` has the number of the next value without one, or -1 if they have numbers.
    def _fill(self, format_string, args, kwargs, used, depth, following):
        if depth < 0:
            raise ValueError("Max string recursion exceeded")
        out = []
        for literal, name, spec, conversion in self.parse(format_string):
            if literal:
                out.append(literal)
            if name is None:
                continue
            if name == "" or name[0] in ".[":
                if following[0] < 0:
                    raise ValueError("cannot switch from manual field specification to automatic field numbering")
                name = str(following[0]) + name
                following[0] += 1
            elif name.isdigit():
                if following[0] > 0:
                    raise ValueError("cannot switch from manual field specification to automatic field numbering")
                following[0] = -1
            value, first = self.get_field(name, args, kwargs)
            used.add(first)
            inner = spec or ""
            if "{" in inner or "}" in inner:
                inner = self._fill(inner, args, kwargs, used, depth - 1, following)
            if conversion is None:
                out.append(self.format_field(value, inner))
            else:
                out.append(self.format_field(self.convert_field(value, conversion), inner))
        return "".join(out)

    def parse(self, format_string):
        parts = _KNOWN.get(format_string)
        if parts is None:
            parts = _parse(format_string)
            if len(_KNOWN) > 100:
                _KNOWN.clear()
            _KNOWN[format_string] = parts
        for part in parts:
            if part.problem:
                raise ValueError(part.problem)
            if part.index == -2:
                if part.literal:
                    yield part.literal, None, None, None
            else:
                yield part.literal, part.field, part.spec, part.conversion or None

    def get_field(self, field_name, args, kwargs):
        if "." not in field_name and "[" not in field_name:
            whole = int(field_name) if field_name.isdigit() else field_name
            return self.get_value(whole, args, kwargs), whole
        at = 0
        while at < len(field_name) and field_name[at] not in ".[":
            at += 1
        first = field_name[:at]
        key = int(first) if first.isdigit() else first
        value = self.get_value(key, args, kwargs)
        steps = _steps(field_name[at:])
        return _follow(value, steps, 0) if steps else value, key

    def get_value(self, key, args, kwargs):
        # None only gives the values a type if there are none.
        if isinstance(key, int):
            if key >= len(args):
                raise IndexError("tuple index out of range")
            return args[key] if args else None
        if key not in kwargs:
            raise KeyError(key)
        return kwargs.get(key)

    def check_unused_args(self, used_args, args, kwargs):
        pass

    def format_field(self, value, format_spec):
        return format(value, format_spec)

    def convert_field(self, value, conversion):
        if conversion is None:
            return value
        if conversion in ("r", "s", "a"):
            return _converted(value, conversion)
        raise ValueError(f"Unknown conversion specifier {conversion}")
