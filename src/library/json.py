# What `loads` returns has the type `Json` of the compiler: a value that says
# itself whether it is a text, a number, a list and so on, see
# `src/semantic/typed.rs`. The runtime reads it. Writing is done here, because it
# must work for all types. For the usual ones, the runtime does it.


class JSONDecodeError(ValueError):
    def __init__(self, msg, doc, pos):
        start = doc.rfind("\n", 0, pos) + 1
        self.lineno = doc.count("\n", 0, pos) + 1
        self.colno = pos - start + 1
        super().__init__(f"{msg}: line {self.lineno} column {self.colno} (char {pos})")
        self.msg = msg
        self.doc = doc
        self.pos = pos


def _read(text):
    value = __json_read(text)
    if __json_problem_place() >= 0:
        raise JSONDecodeError(__json_problem(), text, __json_problem_place())
    return value


def _wrong_type(name):
    raise TypeError(f"the JSON object must be str, bytes or bytearray, not {name}")


def loads(s):
    if isinstance(s, str):
        if s.startswith("\ufeff"):
            raise JSONDecodeError("Unexpected UTF-8 BOM (decode using utf-8-sig)", s, 0)
        return _read(s)
    elif isinstance(s, bytes):
        return _read((s[3:] if s.startswith(b"\xef\xbb\xbf") else s).decode())
    else:
        _wrong_type(type(s).__name__)
        return _read("null")


def load(fp):
    return loads(fp.read())


# What the options of `loads` ask for. The functions get the values from the inside out.
# `marked` says whether texts can have a mark, see `JsonReader`.
def _make(value, object_hook, object_pairs_hook, parse_float, parse_int, parse_constant, marked):
    made = __json_null()
    # The type of `value` changes with the checks, unlike that of this one.
    whole = value
    if isinstance(value, list):
        for i in range(len(value)):
            item = value[i]
            if isinstance(item, (list, dict)) or marked and isinstance(item, str) and item.startswith("\0"):
                value[i] = _make(item, object_hook, object_pairs_hook, parse_float, parse_int, parse_constant, marked)
        made = value
    elif isinstance(value, dict):
        if object_pairs_hook is not None:
            parts = value[""]
            if isinstance(parts, list):
                pairs = []
                for i in range(0, len(parts), 2):
                    key = parts[i]
                    if isinstance(key, str):
                        pairs.append((key, _make(parts[i + 1], object_hook, object_pairs_hook, parse_float, parse_int, parse_constant, marked)))
                made = __json_extra(object_pairs_hook(pairs))
        else:
            found = __json_members(whole)
            for key, item in found.items():
                if isinstance(item, (list, dict)) or marked and isinstance(item, str) and item.startswith("\0"):
                    found[key] = _make(item, object_hook, object_pairs_hook, parse_float, parse_int, parse_constant, marked)
            if object_hook is not None:
                made = __json_extra(object_hook(found))
            else:
                made = found
    elif marked and isinstance(value, str) and value.startswith("\0"):
        rest = value[2:]
        mark = value[1]
        if mark == "f" and parse_float is not None:
            made = __json_extra(parse_float(rest))
        elif mark == "i" and parse_int is not None:
            made = __json_extra(parse_int(rest))
        elif mark == "c" and parse_constant is not None:
            made = __json_extra(parse_constant(rest))
        else:
            made = rest
    else:
        made = value
    return made


def _text_of(s):
    if isinstance(s, str):
        if s.startswith("\ufeff"):
            raise JSONDecodeError("Unexpected UTF-8 BOM (decode using utf-8-sig)", s, 0)
        return s
    elif isinstance(s, bytes):
        return (s[3:] if s.startswith(b"\xef\xbb\xbf") else s).decode()
    else:
        _wrong_type(type(s).__name__)
        return "null"


def _check(text, place=0):
    if __json_problem_place() >= 0:
        raise JSONDecodeError(__json_problem(), text, __json_problem_place() + place)


# `loads` with options
def _loads_with(s, *, object_hook=None, parse_float=None, parse_int=None, parse_constant=None, object_pairs_hook=None, strict=True):
    text = _text_of(s)
    if object_hook is None and object_pairs_hook is None and parse_float is None and parse_int is None and parse_constant is None:
        value = __json_read(text) if strict else __json_read_loosely(text)
        _check(text)
        return value
    marked = (1 if parse_int is not None else 0) + (2 if parse_float is not None else 0) + (4 if parse_constant is not None else 0)
    value = __json_read_marked(text, not strict, marked, object_pairs_hook is not None)
    _check(text)
    return _make(value, object_hook, object_pairs_hook, parse_float, parse_int, parse_constant, marked > 0)


