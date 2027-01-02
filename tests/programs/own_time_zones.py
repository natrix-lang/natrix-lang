from datetime import datetime, timedelta, timezone, tzinfo, time


class Summer(tzinfo):
    def utcoffset(self, dt):
        return timedelta(hours=1) + self.dst(dt)

    def dst(self, dt):
        if dt is not None and 4 <= dt.month <= 9:
            return timedelta(hours=1)
        return timedelta(0)

    def tzname(self, dt):
        return "SUMMER" if self.dst(dt) else "WINTER"


z = Summer()
a = datetime(2024, 1, 5, 12, tzinfo=z)
b = datetime(2024, 7, 5, 12, tzinfo=z)
print(a, b, b - a, a.tzname(), b.tzname(), b.dst(), b.timetuple().tm_isdst, time(1, tzinfo=z).tzname())
u = datetime(2024, 7, 5, 12, tzinfo=timezone.utc)
print(u.astimezone(z), a.astimezone(timezone.utc), b < u, a == datetime(2024, 1, 5, 11, tzinfo=timezone.utc))
print(isinstance(z, tzinfo), isinstance(timezone.utc, tzinfo), datetime(2024, 1, 1, fold=1), repr(datetime(2024, 1, 1, fold=1)), datetime(2024, 1, 1, fold=1).replace(year=2023).fold)
print({a: 1}[a.astimezone(timezone.utc)], repr(time(1, 2, fold=1)), datetime.combine(a.date(), time(1, fold=1)).fold)
try:
    tzinfo().utcoffset(None)
except NotImplementedError as e:
    print(e)
