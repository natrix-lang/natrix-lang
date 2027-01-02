# The same algorithms as in CPython, so that a seed gives the same numbers.

from math import (acos as _acos, ceil as _ceil, cos as _cos, exp as _exp, fabs as _fabs, isfinite as _isfinite, lgamma as _lgamma,
                  log as _log, log2 as _log2, pi as _pi, sin as _sin, sqrt as _sqrt)

# The functions whose names start with "_" have as their first argument where the
# numbers come from: b"" is the generator of this module, see `Source` in
# `src/runtime/library.rs`.

# What gauss() has left over: nothing or one number.
_spare: list[float] = []


def _hashed(data):
    # The data as a big number, with its SHA-512 at the end
    whole = len(data) - len(data) % 128
    state = __hash_add(5, b"", data, whole) if whole else b""
    return int.from_bytes(data + __hash_end(5, state, data[whole:], len(data)), "big")


def _seed(source, a, version):
    if a is None:
        __random_entropy(source)
    elif isinstance(a, (bool, int)):
        __random_seed(source, a)
    elif isinstance(a, float):
        __random_seed(source, hash(a) % 18446744073709551616)
    elif isinstance(a, str):
        if version != 2:
            raise NotImplementedError("natrix only has version 2 of seeds that are strings")
        __random_seed(source, _hashed(a.encode()))
    elif isinstance(a, (bytes, bytearray)):
        __random_seed(source, _hashed(bytes(a)))
    else:
        raise TypeError("The only supported seed types are:\nNone, int, float, str, bytes, and bytearray.")


def _randrange(source, start, stop, step):
    if stop is None:
        if start <= 0:
            raise ValueError("empty range for randrange()")
        return __random_below(source, start)
    else:
        width = stop - start
        if step == 1:
            if width <= 0:
                raise ValueError(f"empty range in randrange({start}, {stop})")
            return start + __random_below(source, width)
        if step > 0:
            count = (width + step - 1) // step
        elif step < 0:
            count = (width + step + 1) // step
        else:
            raise ValueError("zero step for randrange()")
        if count <= 0:
            raise ValueError(f"empty range in randrange({start}, {stop}, {step})")
        return start + step * __random_below(source, count)


def _choice(source, seq):
    if not len(seq):
        raise IndexError("Cannot choose from an empty sequence")
    return seq[__random_below(source, len(seq))]


def _choices(source, population, weights, cum_weights, k):
    if cum_weights is not None:
        if weights is not None:
            raise TypeError("Cannot specify both weights and cumulative weights")
        return _weighted(source, population, cum_weights, k)
    elif weights is not None:
        # Integers are added exactly, as long as there are only integers.
        whole = 0
        sums: list[int] = []
        total = 0.0
        bounds: list[float] = []
        for weight in weights:
            if isinstance(weight, int) and not bounds:
                whole += weight
                sums.append(whole)
            else:
                if sums and not bounds:
                    total += whole
                    bounds = [bound + 0.0 for bound in sums]
                total += weight
                bounds.append(total)
        if bounds:
            return _weighted(source, population, bounds, k)
        return _weighted(source, population, sums, k, True)
    else:
        size = len(population) + 0.0
        return [population[int(__random_random(source) * size)] for _ in range(k)]


def _weighted(source, population, bounds, k, whole=False):
    n = len(population)
    if len(bounds) != n:
        raise ValueError("The number of weights does not match the population")
    total = bounds[-1] + 0.0
    if total <= 0.0:
        raise ValueError("Total of weights must be greater than zero")
    if not _isfinite(total):
        raise ValueError("Total of weights must be finite")
    if whole:
        # Comparing integers with integers gives the same, and is faster.
        return [population[_place(bounds, int(__random_random(source) * total), n - 1)] for _ in range(k)]
    return [population[_place(bounds, __random_random(source) * total, n - 1)] for _ in range(k)]


def _sums(numbers):
    sums = []
    for number in numbers:
        if sums:
            total = total + number
        else:
            total = number
        sums.append(total)
    return sums


def _place(bounds, x, high):
    # The first bound that is above x.
    low = 0
    while low < high:
        middle = (low + high) // 2
        if x < bounds[middle]:
            high = middle
        else:
            low = middle + 1
    return low