def _load_with(fp, *, object_hook=None, parse_float=None, parse_int=None, parse_constant=None, object_pairs_hook=None, strict=True):
    return _loads_with(fp.read(), object_hook=object_hook, parse_float=parse_float, parse_int=parse_int, parse_constant=parse_constant, object_pairs_hook=object_pairs_hook, strict=strict)


def _loads_class(s, *, cls, **kw):
    return cls(**kw).decode(_text_of(s))


def _load_class(fp, *, cls, **kw):
    return cls(**kw).decode(_text_of(fp.read()))


class JSONDecoder:
    def __init__(self, *, object_hook=None, parse_float=None, parse_int=None, parse_constant=None, strict=True, object_pairs_hook=None):
        self.object_hook = object_hook
        self.parse_float = parse_float
        self.parse_int = parse_int
        self.parse_constant = parse_constant
        self.strict = strict
        self.object_pairs_hook = object_pairs_hook

    def decode(self, s):
        return _loads_with(s, object_hook=self.object_hook, parse_float=self.parse_float, parse_int=self.parse_int, parse_constant=self.parse_constant, object_pairs_hook=self.object_pairs_hook, strict=self.strict)

    def raw_decode(self, s, idx=0):
        rest = s[idx:]
        if rest[:1] in (" ", "\t", "\n", "\r"):
            raise JSONDecodeError("Expecting value", s, idx)
        __json_read(rest) if self.strict else __json_read_loosely(rest)
        end = len(rest)
        if __json_problem_place() >= 0:
            if __json_problem() != "Extra data":
                _check(s, idx)
            end = __json_problem_place()
        found = rest[:end].rstrip(" \t\n\r")
        return self.decode(found), idx + len(found)


class _Options:
    def __init__(self, skipkeys, ensure_ascii, allow_nan, indent, item_separator, key_separator, sort_keys):
        self.skipkeys = skipkeys
        self.ensure_ascii = ensure_ascii
        self.allow_nan = allow_nan
        self.is_split = indent is not None
        self.indent = "" if indent is None else indent
        self.item_separator = item_separator
        self.key_separator = key_separator
        self.sort_keys = sort_keys
        self.defaults = 0

    def newline(self, level):
        return "\n" + self.indent * level if self.is_split else ""


# With more, CPython has not enough stack.
_MOST_LEVELS = 2998


def _refuse(message):
    raise TypeError(message)


def _float(value, options):
    if value == value and value not in (float("inf"), float("-inf")):
        return repr(value)
    if not options.allow_nan:
        raise ValueError("Out of range float values are not JSON compliant: " + repr(value))
    return "NaN" if value != value else "Infinity" if value > 0 else "-Infinity"


def _key(key, options):
    if isinstance(key, str):
        return key
    elif key is None:
        return "null"
    elif isinstance(key, bool):
        return "true" if key else "false"
    elif isinstance(key, int):
        return str(int(key))
    elif isinstance(key, float):
        return _float(key, options)
    else:
        if not options.skipkeys:
            _refuse("keys must be str, int, float, bool or None, not " + type(key).__name__)
        return None


def _write_list(value, level, options, default):
    if not value:
        __json_put("[]")
        return
    separator = "[" + options.newline(level + 1)
    later = options.item_separator + options.newline(level + 1)
    for item in value:
        __json_put(separator)
        separator = later
        _write(item, level + 1, options, default)
    __json_put(options.newline(level) + "]")


def _write_item(key, value, separator, level, options, default):
    name = _key(key, options)
    if name is None:
        return False
    __json_put(separator)
    __json_put_quoted(name, options.ensure_ascii)
    __json_put(options.key_separator)
    _write(value, level + 1, options, default)
    return True


def _write_dict(value, level, options, default):
    if not value:
        __json_put("{}")
        return
    __json_put("{" + options.newline(level + 1))
    separator = ""
    later = options.item_separator + options.newline(level + 1)
    if options.sort_keys:
        for key in sorted(value):
            if _write_item(key, value[key], separator, level, options, default):
                separator = later
    else:
        for key, item in value.items():
            if _write_item(key, item, separator, level, options, default):
                separator = later
    __json_put(options.newline(level) + "}")


