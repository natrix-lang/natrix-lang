from collections import namedtuple
from math import erfc, exp, fabs, fsum, hypot, isqrt, log, sqrt, tau
from random import Random


class StatisticsError(ValueError):
    pass


LinearRegression = namedtuple("LinearRegression", ["slope", "intercept"])


def _is_finite(x):
    return x - x == 0


def _exact_sum(values):
    # The sum of integers and finite floats as a fraction, without any rounding. The
    # denominators of floats are powers of two.
    top = 0
    bottom = 1
    for value in values:
        n, d = value.as_integer_ratio()
        if d > bottom:
            top *= d // bottom
            bottom = d
        top += n * (bottom // d)
    return top, bottom


def _number(top, bottom, whole):
    # Of integers, the result is an integer if it is one.
    if whole and top % bottom == 0:
        return top // bottom
    return top / bottom


def _all_whole(values):
    return not any([isinstance(value, float) for value in values])


def _root(top, bottom):
    # The square root of a fraction, rounded once. The root of an integer with at least
    # 120 bits has more than a float can hold, and its last bit says if more follows.
    if top == 0:
        return 0.0
    shift = max((121 - top.bit_length() + bottom.bit_length()) // 2, 0)
    scaled = top << 2 * shift
    root = isqrt(scaled // bottom)
    if root * root * bottom != scaled:
        root |= 1
    return root / (1 << shift)


def _squares(values, center):
    # The sum of the squares of the distances from the center, as a fraction.
    if center is None:
        n = len(values)
        top, bottom = _exact_sum(values)
        squares = 0
        for value in values:
            a, b = value.as_integer_ratio()
            a *= bottom // b
            squares += a * a
        return n * squares - top * top, n * bottom * bottom
    return _exact_sum([(value - center) * (value - center) for value in values])


def mean(data):
    values = list(data)
    if not values:
        raise StatisticsError("mean requires at least one data point")
    if not all([_is_finite(value) for value in values]):
        return sum(values) / len(values)
    top, bottom = _exact_sum(values)
    return _number(top, bottom * len(values), _all_whole(values))


def fmean(data, weights=None):
    values = list(data)
    if weights is None:
        if not values:
            raise StatisticsError("fmean requires at least one data point")
        return fsum(values) / len(values)
    else:
        factors = list(weights)
        if len(factors) != len(values):
            raise StatisticsError("data and weights must be the same length")
        total = fsum(factors)
        if total == 0:
            raise StatisticsError("sum of weights must be non-zero")
        return _products(values, factors) / total


def geometric_mean(data):
    values = [float(value) for value in data]
    if not values:
        raise StatisticsError("Must have a non-empty dataset")
    for value in values:
        if value < 0.0:
            raise StatisticsError("No negative inputs allowed", value)
    if 0.0 in values:
        return 0.0
    return exp(fsum([log(value) for value in values]) / len(values))


def harmonic_mean(data, weights=None):
    values = list(data)
    if not values:
        raise StatisticsError("harmonic_mean requires at least one data point")
    for value in values:
        if value < 0:
            raise StatisticsError("harmonic mean does not support negative values")
    if weights is None:
        if len(values) == 1:
            return values[0]
        if any([value == 0 for value in values]):
            return 0
        top, bottom = _exact_sum([1 / value for value in values])
        return len(values) * bottom / top
    else:
        factors = list(weights)
        if len(factors) != len(values):
            raise StatisticsError("Number of weights does not match data size")
        if any([value == 0 for value in values]):
            return 0
        top, bottom = _exact_sum([factor / value if factor else 0.0 for factor, value in zip(factors, values)])
        if top <= 0:
            raise StatisticsError("Weighted sum must be positive")
        a, b = _exact_sum(factors)
        return a * bottom / (b * top)


def median(data):
    values = sorted(data)
    if not values:
        raise StatisticsError("no median for empty data")
    half = len(values) // 2
    if len(values) % 2 == 1:
        return values[half]
    return (values[half - 1] + values[half]) / 2


def median_low(data):
    values = sorted(data)
    if not values:
        raise StatisticsError("no median for empty data")
    return values[(len(values) - 1) // 2]


def median_high(data):
    values = sorted(data)
    if not values:
        raise StatisticsError("no median for empty data")
    return values[len(values) // 2]


def multimode(data):
    counts = {}
    for value in data:
        counts[value] = counts.get(value, 0) + 1
    most = max(counts.values()) if counts else 0
    return [value for value, count in counts.items() if count == most]


def mode(data):
    found = multimode(data)
    if not found:
        raise StatisticsError("no mode for empty data")
    return found[0]


def quantiles(data, *, n=4, method="exclusive"):
    if n < 1:
        raise StatisticsError("n must be at least 1")
    values = sorted(data)
    size = len(values)
    if size == 0:
        raise StatisticsError("must have at least one data point")
    if size == 1:
        return values * (n - 1)
    cuts = []
    if method == "inclusive":
        for i in range(1, n):
            at, rest = divmod(i * (size - 1), n)
            cuts.append((values[at] * (n - rest) + values[at + 1] * rest) / n)
    elif method == "exclusive":
        for i in range(1, n):
            at = min(max(i * (size + 1) // n, 1), size - 1)
            rest = i * (size + 1) - at * n
            cuts.append((values[at - 1] * (n - rest) + values[at] * rest) / n)
    else:
        raise ValueError(f"Unknown method: {method!r}")
    return cuts


def variance(data, xbar=None):
    values = list(data)
    if len(values) < 2:
        raise StatisticsError("variance requires at least two data points")
    top, bottom = _squares(values, xbar)
    return _number(top, bottom * (len(values) - 1), _all_whole(values) and not isinstance(xbar, float))


def pvariance(data, mu=None):
    values = list(data)
    if not values:
        raise StatisticsError("pvariance requires at least one data point")
    top, bottom = _squares(values, mu)
    return _number(top, bottom * len(values), _all_whole(values) and not isinstance(mu, float))


def stdev(data, xbar=None):
    values = list(data)
    if len(values) < 2:
        raise StatisticsError("stdev requires at least two data points")
    top, bottom = _squares(values, xbar)
    return _root(top, bottom * (len(values) - 1))


def pstdev(data, mu=None):
    values = list(data)
    if not values:
        raise StatisticsError("pstdev requires at least one data point")
    top, bottom = _squares(values, mu)
    return _root(top, bottom * len(values))


def _products(a, b):
    # The sum of the products, rounded once.
    top = 0
    bottom = 1
    for x, y in zip(a, b):
        n, d = x.as_integer_ratio()
        m, e = y.as_integer_ratio()
        d *= e
        if d > bottom:
            top *= d // bottom
            bottom = d
        top += n * m * (bottom // d)
    return top / bottom


def _distances(values):
    center = fsum(values) / len(values)
    return [value - center for value in values]


def _ranks(values):
    # From 1 on. Equal values share the middle of their ranks.
    order = sorted(range(len(values)), key=lambda i: values[i])
    ranks = [0.0] * len(values)
    start = 0
    while start < len(order):
        end = start
        while end < len(order) and values[order[end]] == values[order[start]]:
            end += 1
        for i in order[start:end]:
            ranks[i] = (start + end + 1) / 2
        start = end
    return ranks


def covariance(x, y, /):
    a = list(x)
    b = list(y)
    if len(a) != len(b):
        raise StatisticsError("covariance requires that both inputs have same number of data points")
    if len(a) < 2:
        raise StatisticsError("covariance requires at least two data points")
    return _products(_distances(a), _distances(b)) / (len(a) - 1)


def correlation(x, y, /, *, method="linear"):
    a = [float(value) for value in x]
    b = [float(value) for value in y]
    if len(a) != len(b):
        raise StatisticsError("correlation requires that both inputs have same number of data points")
    if len(a) < 2:
        raise StatisticsError("correlation requires at least two data points")
    if method not in ("linear", "ranked"):
        raise ValueError(f"Unknown method: {method!r}")
    if method == "ranked":
        a = _ranks(a)
        b = _ranks(b)
    a = _distances(a)
    b = _distances(b)
    n, d = _products(a, a).as_integer_ratio()
    m, e = _products(b, b).as_integer_ratio()
    if n * m == 0:
        raise StatisticsError("at least one of the inputs is constant")
    return _products(a, b) / _root(n * m, d * e)


def linear_regression(x, y, /, *, proportional=False):
    a = [float(value) for value in x]
    b = [float(value) for value in y]
    if len(a) != len(b):
        raise StatisticsError("linear regression requires that both inputs have same number of data points")
    if len(a) < 2:
        raise StatisticsError("linear regression requires at least two data points")
    left = a if proportional else _distances(a)
    right = b if proportional else _distances(b)
    squares = _products(left, left)
    if squares == 0.0:
        raise StatisticsError("x is constant")
    slope = _products(left, right) / squares
    return LinearRegression(slope, 0.0 if proportional else fsum(b) / len(b) - slope * (fsum(a) / len(a)))


def _ratio(x, top, bottom):
    # Two polynomials, divided; the highest powers come first.
    a = top[0]
    for factor in top[1:]:
        a = a * x + factor
    b = bottom[0]
    for factor in bottom[1:]:
        b = b * x + factor
    return a, b


def _normal_quantile(p, mu, sigma):
    # Algorithm AS 241 (PPND16) by Michael Wichura, Applied Statistics 37 (1988)
    q = p - 0.5
    if abs(q) <= 0.425:
        r = 0.180625 - q * q
        a, b = _ratio(r, (2.50908_09287_30122_6727e+3, 3.34305_75583_58812_8105e+4, 6.72657_70927_00870_0853e+4,
                          4.59219_53931_54987_1457e+4, 1.37316_93765_50946_1125e+4, 1.97159_09503_06551_4427e+3,
                          1.33141_66789_17843_7745e+2, 3.38713_28727_96366_6080e+0),
                      (5.22649_52788_52854_5610e+3, 2.87290_85735_72194_2674e+4, 3.93078_95800_09271_0610e+4,
                       2.12137_94301_58659_5867e+4, 5.39419_60214_24751_1077e+3, 6.87187_00749_20579_0830e+2,
                       4.23133_30701_60091_1252e+1, 1.0))
        return mu + a * q / b * sigma
    r = p if q <= 0.0 else 1.0 - p
    r = sqrt(-log(r))
    if r <= 5.0:
        a, b = _ratio(r - 1.6, (7.74545_01427_83414_07640e-4, 2.27238_44989_26918_45833e-2, 2.41780_72517_74506_11770e-1,
                                1.27045_82524_52368_38258e+0, 3.64784_83247_63204_60504e+0, 5.76949_72214_60691_40550e+0,
                                4.63033_78461_56545_29590e+0, 1.42343_71107_49683_57734e+0),
                      (1.05075_00716_44416_84324e-9, 5.47593_80849_95344_94600e-4, 1.51986_66563_61645_71966e-2,
                       1.48103_97642_74800_74590e-1, 6.89767_33498_51000_04550e-1, 1.67638_48301_83803_84940e+0,
                       2.05319_16266_37758_82187e+0, 1.0))
    else:
        a, b = _ratio(r - 5.0, (2.01033_43992_92288_13265e-7, 2.71155_55687_43487_57815e-5, 1.24266_09473_88078_43860e-3,
                                2.65321_89526_57612_30930e-2, 2.96560_57182_85048_91230e-1, 1.78482_65399_17291_33580e+0,
                                5.46378_49111_64114_36990e+0, 6.65790_46435_01103_77720e+0),
                      (2.04426_31033_89939_78564e-15, 1.42151_17583_16445_88870e-7, 1.84631_83175_10054_68180e-5,
                       7.86869_13114_56132_59100e-4, 1.48753_61290_85061_48525e-2, 1.36929_88092_27358_05310e-1,
                       5.99832_20655_58879_37690e-1, 1.0))
    x = a / b
    return mu + (-x if q < 0.0 else x) * sigma


class NormalDist:
    def __init__(self, mu=0.0, sigma=1.0):
        if sigma < 0.0:
            raise StatisticsError("sigma must be non-negative")
        self._mu = float(mu)
        self._sigma = float(sigma)

    @classmethod
    def from_samples(cls, data):
        values = list(data)
        if len(values) < 2:
            raise StatisticsError("stdev requires at least two data points")
        return cls(float(mean(values)), float(stdev(values)))

    def samples(self, n, *, seed=None):
        draw = Random(seed)
        return [_normal_quantile(draw.random(), self._mu, self._sigma) for _ in range(n)]

    def pdf(self, x):
        variance = self._sigma * self._sigma
        if not variance:
            raise StatisticsError("pdf() not defined when sigma is zero")
        distance = x - self._mu
        return exp(distance * distance / (-2.0 * variance)) / sqrt(tau * variance)

    def cdf(self, x):
        if not self._sigma:
            raise StatisticsError("cdf() not defined when sigma is zero")
        return 0.5 * erfc((self._mu - x) / (self._sigma * sqrt(2.0)))

    def inv_cdf(self, p):
        if p <= 0.0 or p >= 1.0:
            raise StatisticsError("p must be in the range 0.0 < p < 1.0")
        return _normal_quantile(p, self._mu, self._sigma)

    def quantiles(self, n=4):
        return [self.inv_cdf(i / n) for i in range(1, n)]

    def overlap(self, other):
        if not isinstance(other, NormalDist):
            raise TypeError("Expected another NormalDist instance")
        a, b = self, other
        if (b._sigma, b._mu) < (a._sigma, a._mu):
            a, b = b, a
        if not a.variance or not b.variance:
            raise StatisticsError("overlap() not defined when sigma is zero")
        wider = b.variance - a.variance
        distance = fabs(b._mu - a._mu)
        if not wider:
            return erfc(distance / (2.0 * a._sigma * sqrt(2.0)))
        # The densities are equal at two places.
        middle = a._mu * b.variance - b._mu * a.variance
        reach = a._sigma * b._sigma * sqrt(distance * distance + wider * log(b.variance / a.variance))
        x = (middle + reach) / wider
        y = (middle - reach) / wider
        return 1.0 - (fabs(b.cdf(x) - a.cdf(x)) + fabs(b.cdf(y) - a.cdf(y)))

    def zscore(self, x):
        if not self._sigma:
            raise StatisticsError("zscore() not defined when sigma is zero")
        return (x - self._mu) / self._sigma

    @property
    def mean(self):
        return self._mu

    @property
    def median(self):
        return self._mu

    @property
    def mode(self):
        return self._mu

    @property
    def stdev(self):
        return self._sigma

    @property
    def variance(self):
        return self._sigma * self._sigma

    def __add__(self, other):
        if isinstance(other, NormalDist):
            return NormalDist(self._mu + other._mu, hypot(self._sigma, other._sigma))
        return NormalDist(self._mu + other, self._sigma)

    def __sub__(self, other):
        if isinstance(other, NormalDist):
            return NormalDist(self._mu - other._mu, hypot(self._sigma, other._sigma))
        return NormalDist(self._mu - other, self._sigma)

    def __mul__(self, other):
        return NormalDist(self._mu * other, self._sigma * fabs(other))

    def __truediv__(self, other):
        return NormalDist(self._mu / other, self._sigma / fabs(other))

    def __pos__(self):
        return NormalDist(self._mu, self._sigma)

    def __neg__(self):
        return NormalDist(-self._mu, self._sigma)

    def __radd__(self, other):
        return self + other

    def __rsub__(self, other):
        return -(self - other)

    def __rmul__(self, other):
        return self * other

    def __eq__(self, other):
        if not isinstance(other, NormalDist):
            return NotImplemented
        return self._mu == other._mu and self._sigma == other._sigma

    def __hash__(self):
        return hash((self._mu, self._sigma))

    def __repr__(self):
        return f"{type(self).__name__}(mu={self._mu!r}, sigma={self._sigma!r})"
