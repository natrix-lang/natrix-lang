# One function for each feature. tests/performance.py runs this program with natrix, CPython and
# RustPython and compares the times. Every function returns a number that depends on its
# work, so the results can be compared too.
import asyncio
import hashlib
import itertools
import json
import math
import random
import re
import string
import struct
import time
from collections import Counter, UserDict, UserList, defaultdict, deque
from dataclasses import dataclass
from datetime import datetime, timedelta
from enum import Enum
from decimal import Decimal
from fractions import Fraction
from functools import lru_cache, singledispatch
from statistics import NormalDist

random.seed(1)
NUMBERS = [random.random() for _ in range(20000)]
SMALL = list(range(1000))
WORDS = ["a", "b", "c", "dd"] * 2500
KEYS = [str(i) for i in range(1000)]
BY_TEXT = {key: 1 for key in KEYS}
EVENS = set(range(0, 1000, 2))
THIRDS = set(range(0, 1500, 3))
TEXT = "hello world " * 100
ACCENTS = "héllo wörld " * 100
SENTENCE = " ".join(["word"] * 1000)
MATCHES = "foo12 bar345 baz " * 300
DIGITS = "a1b22c333" * 300
BYTES = bytes(range(256)) * 4
ADDRESS = re.compile(r"(\w+)@(\w+)\.com")
RECORDS = json.dumps([{"id": i, "name": "n" + str(i), "v": [i, 1.5, None]} for i in range(2000)])
LOADED = json.loads(RECORDS)


def add(a, b):
    return a + b


def count_arguments(*args, **kwargs):
    return len(args) + len(kwargs)


def counter():
    n = 0

    def step():
        nonlocal n
        n += 1
        return n

    return step


def numbers(n):
    for i in range(n):
        yield i


@lru_cache(maxsize=None)
def cached(x):
    return x


class Total:
    def __init__(self):
        self.value = 0

    def add(self, n):
        self.value += n


class Node:
    def __init__(self, value, following):
        self.value = value
        self.following = following


class Shape:
    pass


class Circle(Shape):
    pass


class Block:
    def __enter__(self):
        return self

    def __exit__(self, kind, error, trace):
        return False


@dataclass
class Point:
    x: int
    y: int


class Color(Enum):
    RED = 1
    BLUE = 2


async def later(i):
    await asyncio.sleep(0)
    return i


async def wait_for_all(n):
    total = 0
    for i in range(n):
        total += await later(i)
    return total


def float_arithmetic():
    x = 0.0
    for i in range(200000):
        x = x * 0.5 + i
    return int(x)


def int_arithmetic():
    x = 0
    for i in range(200000):
        x = (x * 3 + i) % 1000003
    return x


def big_integers():
    x = 1
    for i in range(1, 1500):
        x *= i
    return x % 1000003


def big_integer_powers():
    n = 0
    for i in range(20):
        n += 3 ** (8000 + i) % 1000003
    return n


def big_integer_to_text():
    x = 3 ** 8000
    n = 0
    for i in range(20):
        n += len(str(x + i))
    return n


def function_calls():
    x = 0
    for i in range(200000):
        x = add(x, i)
    return x


def star_arguments():
    x = 0
    for i in range(50000):
        x += count_arguments(i, 1, z=2)
    return x


def closures():
    step = counter()
    for i in range(150000):
        step()
    return step()


def method_calls():
    total = Total()
    for i in range(200000):
        total.add(i)
    return total.value


def objects():
    n = 0
    for i in range(80000):
        n += Point(i, 1).x
    return n


def linked_objects():
    n = 0
    for _ in range(50):
        node = None
        for i in range(1000):
            node = Node(i, node)
        n += node.value
    return n


def dataclass_equality():
    a, b = Point(1, 2), Point(1, 2)
    n = 0
    for i in range(50000):
        if a == b:
            n += 1
    return n


def isinstance_checks():
    shapes = [Shape(), Circle()] * 500
    n = 0
    for _ in range(100):
        for shape in shapes:
            if isinstance(shape, Circle):
                n += 1
    return n


def area_of(shape):
    match shape:
        case ["square", side]:
            return side * side
        case ["box", width, height] if width > 0:
            return width * height
        case {"radius": radius}:
            return radius * radius * 3
        case int(n) | [n]:
            return n
        case _:
            return 0


def match_statements():
    shapes = [["box", 2, 3], ["square", 4], ["line"]] * 300
    total = 0
    for _ in range(100):
        for shape in shapes:
            total += 1 if area_of(shape) else 0
        total += area_of({"radius": 2}) + area_of(5)
    return total


def with_blocks():
    block = Block()
    n = 0
    for i in range(80000):
        with block:
            n += 1
    return n


