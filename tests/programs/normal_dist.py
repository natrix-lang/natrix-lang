from statistics import NormalDist


def near(values):
    # The last digits depend on the math library.
    return [f"{value:.10g}" for value in values]


n = NormalDist(100, 15)
print(n, n.mean, n.median, n.mode, n.stdev, n.variance, n.zscore(130))
print(near([n.pdf(90), n.cdf(120), n.inv_cdf(0.3), n.overlap(NormalDist(110, 12)), n.overlap(NormalDist(90, 15))]))
print(near(n.quantiles(5)), near(n.samples(3, seed=42)))
print(near([NormalDist().inv_cdf(p) for p in (1e-300, 1e-20, 0.001, 0.07, 0.5, 0.92, 0.99999999)]))
print(n + 5, n + NormalDist(1, 8), 3 * n, n / 2, -n, 10 - n, n - 1, n == NormalDist(100.0, 15.0), n == 3)
print(NormalDist.from_samples([1, 3, 5]))
for call in (lambda: n.inv_cdf(1), lambda: NormalDist(0, 0).pdf(1), lambda: NormalDist(0, -1).pdf(1)):
    try:
        call()
    except ValueError as e:
        print(type(e).__name__, e)
