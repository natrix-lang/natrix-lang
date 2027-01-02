# types and values of futures, loops and callbacks
import asyncio
from asyncio import CancelledError, Queue, create_task, gather
from typing import AsyncIterator, AsyncGenerator, Awaitable, Coroutine


class Pool:
    def __init__(self, size: int) -> None:
        self.queue: asyncio.Queue[int] = asyncio.Queue()
        self.lock = asyncio.Lock()
        self.tasks: list[asyncio.Task[None]] = []
        self.results: dict[int, str] = {}
        self.size = size

    async def worker(self, number: int) -> None:
        while True:
            item = await self.queue.get()
            try:
                async with self.lock:
                    self.results[item] = f"w{item * 2}"
            finally:
                self.queue.task_done()

    async def __aenter__(self) -> "Pool":
        self.tasks = [asyncio.create_task(self.worker(i)) for i in range(self.size)]
        return self

    async def __aexit__(self, *args) -> None:
        await self.queue.join()
        for t in self.tasks:
            t.cancel()
        await asyncio.gather(*self.tasks, return_exceptions=True)


async def ticker(n: int) -> AsyncIterator[str]:
    for i in range(n):
        yield f"tick {i}"
        await asyncio.sleep(0)


async def total(gen: AsyncGenerator[int, None]) -> int:
    s = 0
    async for x in gen:
        s += x
    return s


async def count() -> AsyncGenerator[int, None]:
    yield 1
    yield 2


async def retry(make, times: int):
    for i in range(times):
        try:
            return await make()
        except ValueError:
            print("retry", i)
    raise RuntimeError("gave up")


calls = 0


async def flaky() -> int:
    global calls
    calls += 1
    await asyncio.sleep(0)
    if calls < 3:
        raise ValueError
    return calls


async def wait_all(aws: list[Awaitable[int]]) -> list[int]:
    return [await a for a in aws]


async def main() -> None:
    async with Pool(3) as pool:
        for i in range(5):
            pool.queue.put_nowait(i)
    print(pool.results)
    async for t in ticker(2):
        print(t)
    print(await total(count()))
    print(await retry(flaky, 5))
    results = await gather(*[flaky() for _ in range(2)], return_exceptions=True)
    for r in results:
        if isinstance(r, Exception):
            print("bad")
        else:
            print(r + 1)
    d = {name: create_task(asyncio.sleep(0, name + "!")) for name in ("x", "y")}
    for name, task in d.items():
        print(name, await task)
    q = Queue()
    await q.put((1, "a"))
    n, s = await q.get()
    print(n + 1, s)
    sem = asyncio.Semaphore(1)
    print(sem.locked())
    async with sem:
        print(sem.locked())
    seen = set()
    t = create_task(asyncio.sleep(0))
    seen.add(t)
    t.add_done_callback(seen.discard)
    await t
    await asyncio.sleep(0)
    print(len(seen))
    x, y, z = await gather(asyncio.sleep(0, 1), asyncio.sleep(0, "two"), asyncio.sleep(0, [3.0]))
    print(x, y, z)
    first = asyncio.ensure_future(flaky())
    print(await asyncio.wait_for(first, timeout=2))
    e = await gather(asyncio.sleep(0), flaky())
    print(e)
    print(await gather())


asyncio.run(main())
