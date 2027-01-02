# What str.format() and str.format_map() do with objects if only the running program knows
# the format: their attributes, and their methods __format__. For other values the runtime
# does this, see src/runtime/text.rs.


# The text before a field, the name or number of its value, the attributes and items after
# that, the conversion, the format of the field, and whether that has fields itself.
# `index` is -1 for fields without a number, and -2 for the text after the last field.
class _Part:
    def __init__(self, literal, field, name, index, steps, conversion, spec, problem):
        self.literal = literal
        self.field = field
        self.name = name
        self.index = index
        self.steps = steps
        self.conversion = conversion
        self.spec = spec
        self.is_nested = "{" in spec or "}" in spec
        self.problem = problem


# What was parsed last: one format is often used many times.
_last = [""]
_last_parts = []


# `state` has the number of the next value without one, -1 if the fields have numbers,
# and -2 as long as that is open.
def _format(template, values, names):
    if _last_parts and _last[0] == template:
        parts = _last_parts[0]
    else:
        parts = _parse(template)
        _last[0] = template
        _last_parts.clear()
        _last_parts.append(parts)
    return _fill(parts, values, names, [-2], 0)


# The parts of a format. The last one can have a mistake, which only matters if the fields
# before it are fine.
def _parse(template):
    parts = []
    size = len(template)
    literal = ""
    i = 0
    while i < size:
        start = i
        while i < size and template[i] != "{" and template[i] != "}":
            i += 1
        literal += template[start:i]
        if i == size:
            break
        brace = template[i]
        i += 1
        if i < size and template[i] == brace:
            literal += brace
            i += 1
            continue
        problem = ""
        field = name = rest = conversion = spec = ""
        index = -1
        if brace == "}" or i == size:
            problem = f"Single '{brace}' encountered in format string"
        else:
            # The name ends at the first of these that is not in brackets.
            start = i
            in_brackets = False
            while i < size:
                c = template[i]
                if in_brackets:
                    in_brackets = c != "]"
                elif c == "[":
                    in_brackets = True
                elif c in "{}:!":
                    break
                i += 1
            field = template[start:i]
            end = template[i:i + 1]
            i += 1
            if not end:
                problem = "expected '}' before end of string"
            elif end == "{":
                problem = "unexpected '{' in field name"
            elif end == "!":
                conversion = template[i:i + 1]
                end = template[i + 1:i + 2]
                i += 2
                if not conversion:
                    problem = "end of string while looking for conversion specifier"
                elif not end:
                    problem = "unmatched '{' in format spec"
                elif end != "}" and end != ":":
                    problem = "expected ':' after conversion specifier"
            if end == ":" and not problem:
                start = i
                is_open = 1
                while i < size:
                    if template[i] == "{":
                        is_open += 1
                    elif template[i] == "}":
                        is_open -= 1
                        if is_open == 0:
                            break
                    i += 1
                if i == size:
                    problem = "unmatched '{' in format spec"
                spec = template[start:i]
                i += 1
            at = 0
            while at < len(field) and field[at] != "." and field[at] != "[":
                at += 1
            name = field[:at]
            rest = field[at:]
            if name.isascii() and name.isdigit():
                if len(name) > 18:
                    problem = problem or "Too many decimal digits in format string"
                else:
                    index = int(name)
        parts.append(_Part(literal, field, name, index, _steps(rest), conversion, spec, problem))
        literal = ""
        if problem:
            return parts
    parts.append(_Part(literal, "", "", -2, [], "", "", ""))
    return parts