def _shuffle(source, x):
    for i in range(len(x) - 1, 0, -1):
        j = __random_below(source, i + 1)
        x[i], x[j] = x[j], x[i]


def _sample(source, population, k, counts):
    if isinstance(population, dict):
        raise TypeError("Population must be a sequence.  For dicts or sets, use sorted(d).")
    n = len(population)
    if counts is not None:
        sums = _sums(counts)
        if len(sums) != n:
            raise ValueError("The number of counts does not match the population")
        total = sums[-1] if sums else 0
        if not isinstance(total, int):
            raise TypeError("Counts must be integers")
        if total < 0:
            raise ValueError("Counts must be non-negative")
        if total >= 2 ** 63:
            raise OverflowError("Python int too large to convert to C ssize_t")
        return [population[_place(sums, place, n - 1)] for place in _picked(source, None, total, k)]
    return _picked(source, population, n, k)


def _picked(source, population, n, k):
    # None stands for range(n).
    if not 0 <= k <= n:
        raise ValueError("Sample larger than population or is negative")
    size = 21
    if k > 5:
        size += 4 ** _ceil(_log(k * 3, 4))
    if n <= size:
        if population is None:
            pool = list(range(n))
        else:
            pool = list(population)
        picked = pool[:0]
        for i in range(k):
            j = __random_below(source, n - i)
            picked.append(pool[j])
            pool[j] = pool[n - i - 1]
        return picked
    seen: dict[int, bool] = {}
    places: list[int] = []
    for i in range(k):
        j = __random_below(source, n)
        while j in seen:
            j = __random_below(source, n)
        seen[j] = True
        places.append(j)
    if population is None:
        return places
    else:
        return [population[place] for place in places]


def _triangular(source, low, high, mode):
    u = __random_random(source)
    if high == low:
        return low + 0.0
    if mode is None:
        c = 0.5
    else:
        c = (mode - low) / (high - low)
    if u > c:
        return high + (low - high) * _sqrt((1.0 - u) * (1.0 - c))
    return low + (high - low) * _sqrt(u * c)


def _gauss(source, spare, mu, sigma):
    if spare:
        z = spare.pop()
    else:
        angle = __random_random(source) * (2.0 * _pi)
        radius = _sqrt(-2.0 * _log(1.0 - __random_random(source)))
        z = _cos(angle) * radius
        spare.append(_sin(angle) * radius)
    return mu + z * sigma


def _normalvariate(source, mu, sigma):
    while True:
        u1 = __random_random(source)
        u2 = 1.0 - __random_random(source)
        z = 4 * _exp(-0.5) / _sqrt(2.0) * (u1 - 0.5) / u2
        if z * z / 4.0 <= -_log(u2):
            return mu + z * sigma


def _expovariate(source, lambd):
    return -_log(1.0 - __random_random(source)) / lambd


def _gammavariate(source, alpha, beta):
    if alpha <= 0.0 or beta <= 0.0:
        raise ValueError("gammavariate: alpha and beta must be > 0.0")
    if alpha > 1.0:
        # R.C.H. Cheng, The generation of Gamma variables with non-integral shape parameters
        a = _sqrt(2.0 * alpha - 1.0)
        b = alpha - _log(4.0)
        c = alpha + a
        while True:
            u1 = __random_random(source)
            if not 1e-7 < u1 < 0.9999999:
                continue
            u2 = 1.0 - __random_random(source)
            v = _log(u1 / (1.0 - u1)) / a
            x = alpha * _exp(v)
            z = u1 * u1 * u2
            r = b + c * v - x
            if r + (1.0 + _log(4.5)) - 4.5 * z >= 0.0 or r >= _log(z):
                return x * beta
    elif alpha == 1.0:
        return -_log(1.0 - __random_random(source)) * beta
    else:
        # Algorithm GS of Ahrens and Dieter
        while True:
            u = __random_random(source)
            b = (_exp(1.0) + alpha) / _exp(1.0)
            p = b * u
            if p <= 1.0:
                x = p ** (1.0 / alpha)
            else:
                x = -_log((b - p) / alpha)
            u1 = __random_random(source)
            if p > 1.0:
                if u1 <= x ** (alpha - 1.0):
                    break
            elif u1 <= _exp(-x):
                break
        return x * beta


