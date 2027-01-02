# Time zones from the files of the system, in the format of RFC 8536.

import os as _os
import sys as _sys
from bisect import bisect_right as _bisect_right
from datetime import _from_us, date as _date, timedelta as _timedelta, tzinfo as _tzinfo


class ZoneInfoNotFoundError(KeyError):
    pass


class InvalidTZPathWarning(RuntimeWarning):
    pass


def _folders():
    given = _os.environ.get("PYTHONTZPATH")
    if given is not None:
        return tuple([path for path in given.split(_os.pathsep) if _os.path.isabs(path)])
    if _sys.platform == "win32":
        return ()
    return ("/usr/share/zoneinfo", "/usr/lib/zoneinfo", "/usr/share/lib/zoneinfo", "/etc/zoneinfo")


TZPATH = _folders()


def _packages():
    # Where the package `tzdata` is, if Python has it. This is for Windows, which has no such files.
    found: list[str] = []
    places: list[str] = []
    environment = _os.environ.get("VIRTUAL_ENV")
    if environment:
        places.append(environment)
    for folder in _os.environ.get("PATH", "").split(_os.pathsep):
        if folder and _os.path.isfile(_os.path.join(folder, "python.exe")):
            places.append(folder)
            places.append(_os.path.dirname(folder))
    for base in (_os.path.join(_os.environ.get("LOCALAPPDATA", ""), "Programs", "Python"), _os.path.join(_os.environ.get("APPDATA", ""), "Python")):
        if _os.path.isabs(base) and _os.path.isdir(base):
            for name in sorted(_os.listdir(base), reverse=True):
                places.append(_os.path.join(base, name))
    for place in places:
        for middle in ("Lib", ""):
            folder = _os.path.join(place, middle, "site-packages", "tzdata", "zoneinfo")
            if folder not in found and _os.path.isdir(folder):
                found.append(folder)
    return found


def _all_folders():
    return list(TZPATH) + (_packages() if _sys.platform == "win32" else [])


def _check_key(key):
    if _os.path.isabs(key):
        raise ValueError(f"ZoneInfo keys may not be absolute paths, got: {key}")
    parts = key.replace("\\", "/").split("/")
    if parts[0] == "" or ".." in parts:
        raise ValueError(f"ZoneInfo keys must refer to subdirectories of TZPATH, got: {key}")
    if "" in parts or "." in parts:
        raise ValueError(f"ZoneInfo keys must be normalized relative paths, got: {key}")


def _load(key):
    _check_key(key)
    for folder in _all_folders():
        path = _os.path.join(folder, *key.split("/"))
        if _os.path.isfile(path):
            with open(path, "rb") as file:
                return file.read()
    raise ZoneInfoNotFoundError(f"No time zone found with key {key}")


class _Kind:
    """What is valid between two changes."""

    def __init__(self, offset, is_summer, name):
        self.offset = offset
        self.is_summer = is_summer
        self.name = name
        self.summer = 0


