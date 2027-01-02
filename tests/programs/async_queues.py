import asyncio as aio
from asyncio import run, Queue


async def producer(q, n):
    for i in range(n):
        await q.put(i)
        print("put", i)
    await q.put(None)


async def consumer(q):
    while True:
        item = await q.get()
        q.task_done()
        if item is None:
            break
        print("got", item)


async def locked(lock, name):
    async with lock:
        print(name, "in")
        await aio.sleep(0)
        print(name, "out")


async def waiter(ev, n):
    await ev.wait()
    print("event", n)


async def limited(sem, n):
    async with sem:
        print("enter", n)
        for _ in range(3 * n):
            await aio.sleep(0)
        print("leave", n)


async def main():
    q = Queue(maxsize=2)
    await aio.gather(producer(q, 5), consumer(q))
    await q.join()
    lock = aio.Lock()
    await aio.gather(*(locked(lock, c) for c in "abc"))
    print(lock.locked())
    ev = aio.Event()
    ts = [aio.create_task(waiter(ev, i)) for i in range(3)]
    await aio.sleep(0)
    ev.set()
    await aio.gather(*ts)
    sem = aio.Semaphore(2)
    await aio.gather(*[limited(sem, i) for i in range(1, 5)])
    pq = aio.PriorityQueue()
    for x in (3, 1, 2):
        pq.put_nowait(x)
    print([pq.get_nowait() for _ in range(3)])
    try:
        pq.get_nowait()
    except aio.QueueEmpty:
        print("empty")
    cond = aio.Condition()
    items: list[int] = []

    async def take():
        async with cond:
            await cond.wait_for(lambda: len(items) > 0)
            print("took", items.pop())

    t = aio.create_task(take())
    await aio.sleep(0)
    async with cond:
        items.append(9)
        cond.notify_all()
    await t
    barrier = aio.Barrier(3)

    async def meet(n):
        place = await barrier.wait()
        return place

    print(sorted(await aio.gather(*[meet(i) for i in range(3)])))


run(main())
