from math import gcd


def _power(base, exponent):
    # Of a positive exponent or 0, so that it is an integer.
    return int(base**exponent)


def _digits(text):
    # Digits, with single underscores between them.
    return text != "" and all([part.isdecimal() for part in text.split("_")])


def _parse(text):
    # "3", "-3/4", "1.5e-3": the numerator and denominator.
    number = text.strip()
    negative = number[:1] == "-"
    if number[:1] in ("-", "+"):
        number = number[1:]
    top = 0
    bottom = 1
    valid = False
    if "/" in number:
        a, _, b = number.partition("/")
        a = a.rstrip()
        b = b.lstrip()
        if _digits(a) and _digits(b):
            valid = True
            top = int(a)
            bottom = int(b)
    else:
        number, mark, power = number.replace("E", "e").partition("e")
        whole, point, part = number.partition(".")
        sign = power[:1]
        size = power[1:] if sign in ("-", "+") else power
        valid = (
            (_digits(whole) or whole == "" and part != "")
            and (_digits(part) or part == "" and whole != "")
            and (mark == "" or _digits(size))
        )
        if valid:
            part = part.replace("_", "")
            top = int(whole + part if whole else part)
            bottom = _power(10, len(part))
            if mark:
                if sign == "-":
                    bottom *= _power(10, int(size))
                else:
                    top *= _power(10, int(size))
    if not valid:
        raise ValueError(f"Invalid literal for Fraction: {text!r}")
    return -top if negative else top, bottom


def _ratio(value):
    if isinstance(value, Fraction):
        return value.numerator, value.denominator
    elif isinstance(value, str):
        return _parse(value)
    elif isinstance(value, (int, float)):
        return value.as_integer_ratio()
    else:
        raise TypeError("argument should be a string or a Rational instance or have the as_integer_ratio() method")


def _of(top, bottom):
    # A fraction in lowest terms.
    result = Fraction()
    if bottom == 0:
        raise ZeroDivisionError(f"Fraction({top}, 0)")
    common = gcd(top, bottom)
    if bottom < 0:
        common = -common
    result.numerator = top // common
    result.denominator = bottom // common
    return result


