import asyncio
import contextlib


@contextlib.asynccontextmanager
async def res(name):
    print("open", name)
    try:
        yield name.upper()
    finally:
        await asyncio.sleep(0)
        print("close", name)


async def gen():
    try:
        for i in range(10):
            yield i
    finally:
        print("gen closed")


async def main():
    async with res("db") as r:
        print(r)
    try:
        async with res("x") as r:
            raise KeyError("boom")
    except KeyError as e:
        print("key", e)
    async with contextlib.aclosing(gen()) as g:
        async for v in g:
            if v == 2:
                break
            print(v)
    with contextlib.suppress(ValueError):
        await asyncio.sleep(0)
        raise ValueError
    data = {k: v async for k, v in pairs()}
    print(data)
    agen = gen()
    print(await agen.asend(None))
    try:
        await agen.athrow(ValueError("t"))
    except ValueError as e:
        print("thrown", e)
    print([x async for x in agen])
    ws = [asyncio.create_task(asyncio.sleep(d, d)) for d in (0.2, 0.01)]
    done, pending = await asyncio.wait(ws, timeout=0.1)
    print([t.result() for t in done], len(pending))
    done, pending = await asyncio.wait(pending)
    print([t.result() for t in done], len(pending))
    async for t in asyncio.as_completed([asyncio.create_task(asyncio.sleep(d, d)) for d in (0.2, 0.01)]):
        print(await t)
    try:
        for c in asyncio.as_completed([asyncio.sleep(3)], timeout=0.01):
            await c
    except TimeoutError:
        print("as_completed timeout")


async def pairs():
    yield "a", 1
    yield "b", 2


asyncio.run(main())
