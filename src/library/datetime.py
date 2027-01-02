MINYEAR = 1
MAXYEAR = 9999

_DAYS_BEFORE = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334]
_DAYS = ("Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday")
_MONTHS = ("January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
           "November", "December")
_DAY_US = 86400000000


def _is_leap(year):
    return year % 4 == 0 and (year % 100 != 0 or year % 400 == 0)


def _days_in_month(year, month):
    if month == 2:
        return 29 if _is_leap(year) else 28
    return 30 if month == 4 or month == 6 or month == 9 or month == 11 else 31


def _day_of_year(year, month, day):
    return _DAYS_BEFORE[month - 1] + (1 if month > 2 and _is_leap(year) else 0) + day


def _to_ordinal(year, month, day):
    return __date_to_days(year, month, day)


def _from_ordinal(n):
    if n < 1 or n > 3652059:
        raise OverflowError("date value out of range")
    packed = __date_from_days(n)
    return packed >> 9, packed >> 5 & 15, packed & 31


def _check_date(year, month, day):
    if not MINYEAR <= year <= MAXYEAR:
        raise ValueError(f"year {year} is out of range")
    if not 1 <= month <= 12:
        raise ValueError("month must be in 1..12")
    if not 1 <= day <= _days_in_month(year, month):
        raise ValueError("day is out of range for month")


def _check_time(hour, minute, second, microsecond):
    if not 0 <= hour <= 23:
        raise ValueError("hour must be in 0..23")
    if not 0 <= minute <= 59:
        raise ValueError("minute must be in 0..59")
    if not 0 <= second <= 59:
        raise ValueError("second must be in 0..59")
    if not 0 <= microsecond <= 999999:
        raise ValueError("microsecond must be in 0..999999")


def _week_one(year):
    # The Monday of the first ISO week.
    first = _to_ordinal(year, 1, 1)
    weekday = (first + 6) % 7
    return first - weekday + (7 if weekday > 3 else 0)


def _iso_week(ordinal, year):
    monday = _week_one(year)
    if ordinal < monday:
        year -= 1
        monday = _week_one(year)
    elif year < 10000 and ordinal >= _week_one(year + 1):
        year += 1
        monday = _week_one(year)
    week, day = divmod(ordinal - monday, 7)
    return year, week + 1, day + 1


def _rounded(a, b):
    # a / b, where a half goes to the even number.
    if b < 0:
        a, b = -a, -b
    q, r = divmod(a, b)
    if 2 * r > b or (2 * r == b and q % 2 == 1):
        q += 1
    return q


def _ratio(x):
    # The exact value of a float as a fraction.
    if x != x:
        raise ValueError("cannot convert NaN to integer ratio")
    if x in (float("inf"), -float("inf")):
        raise OverflowError("cannot convert Infinity to integer ratio")
    d = 1
    while x != int(x):
        x *= 2.0
        d *= 2
    return int(x), d


def _whole(value, factor):
    # Microseconds as a whole number
    if isinstance(value, float):
        if value != value:
            raise ValueError("cannot convert float NaN to integer")
        whole = int(value)
        return whole * factor + int((value - whole) * factor)
    else:
        return value * factor


def _rest(value, factor):
    # What `_whole` leaves out
    if isinstance(value, float):
        rest = (value - int(value)) * factor
        return rest - int(rest)
    else:
        return 0.0


def _offset_text(us, colon):
    sign = "-" if us < 0 else "+"
    seconds, us = divmod(abs(us), 1000000)
    text = f"{sign}{seconds // 3600:02d}{colon}{seconds // 60 % 60:02d}"
    if seconds % 60 or us:
        text += f"{colon}{seconds % 60:02d}"
    if us:
        text += f".{us:06d}"
    return text


def _time_text(hour, minute, second, us, timespec):
    if timespec == "auto":
        timespec = "microseconds" if us else "seconds"
    if timespec == "hours":
        return f"{hour:02d}"
    if timespec == "minutes":
        return f"{hour:02d}:{minute:02d}"
    text = f"{hour:02d}:{minute:02d}:{second:02d}"
    if timespec == "seconds":
        return text
    if timespec == "milliseconds":
        return f"{text}.{us // 1000:03d}"
    if timespec == "microseconds":
        return f"{text}.{us:06d}"
    raise ValueError("Unknown timespec value")