def list_append():
    items = []
    for i in range(200000):
        items.append(i)
    return len(items)


def list_index():
    n = 0
    for i in range(200000):
        n += SMALL[i % 1000]
    return n


def list_slices():
    n = 0
    for i in range(80000):
        n += len(SMALL[10:60])
    return n


def comprehensions():
    n = 0
    for i in range(200):
        n += len([j * 2 for j in range(1000)])
    return n


def sort_numbers():
    return int(sorted(NUMBERS)[100] * 1000000)


def sort_with_key():
    return int(sorted(NUMBERS, key=lambda x: -x)[100] * 1000000)


def sort_short_lists():
    n = 0
    for i in range(30000):
        n += sorted([3, 1, 2, 5, 4])[0]
    return n


def unpacking():
    a, b = 0, 1
    for i in range(300000):
        a, b = b, a + 1
    return a


def mixed_lists():
    items = [1, "a", 2.5, None] * 250
    n = 0
    for _ in range(100):
        for item in items:
            if isinstance(item, int):
                n += item
    return n


def dict_with_numbers():
    d = {}
    for i in range(100000):
        d[i] = i
    return len(d)


def dict_with_texts():
    n = 0
    for i in range(150000):
        n += BY_TEXT[KEYS[i % 1000]]
    return n


def dict_with_tuples():
    d = {}
    for i in range(50000):
        d[(i % 100, i % 7)] = i
    return len(d)


def set_operations():
    n = 0
    for i in range(200):
        n += len(EVENS & THIRDS | EVENS)
    return n


def sets_in_sets():
    groups = {frozenset([i, i + 1]) for i in range(100)}
    pair = {7, 8}
    n = 0
    for i in range(50000):
        if pair in groups:
            n += 1
    return n


def text_joining():
    s = ""
    for i in range(150000):
        s += "ab"
    return len(s)


def split_and_join():
    n = 0
    for i in range(300):
        n += len("-".join(SENTENCE.split()))
    return n


def text_index():
    n = 0
    for i in range(200000):
        if TEXT[i % 1100] == "o":
            n += 1
    return n


def text_index_with_accents():
    n = 0
    for i in range(200000):
        if ACCENTS[i % 1100] == "o":
            n += 1
    return n


def replace_find_upper():
    n = 0
    for i in range(3000):
        n += TEXT.replace("o", "0").upper().find("D")
    return n


def fstrings():
    n = 0
    for i in range(50000):
        n += len(f"{i}: {i * 0.5:.2f}")
    return n


def floats_to_text():
    n = 0
    for i in range(60000):
        n += len(str(i * 0.1))
    return n


def text_to_numbers():
    x = 0.0
    for i in range(80000):
        x += float("3.25") + int("42")
    return int(x)


def bytes_index():
    n = 0
    for i in range(200000):
        n += BYTES[i % 1024]
    return n


def bytes_slices():
    n = 0
    for i in range(50000):
        n += len(BYTES[i % 512:i % 512 + 100])
    return n


def generators():
    n = 0
    for i in numbers(200000):
        n += i
    return n


def generator_expressions():
    return sum(i * i for i in range(200000))


def map_and_filter():
    n = 0
    for i in range(100):
        n += sum(map(lambda x: x + 1, filter(lambda x: x % 2, SMALL)))
    return n


def itertools_product():
    n = 0
    for a, b in itertools.product(range(200), range(1000)):
        n += a ^ b
    return n


def itertools_permutations():
    n = 0
    for p in itertools.permutations(range(8)):
        n += p[0]
    return n


def exceptions():
    n = 0
    for i in range(50000):
        try:
            raise ValueError("x")
        except ValueError:
            n += 1
    return n


def try_without_error():
    n = 0
    for i in range(300000):
        try:
            n += i
        except ValueError:
            n = 0
    return n


def json_loads():
    return len(json.loads(RECORDS))


def json_dumps():
    return len(json.dumps(LOADED))


def json_hooks():
    found = json.loads(RECORDS, object_hook=lambda item: item["id"], parse_float=lambda text: len(text))
    return sum(found) + len(json.dumps([Decimal(i) for i in range(500)], default=str))


def user_containers():
    found = UserDict()
    items = UserList()
    for i in range(3000):
        found[i % 500] = found.get(i % 500, 0) + i
        items.append(i)
    return sum(found.values()) + len(items) + items[-1]


def string_formatter():
    formatter = string.Formatter()
    return sum([len(formatter.format("{0:>5} {name!r} {}".replace("{}", "{1}"), i, i * 2, name="x")) for i in range(1000)])


def normal_dist():
    shape = NormalDist(100, 15)
    return round(sum([shape.cdf(i) + shape.inv_cdf((i + 1) / 2002) for i in range(2000)]))