def _betavariate(source, alpha, beta):
    y = _gammavariate(source, alpha, 1.0)
    if y:
        return y / (y + _gammavariate(source, beta, 1.0))
    return 0.0


def _vonmisesvariate(source, mu, kappa):
    # N.I. Fisher, Statistical Analysis of Circular Data
    if kappa <= 1e-6:
        return 2.0 * _pi * __random_random(source)
    s = 0.5 / kappa
    r = s + _sqrt(1.0 + s * s)
    while True:
        z = _cos(_pi * __random_random(source))
        d = z / (r + z)
        u2 = __random_random(source)
        if u2 < 1.0 - d * d or u2 <= (1.0 - d) * _exp(d):
            break
    q = 1.0 / r
    f = (q + z) / (1.0 + q * z)
    if __random_random(source) > 0.5:
        return (mu + _acos(f)) % (2.0 * _pi)
    return (mu - _acos(f)) % (2.0 * _pi)


def _binomialvariate(source, n, p):
    if n < 0:
        raise ValueError("n must be non-negative")
    if p <= 0.0 or p >= 1.0:
        if p == 0.0:
            return 0
        if p == 1.0:
            return n
        raise ValueError("p must be in the range 0.0 <= p <= 1.0")
    if n == 1:
        return int(__random_random(source) < p)
    if p > 0.5:
        return n - _binomialvariate(source, n, 1.0 - p)
    if n * p < 10.0:
        # The geometric method of Devroye
        x = 0
        y = 0
        c = _log2(1.0 - p)
        if not c:
            return x
        while True:
            y += int(_log2(__random_random(source)) / c // 1.0) + 1
            if y > n:
                return x
            x += 1
    # Wolfgang Hoermann, The Generation of Binomial Random Variates
    spq = _sqrt(n * p * (1.0 - p))
    b = 1.15 + 2.53 * spq
    a = -0.0873 + 0.0248 * b + 0.01 * p
    c = n * p + 0.5
    vr = 0.92 - 4.2 / b
    alpha = (2.83 + 5.1 / b) * spq
    lpq = _log(p / (1.0 - p))
    m = int((n + 1) * p)
    h = _lgamma(m + 1) + _lgamma(n - m + 1)
    while True:
        u = __random_random(source) - 0.5
        us = 0.5 - _fabs(u)
        k = int(((2.0 * a / us + b) * u + c) // 1.0)
        if k < 0 or k > n:
            continue
        v = __random_random(source)
        if us >= 0.07 and v <= vr:
            return k
        v *= alpha / (a / (us * us) + b)
        if _log(v) <= h - _lgamma(k + 1) - _lgamma(n - k + 1) + (k - m) * lpq:
            return k


def _randbytes(source, n):
    return __random_bits(source, n * 8).to_bytes(n, "little")


def _getstate(source, spare):
    state = tuple(__random_state(source))
    left: float | None = None
    if spare:
        left = spare[0]
    return 3, state, left


def _setstate(source, spare, state):
    version, numbers, left = state
    if version != 3:
        raise ValueError(f"state with version {version} passed to Random.setstate() of version 3")
    if len(numbers) != 625:
        raise ValueError("state vector is the wrong size")
    __random_set_state(source, list(numbers))
    spare.clear()
    if left is not None:
        spare.append(left)


def seed(a=None, version=2):
    _spare.clear()
    _seed(b"", a, version)


def random():
    return __random_random(b"")


def getrandbits(k, /):
    return __random_bits(b"", k)


def randbytes(n):
    return _randbytes(b"", n)


def randrange(start, stop=None, step=1):
    return _randrange(b"", start, stop, step)


def randint(a, b):
    return _randrange(b"", a, b + 1, 1)


def choice(seq):
    return _choice(b"", seq)


def choices(population, weights=None, *, cum_weights=None, k=1):
    return _choices(b"", population, weights, cum_weights, k)


def shuffle(x):
    _shuffle(b"", x)


def sample(population, k, *, counts=None):
    return _sample(b"", population, k, counts)


def uniform(a, b):
    return a + (b - a) * __random_random(b"")


def triangular(low=0.0, high=1.0, mode=None):
    return _triangular(b"", low, high, mode)


def gauss(mu=0.0, sigma=1.0):
    return _gauss(b"", _spare, mu, sigma)


def normalvariate(mu=0.0, sigma=1.0):
    return _normalvariate(b"", mu, sigma)


def lognormvariate(mu=0.0, sigma=1.0):
    return _exp(_normalvariate(b"", mu, sigma))


def expovariate(lambd=1.0):
    return _expovariate(b"", lambd)


def vonmisesvariate(mu, kappa):
    return _vonmisesvariate(b"", mu, kappa)


def gammavariate(alpha, beta):
    return _gammavariate(b"", alpha, beta)


def betavariate(alpha, beta):
    return _betavariate(b"", alpha, beta)


def paretovariate(alpha):
    return (1.0 - __random_random(b"")) ** (-1.0 / alpha)


def weibullvariate(alpha, beta):
    return alpha * (-_log(1.0 - __random_random(b""))) ** (1.0 / beta)


def binomialvariate(n=1, p=0.5):
    return _binomialvariate(b"", n, p)


def getstate():
    return _getstate(b"", _spare)


def setstate(state):
    _setstate(b"", _spare, state)


class Random:
    def __init__(self, x=None):
        self._source = self._new_source()
        self._spare: list[float] = []
        self.seed(x)

    def _new_source(self):
        return __random_new()

    def seed(self, a=None, version=2):
        self._spare.clear()
        _seed(self._source, a, version)

    def random(self):
        return __random_random(self._source)

    def getrandbits(self, k, /):
        return __random_bits(self._source, k)

    def randbytes(self, n):
        return _randbytes(self._source, n)

    def randrange(self, start, stop=None, step=1):
        return _randrange(self._source, start, stop, step)

    def randint(self, a, b):
        return _randrange(self._source, a, b + 1, 1)

    def choice(self, seq):
        return _choice(self._source, seq)

    def choices(self, population, weights=None, *, cum_weights=None, k=1):
        return _choices(self._source, population, weights, cum_weights, k)

    def shuffle(self, x):
        _shuffle(self._source, x)

    def sample(self, population, k, *, counts=None):
        return _sample(self._source, population, k, counts)

    def uniform(self, a, b):
        return a + (b - a) * __random_random(self._source)

    def triangular(self, low=0.0, high=1.0, mode=None):
        return _triangular(self._source, low, high, mode)

    def gauss(self, mu=0.0, sigma=1.0):
        return _gauss(self._source, self._spare, mu, sigma)

    def normalvariate(self, mu=0.0, sigma=1.0):
        return _normalvariate(self._source, mu, sigma)

    def lognormvariate(self, mu=0.0, sigma=1.0):
        return _exp(_normalvariate(self._source, mu, sigma))

    def expovariate(self, lambd=1.0):
        return _expovariate(self._source, lambd)

    def vonmisesvariate(self, mu, kappa):
        return _vonmisesvariate(self._source, mu, kappa)

    def gammavariate(self, alpha, beta):
        return _gammavariate(self._source, alpha, beta)

    def betavariate(self, alpha, beta):
        return _betavariate(self._source, alpha, beta)

    def paretovariate(self, alpha):
        return (1.0 - __random_random(self._source)) ** (-1.0 / alpha)

    def weibullvariate(self, alpha, beta):
        return alpha * (-_log(1.0 - __random_random(self._source))) ** (1.0 / beta)

    def binomialvariate(self, n=1, p=0.5):
        return _binomialvariate(self._source, n, p)

    def getstate(self):
        return _getstate(self._source, self._spare)

    def setstate(self, state):
        _setstate(self._source, self._spare, state)


class SystemRandom(Random):
    def _new_source(self):
        return b"s"

    def seed(self, a=None, version=2):
        pass

    def getstate(self):
        raise NotImplementedError("System entropy source does not have state.")

    def setstate(self, state):
        raise NotImplementedError("System entropy source does not have state.")
