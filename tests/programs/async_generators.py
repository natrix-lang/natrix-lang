import asyncio


async def numbers(n):
    for i in range(n):
        await asyncio.sleep(0)
        yield i
    print("end")


async def closing():
    try:
        yield 1
        yield 2
    finally:
        await asyncio.sleep(0)
        print("closed")


async def echo():
    got = None
    while True:
        got = yield got
        if got == "stop":
            return


class Count:
    def __init__(self, n):
        self.n = n

    def __aiter__(self):
        return self

    async def __anext__(self):
        if self.n == 0:
            raise StopAsyncIteration
        self.n -= 1
        return self.n


class Ctx:
    def __init__(self, name):
        self.name = name

    async def __aenter__(self):
        print("enter", self.name)
        return self.name

    async def __aexit__(self, kind, error, trace):
        await asyncio.sleep(0)
        print("exit", self.name, error)
        return isinstance(error, ValueError)


class Aw:
    def __init__(self, v):
        self.v = v

    def __await__(self):
        yield from asyncio.sleep(0).__await__()
        return self.v


async def main():
    async for x in numbers(3):
        print(x)
    else:
        print("else")
    print([x * 2 async for x in numbers(4) if x % 2])
    print({x async for x in Count(3)}, {x: x + 1 async for x in Count(2)})
    print([await asyncio.sleep(0, i) for i in range(3)])
    async for x in Count(2):
        print(x)
    async with Ctx("a") as a, Ctx("b") as b:
        print(a, b)
        raise ValueError("inside")
    print("after")
    g = closing()
    print(await g.__anext__())
    await g.aclose()
    e = echo()
    print(await anext(e), await e.asend("hi"), await anext(e))
    try:
        await e.asend("stop")
    except StopAsyncIteration:
        print("stopped")
    print(await anext(e, "default"))
    async for x in closing():
        break
    await asyncio.sleep(0)
    await asyncio.sleep(0)
    gen = (x + 1 async for x in numbers(2))
    async for x in gen:
        print("gen", x)
    print(await Aw(5))


asyncio.run(main())