def blake2_hash():
    return sum([int(hashlib.blake2b(BYTES * 20).hexdigest()[:8], 16) for _ in range(10)])


def shake_hash():
    return sum([int(hashlib.shake_128(BYTES * 20).hexdigest(4), 16) for _ in range(10)])


def mixed_number_keys():
    counts = {Fraction(i): i for i in range(300)}
    return sum([counts.get(i, 0) for i in range(600)])


def json_reading():
    n = 0
    for _ in range(20):
        for record in LOADED:
            n += record["id"] + record["v"][0]
    return n


def regex_findall():
    n = 0
    for i in range(10):
        n += len(re.findall(r"[a-z]+\d+", MATCHES))
    return n


def regex_match():
    n = 0
    for i in range(30000):
        found = ADDRESS.match("user@example.com")
        if found:
            n += len(found.group(1))
    return n


def regex_sub():
    n = 0
    for i in range(20):
        n += len(re.sub(r"\d+", "#", DIGITS))
    return n


def counters():
    n = 0
    for i in range(10):
        n += Counter(WORDS)["a"]
    return n


def deques():
    q = deque()
    for i in range(150000):
        q.append(i)
        if len(q) > 10:
            q.popleft()
    return len(q)


def defaultdicts():
    d = defaultdict(int)
    for i in range(150000):
        d[i % 100] += 1
    return d[5]


def cache_hits():
    n = 0
    for i in range(150000):
        n += cached(i % 50)
    return n


def dates():
    day = datetime(2024, 1, 1)
    hour = timedelta(hours=1)
    for i in range(80000):
        day = day + hour
    return day.year


def date_texts():
    day = datetime(2024, 1, 1)
    n = 0
    for i in range(10000):
        n += len(day.strftime("%Y-%m-%d %H:%M"))
    return n


def enum_lookup():
    n = 0
    for i in range(50000):
        if Color(1 + i % 2) is Color.RED:
            n += 1
    return n


@singledispatch
def size(value):
    return 0


@size.register
def _(value: int):
    return 1


@size.register
def _(value: str):
    return len(value)


def single_dispatch():
    n = 0
    for i in range(50000):
        n += size(i) + size("ab") + size(None)
    return n


def struct_records():
    n = 0
    for i in range(5000):
        a, b, c = struct.unpack("<Ihd", struct.pack("<Ihd", i, 7, 0.5))
        n += a + b + int(c * 2)
    return n


def decimals():
    total = Decimal(0)
    for i in range(3000):
        total += Decimal(i) * Decimal("1.25")
    return int(total)


def files():
    n = 0
    with open("speed.tmp", "w") as f:
        for i in range(100000):
            f.write("line\n")
    with open("speed.tmp") as f:
        for line in f:
            n += len(line)
    return n


def random_numbers():
    random.seed(1)
    n = 0
    for i in range(50000):
        n += int(random.random() * 10) + random.randint(1, 9)
    return n


def math_functions():
    x = 0.0
    for i in range(150000):
        x += math.sin(i) + math.sqrt(i)
    return int(x)


def coroutines():
    return asyncio.run(wait_for_all(3000))


async def count_slowly(n):
    for i in range(n):
        yield i


async def add_slowly(n):
    return sum([i async for i in count_slowly(n) if i % 3])


def async_generators():
    return asyncio.run(add_slowly(30000))


async def put_numbers(queue, n):
    for i in range(n):
        await queue.put(i)
    await queue.put(-1)


async def through_queue(n):
    queue = asyncio.Queue(10)
    task = asyncio.create_task(put_numbers(queue, n))
    total = 0
    while (number := await queue.get()) >= 0:
        total += number
    await task
    return total


def async_queue():
    return asyncio.run(through_queue(10000))


async def add_locked(lock, semaphore, totals, n):
    for i in range(n):
        async with semaphore, lock:
            totals[0] += i
            await asyncio.sleep(0)


async def share_lock(n):
    lock = asyncio.Lock()
    semaphore = asyncio.Semaphore(3)
    totals = [0]
    async with asyncio.TaskGroup() as group:
        for i in range(10):
            group.create_task(add_locked(lock, semaphore, totals, n))
    return totals[0]


def async_locks():
    return asyncio.run(share_lock(200))


async def with_timeouts(n):
    total = 0
    for i in range(n):
        async with asyncio.timeout(100):
            total += await asyncio.wait_for(later(i), 50)
    return total


def async_timeouts():
    return asyncio.run(with_timeouts(2000))


class Setting:
    def __init__(self, name, value):
        self.name = name
        self.value = value


def asked_attributes():
    setting = Setting("width", 80)
    n = 0
    for i in range(50000):
        if hasattr(setting, "name") and callable(len):
            n += getattr(setting, "value", 0) + getattr(setting, "other", 1)
    return n


