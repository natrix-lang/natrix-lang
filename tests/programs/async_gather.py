import asyncio


async def f(x, d=0.0):
    await asyncio.sleep(d)
    return x


async def bad(m):
    await asyncio.sleep(0)
    raise ValueError(m)


async def main():
    print(await asyncio.sleep(0, "value"))
    a, b = await asyncio.gather(f(1), f("x"))
    print(a + 1, b + "y")
    print(await asyncio.gather(f(1), f("x"), f(2.5)))
    print(await asyncio.gather(f(1), bad("no"), return_exceptions=True))
    try:
        await asyncio.gather(f(1), bad("no"))
    except ValueError as e:
        print("error", e)
    t = asyncio.create_task(f(3, 10))
    await asyncio.sleep(0)
    print(t.cancel(), t.cancelled(), t.done())
    try:
        await t
    except asyncio.CancelledError:
        print("cancelled", t.cancelled(), t.done())
    try:
        await asyncio.wait_for(f(1, 5), 0.01)
    except asyncio.TimeoutError:
        print("timeout")
    except TimeoutError:
        print("other timeout")
    print(await asyncio.wait_for(f(7), 1))
    print(await asyncio.wait_for(f("s"), None))
    try:
        async with asyncio.timeout(0.01) as cm:
            await asyncio.sleep(3)
    except TimeoutError:
        print("timeout 2", cm.expired())
    t = asyncio.create_task(f(4), name="nice")
    print(t.get_name())
    done, pending = await asyncio.wait([t, asyncio.create_task(f(5, 3))], return_when=asyncio.FIRST_COMPLETED)
    print(len(done), len(pending), [x.result() for x in done])
    for p in pending:
        p.cancel()


asyncio.run(main())
