from typing import NamedTuple

from _io import TextIOWrapper

argv = __sys_argv()
platform = __sys_platform()
maxsize = 9223372036854775807
version = "3.13.0 (natrix-lang)"
hexversion = 0x030d00f0
api_version = 1013
copyright = "Copyright (c) 2001 Python Software Foundation."
byteorder = "little"
maxunicode = 1114111
float_repr_style = "short"


class _VersionInfo(NamedTuple):
    major: int
    minor: int
    micro: int
    releaselevel: str
    serial: int

    def __repr__(self):
        return (f"sys.version_info(major={self.major}, minor={self.minor}, micro={self.micro}, "
                f"releaselevel={self.releaselevel!r}, serial={self.serial})")


class _FloatInfo(NamedTuple):
    max: float
    max_exp: int
    max_10_exp: int
    min: float
    min_exp: int
    min_10_exp: int
    dig: int
    mant_dig: int
    epsilon: float
    radix: int
    rounds: int

    def __repr__(self):
        return (f"sys.float_info(max={self.max}, max_exp={self.max_exp}, max_10_exp={self.max_10_exp}, min={self.min}, "
                f"min_exp={self.min_exp}, min_10_exp={self.min_10_exp}, dig={self.dig}, mant_dig={self.mant_dig}, "
                f"epsilon={self.epsilon}, radix={self.radix}, rounds={self.rounds})")


version_info = _VersionInfo(3, 13, 0, "final", 0)
float_info = _FloatInfo(1.7976931348623157e+308, 1024, 308, 2.2250738585072014e-308, -1021, -307, 15, 53,
                        2.220446049250313e-16, 2, 1)

stdin = TextIOWrapper(0, "<stdin>", "r", "utf-8")
stdout = TextIOWrapper(1, "<stdout>", "w", "utf-8")
stderr = TextIOWrapper(2, "<stderr>", "w", "utf-8")


def exit(status=None, /):
    if status is None:
        raise SystemExit
    raise SystemExit(status)


def exception():
    return __error_current()


def exc_info():
    error = __error_current()
    if error is None:
        return None, None, None
    return type(error), error, error.__traceback__


def get_int_max_str_digits():
    return __sys_most_digits()


def set_int_max_str_digits(maxdigits):
    __sys_set_most_digits(maxdigits)


def getrecursionlimit():
    return 1000


def setrecursionlimit(limit, /):
    # The size of the stack is the limit.
    if limit < 1:
        raise ValueError("recursion limit must be greater or equal than 1")


def getdefaultencoding():
    return "utf-8"


def getfilesystemencoding():
    return "utf-8"


def getfilesystemencodeerrors():
    return "surrogatepass" if platform == "win32" else "surrogateescape"


def intern(string, /):
    return string


def is_finalizing():
    return False


# Where CPython looks for modules. Here they are part of the program, so changes have no effect.
path = [__main_folder__]


class _Modules:
    # What is always there
    _ALWAYS = ("__main__", "abc", "builtins", "codecs", "encodings", "io", "os", "site", "stat", "sys", "time", "zipimport")

    def __contains__(self, name):
        return name in self._ALWAYS or name in __module_names__


modules = _Modules()


def _dict_size(count, item):
    size = 8
    while size * 2 // 3 < count:
        size *= 2
    index = 1 if size < 256 else 2 if size < 65536 else 4
    return 96 + size * index + size * 2 // 3 * item


def _set_size(count):
    size = 8
    for n in range(5, count + 1):
        if n * 5 >= (size - 1) * 3:
            wanted = n * 2 if n > 50000 else n * 4
            while size <= wanted:
                size *= 2
    return 216 if size == 8 else 216 + size * 16


# What CPython 3.13 needs on 64-bit systems. A list can have room for more items there,
# which depends on how it was made.
def getsizeof(object, default=None, /):
    if object is None:
        return 16
    elif isinstance(object, int):
        return 24 + 4 * max((int(object).bit_length() + 29) // 30, 1)
    elif isinstance(object, float):
        return 24
    elif isinstance(object, complex):
        return 32
    elif isinstance(object, str):
        if object.isascii():
            return 41 + len(object)
        highest = ord(max(object))
        return 57 + len(object) if highest < 256 else 58 + 2 * len(object) if highest < 65536 else 60 + 4 * len(object)
    elif isinstance(object, bytes):
        return 33 + len(object)
    elif isinstance(object, tuple):
        return 40 + 8 * len(object)
    elif isinstance(object, list):
        count = len(object)
        return 56 + 8 * (count if count < 3 else count + count % 2)
    elif isinstance(object, dict):
        if not object:
            return 64
        return _dict_size(len(object), 16 if all([isinstance(key, str) for key in object]) else 24)
    elif isinstance(object, (set, frozenset)):
        return _set_size(len(object))
    elif isinstance(object, range):
        return 48
    else:
        return 48
