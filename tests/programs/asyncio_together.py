# asyncio, __del__, circles, comparing, nested types and __exit__ together
import asyncio
import gc
import weakref
from collections import UserDict, UserList
from decimal import Decimal
from fractions import Fraction

gone = []


class Node:
    def __init__(self, name):
        self.name = name
        self.links = []

    def __del__(self):
        gone.append(self.name)

    def __eq__(self, other):
        if isinstance(other, str):
            return self.name == other
        return isinstance(other, Node) and self.name == other.name

    def __hash__(self):
        return hash(self.name)


class Manager:
    def __init__(self, *kinds):
        self.kinds = kinds

    async def __aenter__(self):
        await asyncio.sleep(0)
        return Node("managed")

    async def __aexit__(self, kind, error, trace):
        return kind is not None and issubclass(kind, self.kinds)


async def rows(count):
    node = Node("rows")
    try:
        for i in range(count):
            yield node.name, [i, [i + 1]]
            await asyncio.sleep(0)
    finally:
        print("rows closed")


async def work(name, table):
    node = Node(name)
    node.links.append(node)
    table[Decimal(len(name))] = name
    await asyncio.sleep(0)
    async with Manager(KeyError, ValueError) as managed:
        managed.links.append([node])
        raise KeyError(name)
    return node == name, name in [node], len(table)


async def main():
    table = {1: "one", 2.5: "half"}
    results = await asyncio.gather(work("a", table), work("bc", table), work("def", table))
    print(results, table)
    print(table[Fraction(5, 2)], Decimal("2.5") in table, Fraction(7, 2) in table, 3 in table, -1 in {Decimal(-1): 1}, -2 in {Decimal(-1): 1})
    async for name, (i, rest) in rows(3):
        print(name, i, rest)
        if i == 1:
            break
    queue = asyncio.Queue()
    for i in range(3):
        queue.put_nowait(Node(f"q{i}"))
    first = queue.get_nowait()
    ref = weakref.ref(first)
    print(first == "q0", ref() is first)
    del first
    print(ref() is None)
    try:
        async with asyncio.timeout(0.01):
            await asyncio.Event().wait()
    except TimeoutError as e:
        print(type(e).__name__)


asyncio.run(main())
gc.collect()
print(sorted(gone))
print([Decimal(1), Fraction(1, 2)] == [1, 0.5], Decimal(2) in [1, 2.0], [1, 2].index(Decimal(2)), {1, 2} == {Decimal(1), Decimal(2)})
words = UserDict({"a": [1, [2, [3]]]})
items = UserList([Node("x"), Node("y")])
print(words["a"], items[0] == "x", Node("y") in items, [1, [2, [3]]] == words["a"])


def outer():
    def inner():
        node = Node("inner")
        try:
            yield node.name
            yield "never"
        finally:
            print("inner closed")
    it = inner()
    yield next(it)
    it.close()
    yield "done"


print(list(outer()))
gc.collect()
print(gone[-1])
