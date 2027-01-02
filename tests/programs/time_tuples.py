import time
from datetime import date, datetime, timedelta, timezone

print(date(2024, 3, 1).timetuple())
d = datetime(2024, 12, 31, 23, 59, 58)
t = d.timetuple()
print(t, t.tm_yday, t[0], tuple(t))
print(datetime(2024, 1, 1, 1, tzinfo=timezone(timedelta(hours=5, minutes=30))).utctimetuple())
print(time.strftime("%Y/%m/%d", d.timetuple()), d.utctimetuple().tm_isdst)