def _strftime(form, year, month, day, hour, minute, second, us, offset, zone):
    ordinal = _to_ordinal(year, month, day)
    weekday = (ordinal + 6) % 7
    yearday = _day_of_year(year, month, day)
    parts = []
    i = 0
    while i < len(form):
        c = form[i]
        i += 1
        if c != "%":
            parts.append(c)
            continue
        if i == len(form):
            raise ValueError("Invalid format string")
        c = form[i]
        i += 1
        if c == ":" and form[i:i + 1] == "z":
            i += 1
            parts.append("" if offset is None else _offset_text(offset, ":"))
        elif c == "Y":
            parts.append(f"{year:04d}")
        elif c == "m":
            parts.append(f"{month:02d}")
        elif c == "d":
            parts.append(f"{day:02d}")
        elif c == "H":
            parts.append(f"{hour:02d}")
        elif c == "M":
            parts.append(f"{minute:02d}")
        elif c == "S":
            parts.append(f"{second:02d}")
        elif c == "f":
            parts.append(f"{us:06d}")
        elif c == "y":
            parts.append(f"{year % 100:02d}")
        elif c == "C":
            parts.append(f"{year // 100:02d}")
        elif c == "e":
            parts.append(f"{day:2d}")
        elif c == "j":
            parts.append(f"{yearday:03d}")
        elif c == "a":
            parts.append(_DAYS[weekday][:3])
        elif c == "A":
            parts.append(_DAYS[weekday])
        elif c == "b" or c == "h":
            parts.append(_MONTHS[month - 1][:3])
        elif c == "B":
            parts.append(_MONTHS[month - 1])
        elif c == "I":
            parts.append(f"{(hour + 11) % 12 + 1:02d}")
        elif c == "p":
            parts.append("AM" if hour < 12 else "PM")
        elif c == "w":
            parts.append(str((weekday + 1) % 7))
        elif c == "u":
            parts.append(str(weekday + 1))
        elif c == "U":
            parts.append(f"{(yearday + 6 - (weekday + 1) % 7) // 7:02d}")
        elif c == "W":
            parts.append(f"{(yearday + 6 - weekday) // 7:02d}")
        elif c == "G":
            parts.append(f"{_iso_week(ordinal, year)[0]:04d}")
        elif c == "V":
            parts.append(f"{_iso_week(ordinal, year)[1]:02d}")
        elif c == "z":
            parts.append("" if offset is None else _offset_text(offset, ""))
        elif c == "Z":
            parts.append(zone)
        elif c == "D" or c == "x":
            parts.append(f"{month:02d}/{day:02d}/{year % 100:02d}")
        elif c == "F":
            parts.append(f"{year:04d}-{month:02d}-{day:02d}")
        elif c == "T" or c == "X":
            parts.append(f"{hour:02d}:{minute:02d}:{second:02d}")
        elif c == "R":
            parts.append(f"{hour:02d}:{minute:02d}")
        elif c == "c":
            clock = f"{hour:02d}:{minute:02d}:{second:02d}"
            parts.append(f"{_DAYS[weekday][:3]} {_MONTHS[month - 1][:3]} {day:2d} {clock} {year:04d}")
        elif c == "n":
            parts.append("\n")
        elif c == "t":
            parts.append("\t")
        elif c == "%":
            parts.append("%")
        else:
            raise ValueError("Invalid format string")
    return "".join(parts)