class Fraction:
    def __init__(self, numerator=0, denominator=None):
        top, bottom = _ratio(numerator)
        if denominator is not None:
            if isinstance(numerator, (str, float)) or isinstance(denominator, (str, float)):
                raise TypeError("both arguments should be Rational instances")
            a, b = _ratio(denominator)
            top *= b
            bottom *= a
        if bottom == 0:
            raise ZeroDivisionError(f"Fraction({top}, 0)")
        common = gcd(top, bottom)
        if bottom < 0:
            common = -common
        self.numerator = top // common
        self.denominator = bottom // common

    @classmethod
    def from_float(cls, f):
        return Fraction(f)

    def as_integer_ratio(self):
        return self.numerator, self.denominator

    def is_integer(self):
        return self.denominator == 1

    def limit_denominator(self, max_denominator=1000000):
        if max_denominator < 1:
            raise ValueError("max_denominator should be at least 1")
        if self.denominator <= max_denominator:
            return _of(self.numerator, self.denominator)
        # The continued fraction, as far as the denominator allows.
        a, b = self.numerator, self.denominator
        top, bottom = 1, 0
        last_top, last_bottom = 0, 1
        while True:
            whole = a // b
            if last_bottom + whole * bottom > max_denominator:
                break
            last_top, top = top, last_top + whole * top
            last_bottom, bottom = bottom, last_bottom + whole * bottom
            a, b = b, a - whole * b
        # The nearest is the last one, or the one with as much as fits of the next step.
        steps = (max_denominator - last_bottom) // bottom
        other = _of(last_top + steps * top, last_bottom + steps * bottom)
        nearest = _of(top, bottom)
        if abs(nearest - self) <= abs(other - self):
            return nearest
        return other

    def __repr__(self):
        return f"Fraction({self.numerator}, {self.denominator})"

    def __str__(self):
        if self.denominator == 1:
            return str(self.numerator)
        return f"{self.numerator}/{self.denominator}"

    def __add__(self, other):
        if isinstance(other, float):
            return float(self) + other
        elif isinstance(other, (int, Fraction)):
            a, b = _ratio(other)
            return _of(self.numerator * b + a * self.denominator, self.denominator * b)
        else:
            return NotImplemented

    def __radd__(self, other):
        return self + other

    def __sub__(self, other):
        if isinstance(other, float):
            return float(self) - other
        elif isinstance(other, (int, Fraction)):
            a, b = _ratio(other)
            return _of(self.numerator * b - a * self.denominator, self.denominator * b)
        else:
            return NotImplemented

    def __rsub__(self, other):
        return -self + other

    def __mul__(self, other):
        if isinstance(other, float):
            return float(self) * other
        elif isinstance(other, (int, Fraction)):
            a, b = _ratio(other)
            return _of(self.numerator * a, self.denominator * b)
        else:
            return NotImplemented

    def __rmul__(self, other):
        return self * other

    def __truediv__(self, other):
        if isinstance(other, float):
            return float(self) / other
        elif isinstance(other, (int, Fraction)):
            a, b = _ratio(other)
            return _of(self.numerator * b, self.denominator * a)
        else:
            return NotImplemented

    def __rtruediv__(self, other):
        if isinstance(other, float):
            return other / float(self)
        elif isinstance(other, int):
            return _of(other * self.denominator, self.numerator)
        else:
            return NotImplemented

    def __floordiv__(self, other):
        if isinstance(other, float):
            return float(self) // other
        elif isinstance(other, (int, Fraction)):
            a, b = _ratio(other)
            return (self.numerator * b) // (self.denominator * a)
        else:
            return NotImplemented

    def __rfloordiv__(self, other):
        if isinstance(other, float):
            return other // float(self)
        elif isinstance(other, int):
            return other * self.denominator // self.numerator
        else:
            return NotImplemented

    def __mod__(self, other):
        if isinstance(other, float):
            return float(self) % other
        elif isinstance(other, (int, Fraction)):
            a, b = _ratio(other)
            return _of((self.numerator * b) % (a * self.denominator), self.denominator * b)
        else:
            return NotImplemented

    def __rmod__(self, other):
        if isinstance(other, float):
            return other % float(self)
        elif isinstance(other, int):
            return _of(other * self.denominator % self.numerator, self.denominator)
        else:
            return NotImplemented

    def __divmod__(self, other):
        return self // other, self % other

    def __pow__(self, other):
        if isinstance(other, float):
            return float(self) ** other
        elif isinstance(other, int):
            if other >= 0:
                return _of(_power(self.numerator, other), _power(self.denominator, other))
            if self.numerator == 0:
                raise ZeroDivisionError(f"Fraction({_power(self.denominator, -other)}, 0)")
            return _of(_power(self.denominator, -other), _power(self.numerator, -other))
        else:
            return NotImplemented

    def __neg__(self):
        return _of(-self.numerator, self.denominator)

    def __pos__(self):
        return _of(self.numerator, self.denominator)

    def __abs__(self):
        return _of(abs(self.numerator), self.denominator)

    def __float__(self):
        return self.numerator / self.denominator

    def __int__(self):
        return self.__trunc__()

    def __trunc__(self):
        if self.numerator < 0:
            return -(-self.numerator // self.denominator)
        return self.numerator // self.denominator

    def __floor__(self):
        return self.numerator // self.denominator

    def __ceil__(self):
        return -(-self.numerator // self.denominator)

    def __round__(self, ndigits=None):
        if ndigits is None:
            whole, rest = divmod(self.numerator, self.denominator)
            if 2 * rest > self.denominator or 2 * rest == self.denominator and whole % 2 == 1:
                return whole + 1
            return whole
        else:
            shift = _power(10, abs(ndigits))
            if ndigits > 0:
                return _of(round(self * shift), shift)
            return _of(round(self / shift) * shift, 1)

    def __bool__(self):
        return self.numerator != 0

    def __hash__(self):
        # The same as of an equal integer or float.
        modulus = 2**61 - 1
        if self.denominator == 1:
            return hash(self.numerator)
        if self.denominator % modulus == 0:
            result = 314159
        else:
            result = abs(self.numerator) % modulus * pow(self.denominator, modulus - 2, modulus) % modulus
        if self.numerator < 0:
            result = -result
        return -2 if result == -1 else result

    def _compare(self, other):
        a, b = _ratio(other)
        return self.numerator * b - a * self.denominator

    def __eq__(self, other):
        if isinstance(other, float):
            return other - other == 0 and self._compare(other) == 0
        elif isinstance(other, (int, Fraction)):
            return self._compare(other) == 0
        else:
            return NotImplemented

    def __lt__(self, other):
        if isinstance(other, float):
            return self._compare(other) < 0 if other - other == 0 else 0.0 < other
        elif isinstance(other, (int, Fraction)):
            return self._compare(other) < 0
        else:
            return NotImplemented

    def __le__(self, other):
        if isinstance(other, float):
            return self._compare(other) <= 0 if other - other == 0 else 0.0 <= other
        elif isinstance(other, (int, Fraction)):
            return self._compare(other) <= 0
        else:
            return NotImplemented

    def __gt__(self, other):
        if isinstance(other, float):
            return self._compare(other) > 0 if other - other == 0 else 0.0 > other
        elif isinstance(other, (int, Fraction)):
            return self._compare(other) > 0
        else:
            return NotImplemented

    def __ge__(self, other):
        if isinstance(other, float):
            return self._compare(other) >= 0 if other - other == 0 else 0.0 >= other
        elif isinstance(other, (int, Fraction)):
            return self._compare(other) >= 0
        else:
            return NotImplemented
