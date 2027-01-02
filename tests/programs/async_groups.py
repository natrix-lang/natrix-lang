import asyncio


async def ok(n, d=0.0):
    try:
        await asyncio.sleep(d)
    except asyncio.CancelledError:
        print("cancel", n)
        raise
    return n


async def bad(n):
    await asyncio.sleep(0.001)
    raise ValueError(n)


async def main():
    async with asyncio.TaskGroup() as tg:
        a = tg.create_task(ok(1))
        b = tg.create_task(ok("z"))
    print(a.result(), b.result())
    try:
        async with asyncio.TaskGroup() as tg:
            tg.create_task(ok(2, 5))
            tg.create_task(bad("x"))
            await asyncio.sleep(10)
    except* ValueError as group:
        print(group, [str(e) for e in group.exceptions])
    for coro in asyncio.as_completed([ok(1, 0.15), ok(2, 0.01), ok(3, 0.08)]):
        print(await coro)
    t = asyncio.create_task(ok(8, 0.01))
    print(await asyncio.shield(t))
    t.add_done_callback(lambda t: print("callback", t.result()))
    await asyncio.sleep(0)
    loop = asyncio.get_running_loop()
    fut = loop.create_future()
    loop.call_later(0.001, fut.set_result, 42)
    print(await fut)
    print(len(asyncio.all_tasks()), asyncio.current_task().get_name())
    fut = loop.create_future()
    loop.call_soon(print, "soon", 1)
    await asyncio.sleep(0)


asyncio.run(main())
