# class based protocols, inheritance, mixed results
import asyncio
import random
from dataclasses import dataclass, field


@dataclass
class Job:
    id: int
    payload: str
    tries: int = 0
    log: list[str] = field(default_factory=list)


class Base:
    async def setup(self):
        return "base"

    async def run(self):
        print("run", await self.setup())


class Child(Base):
    async def setup(self):
        return "child+" + await super().setup()


class Cursor:
    def __init__(self, rows):
        self.rows = rows
        self.pos = 0

    def __aiter__(self):
        return self

    async def __anext__(self):
        if self.pos >= len(self.rows):
            raise StopAsyncIteration
        row = self.rows[self.pos]
        self.pos += 1
        await asyncio.sleep(0)
        return row


class Db:
    def __init__(self):
        self.open = False

    async def __aenter__(self):
        self.open = True
        return self

    async def __aexit__(self, *exc):
        self.open = False
        return False

    def query(self, n):
        return Cursor([(i, str(i)) for i in range(n)])


async def handle(job: Job) -> Job:
    while True:
        job.tries += 1
        try:
            if job.tries < job.id:
                raise ConnectionError(f"try {job.tries}")
            return job
        except ConnectionError as e:
            job.log.append(str(e))
            await asyncio.sleep(0)


async def pipeline():
    source: asyncio.Queue[Job | None] = asyncio.Queue()
    sink: asyncio.Queue[Job] = asyncio.Queue()

    async def worker():
        while (job := await source.get()) is not None:
            await sink.put(await handle(job))
        await source.put(None)

    workers = [asyncio.create_task(worker()) for _ in range(2)]
    for i in range(4):
        await source.put(Job(i, "p" * i))
    await source.put(None)
    await asyncio.gather(*workers)
    out = []
    while not sink.empty():
        out.append(sink.get_nowait())
    for job in sorted(out, key=lambda j: j.id):
        print(job)


async def debounce(events):
    last = None
    async for e in events:
        if e != last:
            yield e
        last = e


async def letters(s):
    for c in s:
        yield c


def sync_helper(loop):
    return loop.create_task(Base().setup())


async def main():
    await Base().run()
    await Child().run()
    async with Db() as db:
        async for i, s in db.query(3):
            print(i, s, db.open)
        rows = [s async for _, s in db.query(2)]
    print(rows, db.open)
    await pipeline()
    print("".join([c async for c in debounce(letters("aabbbca"))]))
    print(await sync_helper(asyncio.get_event_loop()))
    user, items, flag = await asyncio.gather(Base().setup(), count(3), truth())
    print(user.upper(), sum(items), not flag)
    f = lambda: asyncio.sleep(0, "lam")
    print(await f())
    table = {"a": count, "b": count}
    for k, fn in table.items():
        print(k, await fn(2))
    results = []

    def on_done(t):
        results.append(t.result())

    t = asyncio.create_task(count(1))
    t.add_done_callback(on_done)
    await t
    await asyncio.sleep(0)
    print(results)
    h = asyncio.get_running_loop().call_later(5, print, "never")
    h.cancel()
    print(h.cancelled())


async def count(n):
    return list(range(n))


async def truth():
    return True


asyncio.run(main())