# The attributes and items after the name of a field: ".", "[" for an item with a text, "#"
# for one with a number, or "!" for a mistake, and then the text and the number.
def _steps(rest):
    steps = []
    while rest:
        if rest[0] == "[":
            end = rest.find("]")
            key = rest[1:end] if end > 0 else ""
            if end < 0:
                steps.append(("!", "Missing ']' in format string", 0))
                break
            rest = rest[end + 1:]
            if key.isascii() and key.isdigit():
                steps.append(("#", key, int(key)))
                continue
            steps.append(("[", key, 0))
        elif rest[0] == ".":
            end = 1
            while end < len(rest) and rest[end] != "." and rest[end] != "[":
                end += 1
            key = rest[1:end]
            rest = rest[end:]
            steps.append((".", key, 0))
        else:
            steps.append(("!", "Only '.' or '[' may follow ']' in format field specifier", 0))
            break
        if not key:
            steps[-1] = ("!", "Empty attribute in format string", 0)
            break
    return steps


def _fill(parts, values, names, state, depth):
    if depth > 1:
        raise ValueError("Max string recursion exceeded")
    out = ""
    for part in parts:
        if part.literal:
            out += part.literal
        if part.problem:
            raise ValueError(part.problem)
        index = part.index
        if index == -2:
            break
        if index < 0 and part.name:
            if names is None:
                raise KeyError(part.name)
            out += _show(names[part.name], part, 0, values, names, state, depth)
            continue
        if index < 0:
            if state[0] == -1:
                raise ValueError("cannot switch from manual field specification to automatic field numbering")
            index = max(state[0], 0)
            state[0] = index + 1
        else:
            if state[0] >= 0:
                raise ValueError("cannot switch from automatic field numbering to manual field specification")
            state[0] = -1
        if values is None:
            raise ValueError("Format string contains positional fields")
        if index >= len(values):
            raise IndexError(f"Replacement index {index} out of range for positional args tuple")
        out += _show(values[index], part, 0, values, names, state, depth)
    return out


# Follows the attributes and items from `at` on, and formats what is there.
def _show(value, part, at, values, names, state, depth):
    if at < len(part.steps):
        kind, key, number = part.steps[at]
        at += 1
        if kind == ".":
            return _show(_attribute(value, key), part, at, values, names, state, depth)
        if kind == "#":
            return _show(_item(value, number), part, at, values, names, state, depth)
        if kind == "[":
            return _show(_item(value, key), part, at, values, names, state, depth)
        raise ValueError(key)
    if part.conversion:
        text = _converted(value, part.conversion)
        spec = _fill(_parse(part.spec), values, names, state, depth + 1) if part.is_nested else part.spec
        return format(text, spec) if spec else text
    if part.is_nested:
        return format(value, _fill(_parse(part.spec), values, names, state, depth + 1))
    return format(value, part.spec)


# The same for `string.Formatter`, without the format
def _follow(value, steps, at):
    if at == len(steps):
        return value
    kind, key, number = steps[at]
    at += 1
    if kind == ".":
        return _follow(_attribute(value, key), steps, at)
    if kind == "#":
        return _follow(_item(value, number), steps, at)
    if kind == "[":
        return _follow(_item(value, key), steps, at)
    raise ValueError(key)


def _converted(value, conversion):
    if conversion == "r":
        return repr(value)
    if conversion == "s":
        return str(value)
    if conversion == "a":
        return ascii(value)
    if "!" <= conversion <= "~":
        raise ValueError(f"Unknown conversion specifier {conversion}")
    raise ValueError(f"Unknown conversion specifier \\x{ord(conversion):x}")


def _item(value, key):
    if isinstance(value, dict):
        for known in value:
            if known == key:
                return value[known]
        raise KeyError(key)
    if isinstance(value, (list, tuple, str, bytes)):
        if isinstance(key, int):
            if key >= len(value):
                kind = "string" if isinstance(value, str) else type(value).__name__
                raise IndexError(kind + " index out of range")
            for i, item in enumerate(value):
                if i == key:
                    return item
        if isinstance(value, str):
            raise TypeError("string indices must be integers, not 'str'")
        if isinstance(value, bytes):
            raise TypeError("byte indices must be integers or slices, not str")
        raise TypeError(f"{type(value).__name__} indices must be integers or slices, not str")
    if _has_items(value):
        return value[key]
    raise TypeError(f"'{type(value).__name__}' object is not subscriptable")