def _write(value, level, options, default):
    if level > _MOST_LEVELS:
        raise RecursionError("maximum recursion depth exceeded while encoding a JSON object")
    if value is None:
        __json_put("null")
    elif isinstance(value, str):
        __json_put_quoted(value, options.ensure_ascii)
    elif isinstance(value, bool):
        __json_put("true" if value else "false")
    elif isinstance(value, int):
        __json_put_int(int(value))
    elif isinstance(value, float):
        if value - value == 0.0:
            __json_put_float(value)
        else:
            __json_put(_float(value, options))
    elif isinstance(value, (list, tuple)):
        _write_list(value, level, options, default)
    elif isinstance(value, dict):
        _write_dict(value, level, options, default)
    elif default is not None:
        # It can return its argument.
        options.defaults += 1
        if options.defaults > _MOST_LEVELS:
            raise ValueError("Circular reference detected")
        _write(default(value), level, options, default)
        options.defaults -= 1
    else:
        _refuse(f"Object of type {type(value).__name__} is not JSON serializable")


def _spaces(indent):
    if indent is None:
        return None
    elif isinstance(indent, str):
        return indent
    else:
        return " " * indent


def _is_circular(value):
    try:
        shown = repr(value)
    except RecursionError:
        return False
    return "[...]" in shown or "{...}" in shown


def dumps(obj, *, skipkeys=False, ensure_ascii=True, check_circular=True, allow_nan=True, indent=None, separators=None, default=None, sort_keys=False):
    spaces = _spaces(indent)
    if separators is None:
        item_separator, key_separator = ", " if spaces is None else ",", ": "
    else:
        item_separator, key_separator = separators
    options = _Options(skipkeys, ensure_ascii, allow_nan, spaces, item_separator, key_separator, sort_keys)
    __json_begin()
    try:
        if not __json_write([obj], item_separator, key_separator, options.indent, options.is_split, ensure_ascii, allow_nan, sort_keys):
            _write(obj, 0, options, default)
    except RecursionError:
        # In a browser, the stack can end before `_MOST_LEVELS`.
        if check_circular and _is_circular(obj):
            raise ValueError("Circular reference detected")
        raise
    finally:
        text = __json_result()
        __json_end()
    return text


class JSONEncoder:
    item_separator = ", "
    key_separator = ": "

    def __init__(self, *, skipkeys=False, ensure_ascii=True, check_circular=True, allow_nan=True, sort_keys=False, indent=None, separators=None, default=None):
        self.skipkeys = skipkeys
        self.ensure_ascii = ensure_ascii
        self.check_circular = check_circular
        self.allow_nan = allow_nan
        self.sort_keys = sort_keys
        self._spaces = _spaces(indent)
        if separators is not None:
            self.item_separator, self.key_separator = separators
        elif indent is not None:
            self.item_separator = ","
        self._default = default

    def default(self, o):
        default = self._default
        if default is not None:
            return default(o)
        raise TypeError(f"Object of type {type(o).__name__} is not JSON serializable")

    def encode(self, o):
        return dumps(o, skipkeys=self.skipkeys, ensure_ascii=self.ensure_ascii, check_circular=self.check_circular, allow_nan=self.allow_nan, indent=self._spaces, separators=(self.item_separator, self.key_separator), default=self.default, sort_keys=self.sort_keys)


# `dumps` with the option `cls`
def _dumps_class(obj, *, cls, skipkeys=False, ensure_ascii=True, check_circular=True, allow_nan=True, indent=None, separators=None, default=None, sort_keys=False, **kw):
    return cls(skipkeys=skipkeys, ensure_ascii=ensure_ascii, check_circular=check_circular, allow_nan=allow_nan, indent=indent, separators=separators, default=default, sort_keys=sort_keys, **kw).encode(obj)


def _dump_class(obj, fp, *, cls, **kw):
    fp.write(_dumps_class(obj, cls=cls, **kw))


def dump(obj, fp, *, skipkeys=False, ensure_ascii=True, check_circular=True, allow_nan=True, indent=None, separators=None, default=None, sort_keys=False):
    text = dumps(obj, skipkeys=skipkeys, ensure_ascii=ensure_ascii, check_circular=check_circular, allow_nan=allow_nan, indent=indent, separators=separators, default=default, sort_keys=sort_keys)
    fp.write(text)