def attributes_of_objects():
    setting = Setting("width", 80)
    n = 0
    for i in range(20000):
        for name, value in vars(setting).items():
            n += len(name)
    return n


def types_of_values():
    n = 0
    for value in [1, "a", 2.5, None] * 10000:
        if type(value) is int:
            n += 1
        elif type(value) in (str, float):
            n += 2
    return n


def transposed():
    rows = [[i, i + 1, i + 2] for i in range(200)]
    n = 0
    for _ in range(200):
        for column in zip(*rows):
            n += column[0]
    return n


def called_until():
    values = list(range(50000))
    n = 0
    for value in iter(values.pop, 0):
        n += value
    return n


def largest_or_default():
    empty = [0][:0]
    n = 0
    for i in range(50000):
        n += max(empty, default=i)
    return n


def formats_at_run_time():
    setting = Setting("width", 80)
    template = "".join(["{0.name}", ": ", "{0.value:>5}"])
    n = 0
    for i in range(20000):
        n += len(template.format(setting))
    return n


def measure(name, function):
    best = 0.0
    for i in range(3):
        begin = time.perf_counter()
        result = function()
        took = time.perf_counter() - begin
        if i == 0 or took < best:
            best = took
    print(name, result, f"{best * 1000:.6f}", flush=True)


measure("float_arithmetic", float_arithmetic)
measure("int_arithmetic", int_arithmetic)
measure("big_integers", big_integers)
measure("big_integer_powers", big_integer_powers)
measure("big_integer_to_text", big_integer_to_text)
measure("function_calls", function_calls)
measure("star_arguments", star_arguments)
measure("closures", closures)
measure("method_calls", method_calls)
measure("objects", objects)
measure("linked_objects", linked_objects)
measure("dataclass_equality", dataclass_equality)
measure("isinstance_checks", isinstance_checks)
measure("match_statements", match_statements)
measure("with_blocks", with_blocks)
measure("list_append", list_append)
measure("list_index", list_index)
measure("list_slices", list_slices)
measure("comprehensions", comprehensions)
measure("sort_numbers", sort_numbers)
measure("sort_with_key", sort_with_key)
measure("sort_short_lists", sort_short_lists)
measure("unpacking", unpacking)
measure("mixed_lists", mixed_lists)
measure("dict_with_numbers", dict_with_numbers)
measure("dict_with_texts", dict_with_texts)
measure("dict_with_tuples", dict_with_tuples)
measure("set_operations", set_operations)
measure("sets_in_sets", sets_in_sets)
measure("text_joining", text_joining)
measure("split_and_join", split_and_join)
measure("text_index", text_index)
measure("text_index_with_accents", text_index_with_accents)
measure("replace_find_upper", replace_find_upper)
measure("fstrings", fstrings)
measure("floats_to_text", floats_to_text)
measure("text_to_numbers", text_to_numbers)
measure("bytes_index", bytes_index)
measure("bytes_slices", bytes_slices)
measure("generators", generators)
measure("generator_expressions", generator_expressions)
measure("map_and_filter", map_and_filter)
measure("itertools_product", itertools_product)
measure("itertools_permutations", itertools_permutations)
measure("exceptions", exceptions)
measure("try_without_error", try_without_error)
measure("json_loads", json_loads)
measure("json_dumps", json_dumps)
measure("json_hooks", json_hooks)
measure("user_containers", user_containers)
measure("string_formatter", string_formatter)
measure("normal_dist", normal_dist)
measure("blake2_hash", blake2_hash)
measure("shake_hash", shake_hash)
measure("mixed_number_keys", mixed_number_keys)
measure("json_reading", json_reading)
measure("regex_findall", regex_findall)
measure("regex_match", regex_match)
measure("regex_sub", regex_sub)
measure("counters", counters)
measure("deques", deques)
measure("defaultdicts", defaultdicts)
measure("cache_hits", cache_hits)
measure("dates", dates)
measure("date_texts", date_texts)
measure("enum_lookup", enum_lookup)
measure("files", files)
measure("single_dispatch", single_dispatch)
measure("struct_records", struct_records)
measure("decimals", decimals)
measure("random_numbers", random_numbers)
measure("math_functions", math_functions)
measure("coroutines", coroutines)
measure("async_generators", async_generators)
measure("async_queue", async_queue)
measure("async_locks", async_locks)
measure("async_timeouts", async_timeouts)
measure("asked_attributes", asked_attributes)
measure("attributes_of_objects", attributes_of_objects)
measure("types_of_values", types_of_values)
measure("transposed", transposed)
measure("called_until", called_until)
measure("largest_or_default", largest_or_default)
measure("formats_at_run_time", formats_at_run_time)