class _Rule:
    """The day and time of the change in each year."""

    def __init__(self, form, a, b, c, seconds):
        self.form = form
        self.a = a
        self.b = b
        self.c = c
        self.seconds = seconds

    def at(self, year):
        # Seconds since the start of 1970, in the local time before the change
        first = _date(year, 1, 1).toordinal()
        if self.form == "J":
            leap = year % 4 == 0 and (year % 100 != 0 or year % 400 == 0)
            day = first + self.a - 1 + (1 if leap and self.a >= 60 else 0)
        elif self.form == "":
            day = first + self.a
        else:
            start = _date(year, self.a, 1)
            # Sunday is 0.
            day = start.toordinal() + (self.c - start.isoweekday()) % 7 + 7 * (self.b - 1)
            after = _date(year + self.a // 12, self.a % 12 + 1, 1).toordinal()
            while day >= after:
                day -= 7
        return (day - 719163) * 86400 + self.seconds


class _Tail:
    """What is valid after the last change in the file, such as CET-1CEST,M3.5.0,M10.5.0/3."""

    def __init__(self, text):
        self._text = text
        self._at = 0
        name = self._name()
        offset = -self._clock()
        self.standard = _Kind(offset, False, name)
        self.summer: _Kind | None = None
        self.start: _Rule | None = None
        self.end: _Rule | None = None
        if self._at < len(text):
            name = self._name()
            other = offset + 3600 if self._at == len(text) or text[self._at] == "," else -self._clock()
            summer = _Kind(other, True, name)
            summer.summer = other - offset
            self.summer = summer
            self.start = self._rule()
            self.end = self._rule()
        if self._at < len(text):
            raise ValueError(f"malformed TZ string {text!r}")

    def _fail(self):
        raise ValueError(f"malformed TZ string {self._text!r}")

    def _name(self):
        text, start = self._text, self._at
        if text[start:start + 1] == "<":
            end = text.find(">", start)
            if end < 0:
                self._fail()
            self._at = end + 1
            return text[start + 1:end]
        while self._at < len(text) and text[self._at].isalpha():
            self._at += 1
        if self._at == start:
            self._fail()
        return text[start:self._at]

    def _number(self):
        text, start = self._text, self._at
        while self._at < len(text) and text[self._at].isdigit():
            self._at += 1
        if self._at == start:
            self._fail()
        return int(text[start:self._at])

    def _skip(self, letter):
        if self._text[self._at:self._at + 1] == letter:
            self._at += 1
            return True
        return False

    def _clock(self):
        negative = self._skip("-")
        if not negative:
            self._skip("+")
        seconds = self._number() * 3600
        if self._skip(":"):
            seconds += self._number() * 60
            if self._skip(":"):
                seconds += self._number()
        return -seconds if negative else seconds

    def _rule(self):
        if not self._skip(","):
            self._fail()
        form, a, b, c = "", 0, 0, 0
        if self._skip("M"):
            form = "M"
            a = self._number()
            self._skip(".")
            b = self._number()
            self._skip(".")
            c = self._number()
        elif self._skip("J"):
            form = "J"
            a = self._number()
        else:
            a = self._number()
        return _Rule(form, a, b, c, self._clock() if self._skip("/") else 7200)

    def find(self, seconds, year, fold):
        # `fold` is -1 if the seconds are in UTC. Also gives whether it is the second of two equal times.
        summer, start, end = self.summer, self.start, self.end
        standard = self.standard
        if summer is None or start is None or end is None:
            return standard, 0
        a, b = standard.offset, summer.offset
        first, last = start.at(year), end.at(year)
        if fold < 0:
            first -= a
            last -= b
        elif fold == 0:
            first += max(b - a, 0)
            last += max(a - b, 0)
        else:
            first += min(b - a, 0)
            last += min(a - b, 0)
        is_summer = first <= seconds < last if first < last else not last <= seconds < first
        # Right after the clocks went back, it is the second time.
        second = 0
        if fold < 0:
            if is_summer and b < a and 0 <= seconds - first < a - b:
                second = 1
            elif not is_summer and a < b and 0 <= seconds - last < b - a:
                second = 1
        return summer if is_summer else standard, second


class ZoneInfo(_tzinfo):
    _known: dict[str, ZoneInfo] = {}

    def __new__(cls, key):
        found = ZoneInfo._known.get(key)
        if found is None:
            found = _zone(_load(key), key)
            ZoneInfo._known[key] = found
        return found

    def _fill(self, key, times, kinds, all, tail):
        self._key = key
        self._times = times
        self._kinds = kinds
        standard = [kind for kind in all if not kind.is_summer]
        self._before = standard[0] if standard else all[0]
        self._tail = tail
        # The same changes in local time, for the first and the second of two equal times
        self._first: list[int] = []
        self._second: list[int] = []
        before = self._before.offset
        for time, kind in zip(times, self._kinds):
            self._first.append(time + max(before, kind.offset))
            self._second.append(time + min(before, kind.offset))
            before = kind.offset

    @classmethod
    def no_cache(cls, key):
        return _zone(_load(key), key)

    @classmethod
    def from_file(cls, file_obj, /, key=None):
        return _zone(file_obj.read(), key)

    @classmethod
    def clear_cache(cls, *, only_keys=None):
        if only_keys is None:
            ZoneInfo._known.clear()
        else:
            for key in only_keys:
                ZoneInfo._known.pop(key, None)

    @property
    def key(self):
        return self._key

    def _find(self, dt):
        # The kind for a local time
        seconds = dt._us() // 1000000
        fold = dt._fold
        changes = self._second if fold else self._first
        if not changes:
            tail = self._tail
            return self._before if tail is None else tail.find(seconds, dt._year, fold)[0]
        if seconds >= changes[-1]:
            tail = self._tail
            if tail is not None:
                return tail.find(seconds, dt._year, fold)[0]
        at = _bisect_right(changes, seconds)
        return self._kinds[at - 1] if at else self._before

    def utcoffset(self, dt, /):
        if dt is None:
            fixed = self._fixed()
            return None if fixed is None else _timedelta(0, fixed.offset)
        else:
            return _timedelta(0, self._find(dt).offset)

    def dst(self, dt, /):
        if dt is None:
            fixed = self._fixed()
            return None if fixed is None else _timedelta(0, fixed.summer)
        else:
            return _timedelta(0, self._find(dt).summer)

    def tzname(self, dt, /):
        if dt is None:
            fixed = self._fixed()
            return None if fixed is None else fixed.name
        else:
            return self._find(dt).name

    def _fixed(self):
        # Whether the offset never changes
        tail = self._tail
        if self._times:
            return None
        if tail is None:
            return self._before
        return tail.standard if tail.summer is None else None

    def _at(self, dt):
        if dt is None:
            fixed = self._fixed()
            return None if fixed is None else fixed.offset * 1000000
        else:
            return self._find(dt).offset * 1000000

    def _from_utc(self, us):
        seconds = us // 1000000
        times = self._times
        tail = self._tail
        if tail is not None and (not times or seconds >= times[-1]):
            # The year is that of the standard time.
            year = _date.fromordinal(719163 + (seconds + tail.standard.offset) // 86400).year
            kind, fold = tail.find(seconds, year, -1)
            if times and len(times) and seconds - times[-1] < self._back(len(times) - 1):
                fold = 1
            return kind, fold
        at = _bisect_right(times, seconds)
        if not at:
            return self._before, 0
        return self._kinds[at - 1], 1 if seconds - times[at - 1] < self._back(at - 1) else 0

    def _back(self, at):
        # By how many seconds the clocks went back at a change
        before = self._kinds[at - 1] if at else self._before
        return before.offset - self._kinds[at].offset

    def _local(self, us):
        kind, fold = self._from_utc(us)
        found = _from_us(us + kind.offset * 1000000, self)
        if fold:
            found._fold = 1
        return found

    def fromutc(self, dt, /):
        if dt.tzinfo is not self:
            raise ValueError("fromutc: dt.tzinfo is not self")
        return self._local(dt._us())

    def __eq__(self, other):
        return self is other

    def __hash__(self):
        return id(self) >> 4

    def __str__(self):
        key = self._key
        return repr(self) if key is None else key

    def __repr__(self):
        key = self._key
        if key is None:
            return "zoneinfo.ZoneInfo.from_file(<file>)"
        return f"zoneinfo.ZoneInfo(key={key!r})"


def _number(data, at, size):
    return int.from_bytes(data[at:at + size], "big", signed=True)


def _zone(data, key):
    if data[:4] != b"TZif":
        raise ValueError("Invalid TZif file: magic not found")
    at, wide = 0, 4
    counts = [_number(data, 20 + 4 * i, 4) for i in range(6)]
    if data[4] >= 50:
        # The first part is for old programs; the second one has more.
        utc, wall, leap, changes, kinds, letters = counts
        at = 44 + changes * 5 + kinds * 6 + letters + leap * 8 + wall + utc
        wide = 8
        counts = [_number(data, at + 20 + 4 * i, 4) for i in range(6)]
    utc, wall, leap, changes, kinds, letters = counts
    at += 44
    times = [_number(data, at + i * wide, wide) for i in range(changes)]
    at += changes * wide
    which = [data[at + i] for i in range(changes)]
    at += changes
    names = data[at + kinds * 6:at + kinds * 6 + letters]
    all: list[_Kind] = []
    for i in range(kinds):
        start = data[at + i * 6 + 5]
        name = names[start:names.find(b"\0", start)].decode()
        all.append(_Kind(_number(data, at + i * 6, 4), data[at + i * 6 + 4] == 1, name))
    at += kinds * 6 + letters + leap * (wide + 4) + wall + utc
    tail: _Tail | None = None
    if wide == 8:
        text = data[at:].decode().strip("\n")
        if text:
            tail = _Tail(text)
    _find_summer(all, which)
    self = object.__new__(ZoneInfo)
    self._fill(key, times, [all[i] for i in which], all, tail)
    return self


def _find_summer(all, which):
    # The files only say whether it is summer time, so the offset before or after it tells by how much.
    for step in (-1, 1):
        for i in range(len(which)):
            kind = all[which[i]]
            if kind.is_summer and not kind.summer and 0 <= i + step < len(which):
                other = all[which[i + step]]
                if not other.is_summer:
                    kind.summer = kind.offset - other.offset
    for kind in all:
        if kind.is_summer and not kind.summer:
            kind.summer = 3600


def available_timezones():
    found: set[str] = set()
    for folder in _all_folders():
        for root, folders, files in _os.walk(folder):
            inside = _os.path.relpath(root, folder).replace("\\", "/")
            if inside == ".":
                folders[:] = [name for name in folders if name not in ("posix", "right")]
                inside = ""
            for name in files:
                key = f"{inside}/{name}" if inside else name
                if key == "posixrules" or key in found:
                    continue
                with open(_os.path.join(root, name), "rb") as file:
                    if file.read(4) == b"TZif":
                        found.add(key)
    return found


def reset_tzpath(to=None):
    global TZPATH
    if to is None:
        TZPATH = _folders()
    else:
        for path in to:
            if not _os.path.isabs(path):
                raise ValueError("tzpaths should be absolute paths, and " + repr(path) + " is not")
        TZPATH = tuple([_os.fspath(path) for path in to])
