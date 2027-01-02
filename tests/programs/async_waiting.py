import asyncio
import time


async def val(x, d=0.0):
    await asyncio.sleep(d)
    return x


async def boom():
    raise ValueError("boom")


async def gen_err():
    yield 1
    raise KeyError("g")


async def rate(items, limit):
    sem = asyncio.Semaphore(limit)
    running = 0
    top = 0

    async def one(i):
        nonlocal running, top
        async with sem:
            running += 1
            top = max(top, running)
            await asyncio.sleep(0.001)
            running -= 1
            return i * i

    out = await asyncio.gather(*(one(i) for i in items))
    return out, top


class Server:
    def __init__(self):
        self.stop = asyncio.Event()
        self.n = 0

    async def serve(self):
        while not self.stop.is_set():
            self.n += 1
            if self.n == 3:
                self.stop.set()
            await asyncio.sleep(0)
        return self.n


async def same_task():
    t = asyncio.create_task(val(5))
    return await asyncio.gather(t, t, val(6))


async def reader(q, out):
    try:
        while True:
            out.append(await q.get())
            q.task_done()
    except asyncio.CancelledError:
        out.append("bye")


async def main():
    print(await rate(range(6), 2))
    print(await Server().serve())
    print(await same_task())
    try:
        async for x in gen_err():
            print(x)
    except KeyError as e:
        print("err", e)
    q = asyncio.Queue()
    out = []
    r = asyncio.create_task(reader(q, out))
    for w in "ab":
        await q.put(w)
    await q.join()
    r.cancel()
    await r
    print(out, r.cancelled())
    t = asyncio.create_task(boom())
    await asyncio.wait([t])
    print(repr(t.exception()), t.done())
    try:
        t.result()
    except ValueError as e:
        print("again", e)
    try:
        await asyncio.wait([])
    except ValueError as e:
        print(e)
    try:
        other = val(1)
        asyncio.run(other)
    except RuntimeError as e:
        print(e)
        other.close()
    done, pending = await asyncio.wait([asyncio.create_task(val(1, 9)), asyncio.create_task(boom())], return_when=asyncio.FIRST_EXCEPTION)
    print(len(done), len(pending))
    res = await asyncio.gather(val(1), val(None), val(3))
    print(res)
    res = await asyncio.gather(*(val(i) for i in range(3)), return_exceptions=True)
    print(res)
    lock = asyncio.Lock()
    await lock.acquire()
    try:
        await asyncio.wait_for(lock.acquire(), 0.01)
    except TimeoutError:
        print("lock busy")
    lock.release()
    print(lock.locked())
    names = []
    for i in range(3):
        t = asyncio.create_task(val(i), name=f"job-{i}")
        names.append(t.get_name())
    print(names, asyncio.current_task() is None, t is t, t == t)
    cur = asyncio.current_task()
    assert cur is not None
    cur.set_name("main!")
    print(asyncio.current_task().get_name())
    started = time.monotonic()
    await asyncio.gather(*[asyncio.sleep(0.05) for _ in range(20)])
    print(time.monotonic() - started < 0.5)
    async with asyncio.TaskGroup() as tg:
        ts = [tg.create_task(val(i)) for i in range(3)]
    print([t.result() for t in ts])
    try:
        async with asyncio.timeout(0.01):
            async with asyncio.TaskGroup() as tg:
                tg.create_task(val(1, 5))
                tg.create_task(val(2, 5))
    except TimeoutError:
        print("group timed out")
    try:
        async with asyncio.TaskGroup() as tg:
            tg.create_task(boom())
            tg.create_task(gen_last())
    except ExceptionGroup as eg:
        print(eg.message, len(eg.exceptions), sorted(type(e).__name__ for e in eg.exceptions))
    c = asyncio.Condition()

    async def prod():
        await asyncio.sleep(0)
        async with c:
            c.notify(1)

    async with c:
        p = asyncio.create_task(prod())
        print(await c.wait())
    await p


async def gen_last():
    raise OSError("x")


asyncio.run(main())
if __name__ == "__main__":
    print(asyncio.run(val("done", 0.001)))
