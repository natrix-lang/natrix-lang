# More of the details
import asyncio


async def value(x):
    return x


async def agen():
    for i in range(3):
        yield i


class Chan:
    def __init__(self):
        self.items = [1, 2, 3]

    async def __aiter__(self):
        for x in self.items:
            await asyncio.sleep(0)
            yield x


class Res:
    async def __aenter__(self):
        return self

    async def __aexit__(self, t, v, tb):
        print("exit", t.__name__ if t else None)

    async def use(self, n):
        return n * 2


async def deep(n):
    async with Res() as r:
        async for i in agen():
            if i == n:
                return await r.use(i)
    return -1


async def sender():
    total = 0
    while True:
        x = yield total
        if x is None:
            break
        total += x


async def matrix():
    return [[await value(i * j) async for j in agen()] for i in range(3)]


async def main():
    async for c in Chan():
        print(c, end=" ")
    print()
    print(await deep(1), await deep(7))
    s = sender()
    await s.asend(None)
    print(await s.asend(5), await s.asend(6))
    await s.aclose()
    print(await matrix())
    print(sum([x async for x in agen()]))
    it = aiter(agen())
    while (v := await anext(it, None)) is not None:
        print("v", v)
    evens = (x async for x in agen() if x % 2 == 0)
    print([e async for e in evens])
    try:
        async for x in agen():
            if x == 1:
                raise LookupError(x)
    except LookupError as e:
        print("lookup", e)
    fast, slow = asyncio.create_task(asyncio.sleep(0.01, "f")), asyncio.create_task(asyncio.sleep(0.2, "s"))
    done, pending = await asyncio.wait({fast, slow}, return_when=asyncio.FIRST_COMPLETED)
    print(done.pop().result(), slow in pending, fast in pending)
    slow.cancel()
    r = await asyncio.gather(slow, value(1), return_exceptions=True)
    print(type(r[0]).__name__, r[1])
    try:
        await asyncio.gather(value(1), asyncio.wait_for(asyncio.sleep(9), 0.01))
    except asyncio.TimeoutError as e:
        print("timeout", repr(e))
    loop = asyncio.get_running_loop()
    t0 = loop.time()
    await asyncio.sleep(0.05)
    print(loop.time() - t0 >= 0.04)
    try:
        async with asyncio.timeout(None) as t:
            t.reschedule(loop.time() + 0.01)
            await asyncio.sleep(1)
    except TimeoutError:
        print("rescheduled", t.expired())
    try:
        async with asyncio.timeout(0.01):
            await asyncio.sleep(0)
            raise OSError("mine")
    except OSError as e:
        print(type(e).__name__, e)


asyncio.run(main())
coro = value(3)
print(asyncio.run(coro))


def numbers():
    yield 1
    yield 2


async def closing_inside():
    plain = numbers()
    print(next(plain))
    await asyncio.sleep(0)
    plain.close()
    print(list(plain))


asyncio.run(closing_inside())
