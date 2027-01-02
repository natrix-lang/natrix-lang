import base64
import io
from datetime import datetime, timedelta, timezone
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

# Europe/Berlin from the public tz database, as not every system has the files
DATA = base64.b64decode(
    "VFppZjIAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAQAAAAEAAAAAAAAAVFppZjIAAAAAAAAAAAAAAAAAAAAAAAAA"
    "AAAAAAAAAAAAAAA8AAAABAAAABL/////b6Jh+P////+bDBdg/////5vV2vD/////nNmukP////+dpLWQ/////565kJD/////n4SX"
    "kP/////ICXGQ/////8znSxD/////zakXkP/////OokMQ/////8+SNBD/////0IIlEP/////RchYQ/////9G2lgD/////0li+gP//"
    "///SoU8Q/////9NjG5D/////1EsjkP/////VOdEg/////9Vn55D/////1ahzAP/////WKbQQ/////9csGhD/////2AmWEP/////Z"
    "AsGQ/////9npeBAAAAAAE01EEAAAAAAUM/qQAAAAABUj65AAAAAAFhPckAAAAAAXA82QAAAAABfzvpAAAAAAGOOvkAAAAAAZ06CQ"
    "AAAAABrDkZAAAAAAG7y9EAAAAAAcrK4QAAAAAB2cnxAAAAAAHoyQEAAAAAAffIEQAAAAACBschAAAAAAIVxjEAAAAAAiTFQQAAAA"
    "ACM8RRAAAAAAJCw2EAAAAAAlHCcQAAAAACYMGBAAAAAAJwVDkAAAAAAn9TSQAAAAACjlJZAAAAAAKdUWkAAAAAAqxQeQAAAAACu0"
    "+JAAAAAALKTpkAAAAAAtlNqQAAAAAC6Ey5AAAAAAL3S8kAAAAAAwZK2QAAAAADFd2RACAQIBAgECAQIBAgECAQMBAgECAQMBAgEC"
    "AQIBAgECAQIBAgECAQIBAgECAQIBAgECAQIBAgECAQIBAgEAAAyIAAAAABwgAQQAAA4QAAkAACowAQ1MTVQAQ0VTVABDRVQAQ0VN"
    "VAAKQ0VULTFDRVNULE0zLjUuMCxNMTAuNS4wLzMK"
)
UTC = timezone.utc
b = ZoneInfo.from_file(io.BytesIO(DATA), key="Europe/Berlin")
for year in (1850, 1910, 1943, 1947, 1980, 2024, 2037, 2050, 2099):
    total = 0
    last = None
    for i in range(0, 366 * 24):
        local = (datetime(year, 1, 1, 0, 30, tzinfo=UTC) + timedelta(hours=i)).astimezone(b)
        if local.utcoffset() != last:
            last = local.utcoffset()
            print(local, local.fold, local.tzname(), local.dst())
        wall = datetime(year, 1, 1, tzinfo=b) + timedelta(hours=i)
        total += int(wall.utcoffset().total_seconds()) * 3 + int(wall.replace(fold=1).utcoffset().total_seconds())
    print(year, total)
d = datetime(2024, 10, 27, 2, 30, tzinfo=b)
print(d, d.replace(fold=1), repr(d.replace(fold=1)), d.tzname(), d.dst(), d.timestamp(), d.replace(fold=1).timestamp())
print(d + timedelta(hours=1), (d + timedelta(hours=1)) - d, d == d.replace(fold=1), d.astimezone(UTC), d == d.astimezone(UTC))
for bad in ("No/Where", "../x"):
    try:
        ZoneInfo(bad)
    except (ZoneInfoNotFoundError, ValueError) as e:
        print(type(e).__name__, e)