class timedelta:
    def __init__(self, days=0, seconds=0, microseconds=0, milliseconds=0, minutes=0, hours=0, weeks=0):
        if (isinstance(microseconds, float) or isinstance(milliseconds, float) or isinstance(seconds, float)
                or isinstance(minutes, float) or isinstance(hours, float) or isinstance(days, float)
                or isinstance(weeks, float)):
            us = (_whole(microseconds, 1) + _whole(milliseconds, 1000) + _whole(seconds, 1000000)
                  + _whole(minutes, 60000000) + _whole(hours, 3600000000) + _whole(days, _DAY_US)
                  + _whole(weeks, 7 * _DAY_US))
            rest = (_rest(microseconds, 1) + _rest(milliseconds, 1000) + _rest(seconds, 1000000)
                    + _rest(minutes, 60000000) + _rest(hours, 3600000000) + _rest(days, _DAY_US)
                    + _rest(weeks, 7 * _DAY_US))
        else:
            # int() changes nothing here.
            total = (int(weeks) * 7 + int(days)) * 24 + int(hours)
            us = ((total * 60 + int(minutes)) * 60 + int(seconds)) * 1000000 + int(milliseconds) * 1000 + int(microseconds)
            rest = 0.0
        if rest:
            extra = round(rest)
            if abs(rest - int(rest)) == 0.5:
                odd = us % 2
                extra = 2 * round((rest + odd) * 0.5) - odd
            us += extra
        count, us = divmod(us, 86400000000)
        if not -2147483648 <= count <= 2147483647:
            raise OverflowError("Python int too large to convert to C int")
        if abs(count) > 999999999:
            raise OverflowError(f"days={count}; must have magnitude <= 999999999")
        self._days = count
        self._seconds = us // 1000000
        self._microseconds = us % 1000000

    @property
    def days(self):
        return self._days

    @property
    def seconds(self):
        return self._seconds

    @property
    def microseconds(self):
        return self._microseconds

    def _us(self):
        return (self._days * 86400 + self._seconds) * 1000000 + self._microseconds

    def total_seconds(self):
        return self._us() / 1000000

    def __add__(self, other):
        if isinstance(other, timedelta):
            return timedelta(0, 0, self._us() + other._us())
        elif isinstance(other, date):
            return other + self
        else:
            raise TypeError(f"unsupported operand type(s) for +: 'datetime.timedelta' and '{type(other).__name__}'")

    def __radd__(self, other):
        # sum() starts with 0, which CPython rejects too.
        raise TypeError(f"unsupported operand type(s) for +: '{type(other).__name__}' and 'datetime.timedelta'")

    def __sub__(self, other):
        if isinstance(other, timedelta):
            return timedelta(0, 0, self._us() - other._us())
        else:
            raise TypeError(f"unsupported operand type(s) for -: 'datetime.timedelta' and '{type(other).__name__}'")

    def __mul__(self, other):
        if isinstance(other, float):
            a, b = _ratio(other)
            return timedelta(0, 0, _rounded(self._us() * a, b))
        else:
            return timedelta(0, 0, self._us() * other)

    __rmul__ = __mul__

    def __truediv__(self, other):
        # The compiler only types the branch that fits if numbers come first.
        if isinstance(other, float):
            a, b = _ratio(other)
            if a == 0:
                raise ZeroDivisionError("integer division or modulo by zero")
            return timedelta(0, 0, _rounded(self._us() * b, a))
        elif isinstance(other, int):
            if other == 0:
                raise ZeroDivisionError("integer division or modulo by zero")
            return timedelta(0, 0, _rounded(self._us(), other))
        else:
            if not other:
                raise ZeroDivisionError("division by zero")
            return self._us() / other._us()

    def __floordiv__(self, other):
        if isinstance(other, int):
            if other == 0:
                raise ZeroDivisionError("integer division or modulo by zero")
            return timedelta(0, 0, self._us() // other)
        else:
            if not other:
                raise ZeroDivisionError("integer division or modulo by zero")
            return self._us() // other._us()

    def __mod__(self, other):
        if not other:
            raise ZeroDivisionError("integer modulo by zero")
        return timedelta(0, 0, self._us() % other._us())

    def __divmod__(self, other):
        return self // other, self % other

    def __neg__(self):
        return timedelta(0, 0, -self._us())

    def __pos__(self):
        return self

    def __abs__(self):
        return -self if self._days < 0 else self

    def __bool__(self):
        return self._us() != 0

    def __eq__(self, other):
        return isinstance(other, timedelta) and self._us() == other._us()

    def __lt__(self, other):
        return self._us() < other._us()

    def __le__(self, other):
        return self._us() <= other._us()

    def __gt__(self, other):
        return self._us() > other._us()

    def __ge__(self, other):
        return self._us() >= other._us()

    def __hash__(self):
        return hash((self._days, self._seconds, self._microseconds))

    def __repr__(self):
        parts = []
        if self._days:
            parts.append(f"days={self._days}")
        if self._seconds:
            parts.append(f"seconds={self._seconds}")
        if self._microseconds:
            parts.append(f"microseconds={self._microseconds}")
        return f"datetime.timedelta({', '.join(parts) if parts else '0'})"

    def __str__(self):
        text = f"{self._seconds // 3600}:{self._seconds // 60 % 60:02d}:{self._seconds % 60:02d}"
        if self._days:
            text = f"{self._days} day{'' if abs(self._days) == 1 else 's'}, {text}"
        if self._microseconds:
            text += f".{self._microseconds:06d}"
        return text


class tzinfo:
    def utcoffset(self, dt, /):
        raise NotImplementedError("a tzinfo subclass must implement utcoffset()")

    def tzname(self, dt, /):
        raise NotImplementedError("a tzinfo subclass must implement tzname()")

    def dst(self, dt, /):
        raise NotImplementedError("a tzinfo subclass must implement dst()")

    def fromutc(self, dt, /):
        # As the documentation describes it
        offset = dt.utcoffset()
        summer = dt.dst()
        if offset is None:
            raise ValueError("fromutc() requires a non-None utcoffset() result")
        if summer is None:
            raise ValueError("fromutc() requires a non-None dst() result")
        standard = offset - summer
        if standard:
            dt = dt + standard
            summer = dt.dst()
            if summer is None:
                raise ValueError("fromutc(): dt.dst gave inconsistent results; cannot convert")
        return dt + summer

    # What the other classes call. Offsets are microseconds here.
    def _at(self, dt):
        offset = self.utcoffset(dt)
        if offset is None:
            return None
        us = offset._us()
        if not -_DAY_US < us < _DAY_US:
            raise ValueError("offset must be a timedelta strictly between -timedelta(hours=24) and timedelta(hours=24).")
        return us

    def _local(self, us):
        return self.fromutc(_from_us(us, self))

    def _is_unclear(self, dt):
        # Whether the offset depends on `fold`
        return self._at(dt.replace(fold=0)) != self._at(dt.replace(fold=1))


class timezone(tzinfo):
    def __init__(self, offset, name=None):
        us = offset._us()
        if not -_DAY_US < us < _DAY_US:
            raise ValueError("offset must be a timedelta strictly between -timedelta(hours=24) and "
                             f"timedelta(hours=24), not {offset!r}.")
        self._offset = us
        self._name = name

    def _text(self):
        name = self._name
        if name is not None:
            return name
        return "UTC" + _offset_text(self._offset, ":") if self._offset else "UTC"

    def utcoffset(self, dt, /):
        return timedelta(0, 0, self._offset)

    def tzname(self, dt, /):
        return self._text()

    def dst(self, dt, /):
        return None

    def fromutc(self, dt, /):
        return dt + timedelta(0, 0, self._offset)

    def _at(self, dt):
        return self._offset

    def _local(self, us):
        return _from_us(us + self._offset, self)

    def _is_unclear(self, dt):
        return False

    def __eq__(self, other):
        return isinstance(other, timezone) and self._offset == other._offset

    def __hash__(self):
        return hash(self._offset)

    def __str__(self):
        return self._text()

    def __repr__(self):
        name = self._name
        if name is not None:
            return f"datetime.timezone({timedelta(0, 0, self._offset)!r}, {name!r})"
        if self._offset == 0:
            return "datetime.timezone.utc"
        return f"datetime.timezone({timedelta(0, 0, self._offset)!r})"


class IsoCalendarDate:
    def __init__(self, year, week, weekday):
        self._parts = (year, week, weekday)

    @property
    def year(self):
        return self._parts[0]

    @property
    def week(self):
        return self._parts[1]

    @property
    def weekday(self):
        return self._parts[2]

    def __iter__(self):
        return iter(self._parts)

    def __len__(self):
        return 3

    def __getitem__(self, index):
        return self._parts[index]

    def __eq__(self, other):
        if isinstance(other, IsoCalendarDate):
            return self._parts == other._parts
        elif isinstance(other, tuple):
            return self._parts == other
        else:
            return False

    def __hash__(self):
        return hash(self._parts)

    def __repr__(self):
        year, week, weekday = self._parts
        return f"datetime.IsoCalendarDate(year={year}, week={week}, weekday={weekday})"


class date:
    def __init__(self, year, month, day):
        _check_date(year, month, day)
        self._year = year
        self._month = month
        self._day = day

    @property
    def year(self):
        return self._year

    @property
    def month(self):
        return self._month

    @property
    def day(self):
        return self._day

    @staticmethod
    def today():
        return datetime.now().date()

    @staticmethod
    def fromordinal(n, /):
        if n < 1:
            raise ValueError("ordinal must be >= 1")
        if n > 3652059:
            raise ValueError("year is out of range")
        year, month, day = _from_ordinal(n)
        return date(year, month, day)

    @staticmethod
    def fromtimestamp(timestamp, /):
        return datetime.fromtimestamp(timestamp).date()

    @staticmethod
    def fromisoformat(text, /):
        year, month, day, end = _read_date(text)
        if year < 0 or end != len(text):
            raise ValueError(f"Invalid isoformat string: {text!r}")
        return date(year, month, day)

    @staticmethod
    def fromisocalendar(year, week, day):
        y, m, d = _from_iso_week(year, week, day)
        return date(y, m, d)

    def toordinal(self):
        return _to_ordinal(self._year, self._month, self._day)

    def weekday(self):
        return (self.toordinal() + 6) % 7

    def isoweekday(self):
        return self.weekday() + 1

    def timetuple(self):
        return self._tuple(0, 0, 0, -1)

    def _tuple(self, hour, minute, second, summer):
        from time import struct_time
        year, month, day = self.year, self.month, self.day
        return struct_time((year, month, day, hour, minute, second, self.weekday(), _day_of_year(year, month, day), summer))

    def isocalendar(self):
        year, week, day = _iso_week(self.toordinal(), self._year)
        return IsoCalendarDate(year, week, day)

    def isoformat(self):
        return f"{self._year:04d}-{self._month:02d}-{self._day:02d}"

    def ctime(self):
        return self.strftime("%c")

    def strftime(self, format):
        return _strftime(format, self._year, self._month, self._day, 0, 0, 0, 0, None, "")

    def __format__(self, spec):
        return self.strftime(spec) if spec else str(self)

    def replace(self, year=None, month=None, day=None):
        return date(self._year if year is None else year, self._month if month is None else month,
                    self._day if day is None else day)

    def __add__(self, other):
        if isinstance(other, timedelta):
            year, month, day = _from_ordinal(self.toordinal() + other._days)
            return date(year, month, day)
        else:
            raise TypeError(f"unsupported operand type(s) for +: 'datetime.date' and '{type(other).__name__}'")

    def __sub__(self, other):
        if isinstance(other, datetime):
            raise TypeError("unsupported operand type(s) for -: 'datetime.date' and 'datetime.datetime'")
        elif isinstance(other, date):
            return timedelta(self.toordinal() - other.toordinal())
        elif isinstance(other, timedelta):
            year, month, day = _from_ordinal(self.toordinal() - other._days)
            return date(year, month, day)
        else:
            raise TypeError(f"unsupported operand type(s) for -: 'datetime.date' and '{type(other).__name__}'")

    def _order(self, other, op):
        if isinstance(other, datetime):
            raise TypeError(f"'{op}' not supported between instances of 'datetime.date' and 'datetime.datetime'")
        return self.toordinal() - other.toordinal()

    def __eq__(self, other):
        if isinstance(other, datetime):
            return False
        elif isinstance(other, date):
            return self.toordinal() == other.toordinal()
        else:
            return False

    def __lt__(self, other):
        return self._order(other, "<") < 0

    def __le__(self, other):
        return self._order(other, "<=") <= 0

    def __gt__(self, other):
        return self._order(other, ">") > 0

    def __ge__(self, other):
        return self._order(other, ">=") >= 0

    def __hash__(self):
        return hash(self.toordinal())

    def __str__(self):
        return self.isoformat()

    def __repr__(self):
        return f"datetime.date({self._year}, {self._month}, {self._day})"


class time:
    def __init__(self, hour=0, minute=0, second=0, microsecond=0, tzinfo=None, *, fold=0):
        _check_time(hour, minute, second, microsecond)
        self._hour = hour
        self._minute = minute
        self._second = second
        self._microsecond = microsecond
        self._tzinfo = tzinfo
        if fold and fold != 1:
            raise ValueError("fold must be either 0 or 1")
        self._fold = fold

    @property
    def hour(self):
        return self._hour

    @property
    def minute(self):
        return self._minute

    @property
    def second(self):
        return self._second

    @property
    def microsecond(self):
        return self._microsecond

    @property
    def tzinfo(self):
        return self._tzinfo

    @property
    def fold(self):
        return self._fold

    @staticmethod
    def fromisoformat(text, /):
        hour, minute, second, us, zone = _read_time(text[1:] if text.startswith("T") else text, text)
        return time(hour, minute, second, us, zone)

    def _us(self):
        return ((self._hour * 60 + self._minute) * 60 + self._second) * 1000000 + self._microsecond

    def _offset(self):
        zone = self._tzinfo
        return None if zone is None else zone._at(None)

    def utcoffset(self):
        zone = self._tzinfo
        return None if zone is None else zone.utcoffset(None)

    def tzname(self):
        zone = self._tzinfo
        return None if zone is None else zone.tzname(None)

    def dst(self):
        zone = self._tzinfo
        return None if zone is None else zone.dst(None)

    def isoformat(self, timespec="auto"):
        text = _time_text(self._hour, self._minute, self._second, self._microsecond, timespec)
        offset = self._offset()
        return text if offset is None else text + _offset_text(offset, ":")

    def strftime(self, format):
        return _strftime(format, 1900, 1, 1, self._hour, self._minute, self._second, self._microsecond,
                         self._offset(), self.tzname() or "")

    def __format__(self, spec):
        return self.strftime(spec) if spec else str(self)

    def replace(self, hour=None, minute=None, second=None, microsecond=None, tzinfo=True, *, fold=None):
        if isinstance(tzinfo, bool):
            return time(self._hour if hour is None else hour, self._minute if minute is None else minute,
                        self._second if second is None else second,
                        self._microsecond if microsecond is None else microsecond, self._tzinfo,
                        fold=self._fold if fold is None else fold)
        else:
            return time(self._hour if hour is None else hour, self._minute if minute is None else minute,
                        self._second if second is None else second,
                        self._microsecond if microsecond is None else microsecond, tzinfo,
                        fold=self._fold if fold is None else fold)

    def _order(self, other):
        a, b = self._offset(), other._offset()
        if (a is None) != (b is None):
            raise TypeError("can't compare offset-naive and offset-aware times")
        return self._us() - (a or 0) - other._us() + (b or 0)

    def __eq__(self, other):
        if isinstance(other, time):
            return (self._offset() is None) == (other._offset() is None) and self._order(other) == 0
        else:
            return False

    def __lt__(self, other):
        return self._order(other) < 0

    def __le__(self, other):
        return self._order(other) <= 0

    def __gt__(self, other):
        return self._order(other) > 0

    def __ge__(self, other):
        return self._order(other) >= 0

    def __hash__(self):
        return hash(self._us() - (self._offset() or 0))

    def __str__(self):
        return self.isoformat()

    def __repr__(self):
        text = f"datetime.time({self._hour}, {self._minute}"
        if self._second or self._microsecond:
            text += f", {self._second}"
        if self._microsecond:
            text += f", {self._microsecond}"
        if self._fold:
            text += ", fold=1"
        if self._tzinfo is not None:
            text += f", tzinfo={self._tzinfo!r}"
        return text + ")"


class datetime(date):
    def __init__(self, year, month, day, hour=0, minute=0, second=0, microsecond=0, tzinfo=None, *, fold=0):
        if not __is_datetime(year, month, day, hour, minute, second, microsecond):
            _check_date(year, month, day)
            _check_time(hour, minute, second, microsecond)
        self._year = year
        self._month = month
        self._day = day
        self._hour = hour
        self._minute = minute
        self._second = second
        self._microsecond = microsecond
        self._tzinfo = tzinfo
        if fold and fold != 1:
            raise ValueError("fold must be either 0 or 1")
        self._fold = fold

    @property
    def hour(self):
        return self._hour

    @property
    def minute(self):
        return self._minute

    @property
    def second(self):
        return self._second

    @property
    def microsecond(self):
        return self._microsecond

    @property
    def tzinfo(self):
        return self._tzinfo

    @property
    def fold(self):
        return self._fold

    @staticmethod
    def now(tz=None):
        us = __time_time_ns() // 1000
        if tz is None:
            return _from_us(us + __time_zone_offset(us // 1000000) * 1000000, None)
        else:
            return tz._local(us)

    @staticmethod
    def today():
        return datetime.now()

    @staticmethod
    def utcnow():
        return _from_us(__time_time_ns() // 1000, None)

    @staticmethod
    def fromtimestamp(timestamp, tz=None):
        us = _timestamp_us(timestamp)
        if tz is None:
            return _from_us(us + __time_zone_offset(us // 1000000) * 1000000, None)
        else:
            return tz._local(us)

    @staticmethod
    def utcfromtimestamp(timestamp, /):
        return _from_us(_timestamp_us(timestamp), None)

    @staticmethod
    def fromordinal(n, /):
        return datetime.combine(date.fromordinal(n), time())

    @staticmethod
    def fromisocalendar(year, week, day):
        y, m, d = _from_iso_week(year, week, day)
        return datetime(y, m, d)

    @staticmethod
    def combine(date, time, tzinfo=True):
        if isinstance(tzinfo, bool):
            return datetime(date._year, date._month, date._day, time._hour, time._minute, time._second,
                            time._microsecond, time._tzinfo, fold=time._fold)
        else:
            return datetime(date._year, date._month, date._day, time._hour, time._minute, time._second,
                            time._microsecond, tzinfo, fold=time._fold)

    @staticmethod
    def fromisoformat(text, /):
        year, month, day, end = _read_date(text)
        if year < 0 or end + 1 == len(text):
            raise ValueError(f"Invalid isoformat string: {text!r}")
        if end == len(text):
            return datetime(year, month, day)
        hour, minute, second, us, zone = _read_time(text[end + 1:], text)
        return datetime(year, month, day, hour, minute, second, us, zone)

    @staticmethod
    def strptime(text, format, /):
        return _strptime(text, format)

    def date(self):
        return _new_date(self._year, self._month, self._day)

    def time(self):
        return _new_time(self._hour, self._minute, self._second, self._microsecond, None, self._fold)

    def timetz(self):
        return _new_time(self._hour, self._minute, self._second, self._microsecond, self._tzinfo, self._fold)

    def _us(self):
        # Since the start of 1970, as if this was in UTC.
        return __date_to_us(self._year, self._month, self._day, self._hour, self._minute, self._second,
                            self._microsecond)

    def _offset(self):
        zone = self._tzinfo
        return None if zone is None else zone._at(self)

    def utcoffset(self):
        zone = self._tzinfo
        return None if zone is None else zone.utcoffset(self)

    def tzname(self):
        zone = self._tzinfo
        return None if zone is None else zone.tzname(self)

    def dst(self):
        zone = self._tzinfo
        return None if zone is None else zone.dst(self)

    def _utc(self):
        # Microseconds since the start of 1970. Without a time zone, this is local time.
        us = self._us()
        offset = self._offset()
        if offset is not None:
            return us - offset
        # As CPython does it: the offset can change around this time.
        t = us // 1000000
        a = __time_zone_offset(t)
        u1 = t - a
        b = __time_zone_offset(u1)
        if u1 + b == t:
            u2 = u1 + 86400 if self._fold else u1 - 86400
            b = __time_zone_offset(u2) if u2 >= 0 else a
            if a == b:
                return u1 * 1000000 + self._microsecond
        u2 = t - b
        if u2 + __time_zone_offset(u2) == t:
            return u2 * 1000000 + self._microsecond
        if u1 + __time_zone_offset(u1) == t:
            return u1 * 1000000 + self._microsecond
        return (min(u1, u2) if self._fold else max(u1, u2)) * 1000000 + self._microsecond

    def timetuple(self):
        summer = self.dst()
        return self._tuple(self.hour, self.minute, self.second, -1 if summer is None else 1 if summer else 0)

    def utctimetuple(self):
        offset = self.utcoffset()
        then = self if offset is None else self.replace(tzinfo=None) - offset
        return then._tuple(then.hour, then.minute, then.second, 0)

    def timestamp(self):
        return self._utc() / 1000000

    def astimezone(self, tz):
        return tz._local(self._utc())

    def isoformat(self, sep="T", timespec="auto"):
        clock = _time_text(self._hour, self._minute, self._second, self._microsecond, timespec)
        text = f"{self._year:04d}-{self._month:02d}-{self._day:02d}{sep}{clock}"
        offset = self._offset()
        return text if offset is None else text + _offset_text(offset, ":")

    def strftime(self, format):
        return _strftime(format, self._year, self._month, self._day, self._hour, self._minute, self._second,
                         self._microsecond, self._offset(), self.tzname() or "")

    def replace(self, year=None, month=None, day=None, hour=None, minute=None, second=None, microsecond=None,
                tzinfo=True, *, fold=None):
        new = datetime(self._year if year is None else year, self._month if month is None else month,
                       self._day if day is None else day, self._hour if hour is None else hour,
                       self._minute if minute is None else minute, self._second if second is None else second,
                       self._microsecond if microsecond is None else microsecond, self._tzinfo)
        if not isinstance(tzinfo, bool):
            new._tzinfo = tzinfo
        new._fold = self._fold if fold is None else fold
        return new

    def __add__(self, other):
        if isinstance(other, timedelta):
            return _shifted(self, other._days, other._seconds, other._microseconds)
        else:
            raise TypeError(f"unsupported operand type(s) for +: 'datetime.datetime' and '{type(other).__name__}'")

    def __sub__(self, other):
        if isinstance(other, datetime):
            if self._tzinfo is other._tzinfo:
                return timedelta(0, 0, self._us() - other._us())
            a, b = self._offset(), other._offset()
            if (a is None) != (b is None):
                raise TypeError("can't subtract offset-naive and offset-aware datetimes")
            return timedelta(0, 0, self._us() - (a or 0) - other._us() + (b or 0))
        elif isinstance(other, timedelta):
            return _shifted(self, -other._days, -other._seconds, -other._microseconds)
        else:
            raise TypeError(f"unsupported operand type(s) for -: 'datetime.datetime' and '{type(other).__name__}'")

    def _order(self, other, op):
        if isinstance(other, datetime):
            if self._tzinfo is other._tzinfo:
                return self._us() - other._us()
            a, b = self._offset(), other._offset()
            if (a is None) != (b is None):
                raise TypeError("can't compare offset-naive and offset-aware datetimes")
            return self._us() - (a or 0) - other._us() + (b or 0)
        else:
            raise TypeError(f"'{op}' not supported between instances of 'datetime.datetime' and 'datetime.date'")

    def __eq__(self, other):
        if isinstance(other, datetime):
            zone, second = self._tzinfo, other._tzinfo
            if zone is not second:
                if (self._offset() is None) != (other._offset() is None):
                    return False
                if zone is not None and zone._is_unclear(self) or second is not None and second._is_unclear(other):
                    return False
            return self._order(other, "==") == 0
        else:
            return False

    def __hash__(self):
        return hash(self._us() - ((self.replace(fold=0) if self._fold else self)._offset() or 0))

    def __str__(self):
        return self.isoformat(" ")

    def __repr__(self):
        text = f"datetime.datetime({self._year}, {self._month}, {self._day}, {self._hour}, {self._minute}"
        if self._second or self._microsecond:
            text += f", {self._second}"
        if self._microsecond:
            text += f", {self._microsecond}"
        if self._fold:
            text += ", fold=1"
        if self._tzinfo is not None:
            text += f", tzinfo={self._tzinfo!r}"
        return text + ")"


def _new_date(year, month, day):
    return date(year, month, day)


def _new_time(hour, minute, second, microsecond, tzinfo, fold):
    return time(hour, minute, second, microsecond, tzinfo, fold=fold)


def _from_us(us, tzinfo):
    if not -62135596800000000 <= us < 253402300800000000:
        raise OverflowError("date value out of range")
    return _unpacked(__datetime_from_us(us), tzinfo)


def _shifted(start, days, seconds, microseconds):
    all = __datetime_add(start._year, start._month, start._day, start._hour, start._minute, start._second,
                         start._microsecond, days, seconds, microseconds)
    if all < 0:
        raise OverflowError("date value out of range")
    return _unpacked(all, start._tzinfo)


def _unpacked(all, tzinfo):
    return datetime(all >> 46, all >> 42 & 15, all >> 37 & 31, all >> 32 & 31, all >> 26 & 63, all >> 20 & 63,
                    all & 1048575, tzinfo)


def _timestamp_us(timestamp):
    if isinstance(timestamp, float):
        if timestamp != timestamp:
            raise ValueError("Invalid value NaN (not a number)")
        whole = int(timestamp // 1)
        us = whole * 1000000 + round((timestamp - whole) * 1e6)
    else:
        us = timestamp * 1000000
    if not -62135596800000000 <= us < 253402300800000000:
        raise ValueError(f"year is out of range")
    return us


def _from_iso_week(year, week, day):
    if not MINYEAR <= year <= MAXYEAR:
        raise ValueError(f"Year is out of range: {year}")
    first = _week_one(year)
    if not 1 <= week <= (_week_one(year + 1) - first) // 7:
        raise ValueError(f"Invalid week: {week}")
    if not 1 <= day <= 7:
        raise ValueError(f"Invalid weekday: {day} (range is [1, 7])")
    return _date_at(first + (week - 1) * 7 + day - 1)


def _date_at(n):
    if n < 1 or n > 3652059:
        raise ValueError(f"year {0 if n < 1 else 10000} is out of range")
    return _from_ordinal(n)


def _digits(text, start, count):
    # -1 if there are not that many digits.
    if start + count > len(text):
        return -1
    value = 0
    for i in range(start, start + count):
        if not "0" <= text[i] <= "9":
            return -1
        value = value * 10 + ord(text[i]) - 48
    return value


def _read_date(text):
    # The date at the start of the text, and where it ends. The year is -1 if
    # there is none.
    year = _digits(text, 0, 4)
    dash = 1 if text[4:5] == "-" else 0
    at = 4 + dash
    if text[at:at + 1] == "W":
        week = _digits(text, at + 1, 2)
        at += 3
        day = 1
        if at < len(text) and (text[at] == "-") == (dash == 1) and _digits(text, at + dash, 1) >= 0:
            day = _digits(text, at + dash, 1)
            at += dash + 1
        if year < 0 or week < 0:
            return -1, 0, 0, 0
        y, m, d = _from_iso_week(year, week, day)
        return y, m, d, at
    month = _digits(text, at, 2)
    if dash and text[at + 2:at + 3] != "-":
        return -1, 0, 0, 0
    day = _digits(text, at + 2 + dash, 2)
    if month < 0 or day < 0:
        return -1, 0, 0, 0
    return year, month, day, at + 4 + dash


def _read_clock(text, whole):
    # Hours, minutes, seconds and microseconds.
    parts = [0, 0, 0]
    at = 0
    colon = 1 if text[2:3] == ":" else 0
    for i in range(3):
        if i:
            if at == len(text):
                break
            if colon and text[at] != ":":
                raise ValueError(f"Invalid isoformat string: {whole!r}")
            at += colon
        parts[i] = _digits(text, at, 2)
        if parts[i] < 0:
            raise ValueError(f"Invalid isoformat string: {whole!r}")
        at += 2
        if i < 2 and text[at:at + 1] in (".", ","):
            raise ValueError(f"Invalid isoformat string: {whole!r}")
    us = 0
    if at < len(text):
        count = len(text) - at - 1
        if text[at] not in ".," or count == 0 or _digits(text, at + 1, count) < 0:
            raise ValueError(f"Invalid isoformat string: {whole!r}")
        us = int(text[at + 1:at + 7].ljust(6, "0"))
    return parts[0], parts[1], parts[2], us


def _read_time(text, whole):
    at = max(text.find("+"), text.find("-"), text.find("Z"))
    clock = text if at < 0 else text[:at]
    hour, minute, second, us = _read_clock(clock, whole)
    if at < 0:
        return hour, minute, second, us, None
    if text[at] == "Z":
        if at + 1 != len(text):
            raise ValueError(f"Invalid isoformat string: {whole!r}")
        return hour, minute, second, us, UTC
    h, m, s, part = _read_clock(text[at + 1:], whole)
    offset = ((h * 60 + m) * 60 + s) * 1000000 + part
    if offset == 0:
        return hour, minute, second, us, UTC
    return hour, minute, second, us, timezone(timedelta(0, 0, -offset if text[at] == "-" else offset))


def _greatest(c):
    # The greatest value of a directive for a number.
    if c == "Y" or c == "G":
        return 9999
    if c == "m" or c == "I":
        return 12
    if c == "d":
        return 31
    if c == "H":
        return 23
    if c == "M":
        return 59
    if c == "S":
        return 61
    if c == "w":
        return 6
    if c == "u":
        return 7
    if c == "y":
        return 99
    return 366 if c == "j" else 53


def _strptime(text, format):
    # %c, %x and %X stand for other directives.
    form = "%%".join([part.replace("%c", "%a %b %d %X %Y").replace("%x", "%m/%d/%y").replace("%X", "%H:%M:%S")
                      for part in format.split("%%")])
    directives = [part[:1] for piece in form.split("%%") for part in piece.split("%")[1:]]
    for c in directives:
        if not c.strip():
            raise ValueError(f"stray % in format '{format}'")
        if c == "Z":
            raise ValueError("strptime() does not support %Z here")
        if c not in "aAbBdfGHIjmMpSuUVwWyYz":
            raise ValueError(f"'{c}' is a bad directive in format '{format}'")
    for k, c in enumerate(directives):
        if directives.index(c) < k:
            # An re.PatternError in CPython, so not a ValueError.
            raise Exception(f"redefinition of group name {c!r}")
    year, month, day, hour, minute, second, us = 1900, 1, 1, 0, 0, 0, 0
    yearday = 0
    weekday = week = iso_year = iso_week = -1
    sunday = 0
    has_year = half_day = afternoon = False
    zone = None
    at = 0
    i = 0
    failure = f"time data {text!r} does not match format {format!r}"
    while i < len(form):
        c = form[i]
        i += 1
        if c.isspace():
            while i < len(form) and form[i].isspace():
                i += 1
            if at == len(text) or not text[at].isspace():
                raise ValueError(failure)
            while at < len(text) and text[at].isspace():
                at += 1
            continue
        if c != "%":
            if text[at:at + 1].lower() != c.lower():
                raise ValueError(failure)
            at += 1
            continue
        c = form[i]
        i += 1
        if c in "YGymdjHIMSUWVwu":
            most = _greatest(c)
            least = 1 if c in "mdjIVu" else 0
            size = 4 if most == 9999 else 3 if most == 366 else 1 if most < 10 else 2
            if c in "dHI" and text[at:at + 1] == " ":
                at += 1
                size = 1
            value = _digits(text, at, size)
            if c not in "YGy":
                while size > 1 and not least <= value <= most:
                    size -= 1
                    value = _digits(text, at, size)
            # CPython lets %V match a single 0, which is then an invalid week.
            if not (0 if c == "V" else least) <= value <= most:
                raise ValueError(failure)
            at += size
            if c == "Y":
                year = value
                has_year = True
            elif c == "y":
                year = value + (1900 if value > 68 else 2000)
                has_year = True
            elif c == "m":
                month = value
            elif c == "d":
                day = value
            elif c == "j":
                yearday = value
            elif c == "H" or c == "I":
                hour = value
                half_day = c == "I"
            elif c == "M":
                minute = value
            elif c == "S":
                second = value
            elif c == "w":
                weekday = (value + 6) % 7
            elif c == "u":
                weekday = value - 1
            elif c == "G":
                iso_year = value
            elif c == "V":
                iso_week = value
            else:
                week = value
                sunday = 1 if c == "U" else 0
        elif c == "f":
            size = 0
            while size < 6 and _digits(text, at, size + 1) >= 0:
                size += 1
            if size == 0:
                raise ValueError(failure)
            us = int(text[at:at + size].ljust(6, "0"))
            at += size
        elif c in "aAbB":
            found = -1
            names = [name for name in _DAYS] if c in "aA" else [name for name in _MONTHS]
            for k, name in enumerate(names):
                part = name[:3] if c in "ab" else name
                if text[at:at + len(part)].lower() == part.lower():
                    found = k
                    at += len(part)
                    break
            if found < 0:
                raise ValueError(failure)
            if c in "bB":
                month = found + 1
            else:
                weekday = found
        elif c == "p":
            half = text[at:at + 2].lower()
            if half not in ("am", "pm"):
                raise ValueError(failure)
            at += 2
            afternoon = half == "pm"
        elif c == "z":
            if text[at:at + 1] == "Z":
                at += 1
                zone = UTC
            else:
                sign = text[at:at + 1]
                h = _digits(text, at + 1, 2)
                colon = 1 if text[at + 3:at + 4] == ":" else 0
                m = _digits(text, at + 3 + colon, 2)
                if sign not in ("+", "-") or h < 0 or not 0 <= m <= 59:
                    raise ValueError(failure)
                at += 5 + colon
                if at < len(text) and (text[at] == ":" or "0" <= text[at] <= "9"):
                    raise ValueError("strptime() does not support seconds in %z here")
                minutes = h * 60 + m
                zone = timezone(timedelta(0, (-minutes if sign == "-" else minutes) * 60)) if minutes else UTC
        else:
            if text[at:at + 1] != "%":
                raise ValueError(failure)
            at += 1
    if at != len(text):
        raise ValueError(f"unconverted data remains: {text[at:]}")
    if half_day:
        hour = hour % 12 + (12 if afternoon else 0)
    if iso_year >= 0:
        if yearday:
            raise ValueError("Day of the year directive '%j' is not compatible with ISO year directive '%G'. "
                             "Use '%Y' instead.")
        if iso_week < 0 or weekday < 0:
            raise ValueError("ISO year directive '%G' must be used with the ISO week directive '%V' and a weekday "
                             "directive ('%A', '%a', '%w', or '%u').")
    elif iso_week >= 0:
        if not has_year or weekday < 0:
            raise ValueError("ISO week directive '%V' must be used with the ISO year directive '%G' and a weekday "
                             "directive ('%A', '%a', '%w', or '%u').")
        raise ValueError("ISO week directive '%V' is incompatible with the year directive '%Y'. "
                         "Use the ISO year '%G' instead.")
    # Like CPython, work with a leap year for February 29 without a year, which 1900 then refuses.
    leap_day = not has_year and month == 2 and day == 29
    if leap_day:
        year = 1904
    if yearday or week >= 0 and weekday >= 0:
        _check_date(year, 1, 1)
        n = _to_ordinal(year, 1, 1)
        if yearday:
            n += yearday - 1
        else:
            # Week 1 starts with the first Sunday or Monday; `skipped` days of its week are in the last year.
            skipped = (n + 6 + sunday) % 7
            n += (weekday + sunday) % 7 - skipped + 7 * (week if skipped else max(week - 1, 0))
        year, month, day = _date_at(n)
    elif iso_year >= 0:
        year, month, day = _from_iso_week(iso_year, iso_week, weekday + 1)
    if leap_day:
        year = 1900
    return datetime(year, month, day, hour, minute, second, us, zone)


UTC = timezone(timedelta(0))
_timezone_utc = UTC
_timezone_min = timezone(timedelta(0, -86340))
_timezone_max = timezone(timedelta(0, 86340))
_timedelta_resolution = timedelta(0, 0, 1)
_timedelta_min = timedelta(-999999999)
_timedelta_max = timedelta(999999999, 86399, 999999)
_date_min = date(1, 1, 1)
_date_max = date(9999, 12, 31)
_date_resolution = timedelta(1)
_time_min = time(0, 0)
_time_max = time(23, 59, 59, 999999)
_time_resolution = timedelta(0, 0, 1)
_datetime_min = datetime(1, 1, 1)
_datetime_max = datetime(9999, 12, 31, 23, 59, 59, 999999)
_datetime_resolution = timedelta(0, 0, 1)
