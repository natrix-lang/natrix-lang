# order of events and cancelling
import asyncio

log = []


async def child(name, n):
    try:
        for i in range(n):
            log.append(f"{name}{i}")
            await asyncio.sleep(0)
        return name
    except asyncio.CancelledError as e:
        log.append(f"{name} cancelled {e.args}")
        raise
    finally:
        log.append(f"{name} end")


async def parent():
    t = asyncio.create_task(child("in", 50))
    try:
        await t
    except asyncio.CancelledError:
        log.append(f"parent sees {t.cancelled()}")
        raise


async def stubborn():
    while True:
        try:
            await asyncio.sleep(10)
        except asyncio.CancelledError:
            log.append("ignored")
            return "survived"


async def nested_timeouts():
    try:
        async with asyncio.timeout(0.02):
            try:
                async with asyncio.timeout(5):
                    await asyncio.sleep(10)
            except TimeoutError:
                log.append("inner")
    except TimeoutError as e:
        log.append(f"outer {e!r} {type(e.__cause__).__name__}")


async def main():
    a = asyncio.create_task(child("a", 3))
    b = asyncio.create_task(child("b", 2))
    await a
    await b
    print(log); log.clear()
    p = asyncio.create_task(parent())
    for _ in range(3):
        await asyncio.sleep(0)
    p.cancel("why")
    print(p.cancelling())
    try:
        await p
    except asyncio.CancelledError as e:
        print("caught", e.args, p.cancelled())
    print(log); log.clear()
    s = asyncio.create_task(stubborn())
    await asyncio.sleep(0)
    s.cancel()
    print(await s, s.cancelled(), s.cancelling(), s.uncancel())
    print(log); log.clear()
    await nested_timeouts()
    print(log); log.clear()
    never = asyncio.create_task(child("never", 1))
    never.cancel()
    await asyncio.sleep(0)
    print(never.cancelled(), log)
    g = asyncio.gather(child("x", 5), child("y", 5))
    await asyncio.sleep(0)
    g.cancel()
    try:
        await g
    except asyncio.CancelledError:
        print("gather cancelled")
    print(log); log.clear()
    try:
        never.exception()
    except asyncio.CancelledError:
        print("exception raises")
    f = asyncio.get_running_loop().create_future()
    try:
        f.result()
    except asyncio.InvalidStateError as e:
        print(e)
    f.set_exception(KeyError("k"))
    try:
        await f
    except KeyError as e:
        print(repr(e), repr(f.exception()))
    try:
        f.set_result(1)
    except asyncio.InvalidStateError as e:
        print("invalid", e)
    inner = asyncio.create_task(child("s", 2))
    outer = asyncio.shield(inner)
    await asyncio.sleep(0)
    outer.cancel()
    try:
        await outer
    except asyncio.CancelledError:
        print("outer", inner.done())
    print(await inner)
    left = asyncio.create_task(child("left", 100))
    log.clear()
    await asyncio.sleep(0)


asyncio.run(main())
print(log)


async def leaves():
    raise SystemExit(3)


try:
    asyncio.run(leaves())
except SystemExit as e:
    print("exit", e.code)
try:
    asyncio.run(asyncio.wait_for(asyncio.sleep(1), 0))
except TimeoutError as e:
    print("t", e)


async def misc():
    try:
        async with asyncio.TaskGroup() as tg:
            tg.create_task(child("g1", 9))
            raise RuntimeError("body")
    except* RuntimeError as eg:
        print(eg.exceptions, log[-2:])
    for f in (asyncio.Lock().release, asyncio.BoundedSemaphore(1).release):
        try:
            f()
        except (RuntimeError, ValueError) as e:
            print(type(e).__name__, e)
    q = asyncio.Queue(1)
    q.put_nowait("a")
    try:
        q.put_nowait("b")
    except asyncio.QueueFull:
        print("full", q.qsize(), q.full(), q.maxsize)
    try:
        await asyncio.wait_for(q.put("c"), 0.01)
    except TimeoutError:
        print("put timed out", q.qsize())
    print(await q.get(), q.empty())
    q.shutdown()
    try:
        await q.get()
    except asyncio.QueueShutDown:
        print("shut")


asyncio.run(misc())
