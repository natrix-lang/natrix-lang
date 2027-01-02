# Coroutines, tasks and the event loop.
import asyncio


async def work(name, seconds):
    print("start", name)
    await asyncio.sleep(seconds)
    print("end", name)
    return name * 2


async def add(a, b):
    return a + b


async def chain(n):
    if n == 0:
        await asyncio.sleep(0)
        return "end"
    return "c" + await chain(n - 1)


async def failing(message):
    await asyncio.sleep(0)
    raise ValueError(message)


async def step(name, log):
    for i in range(3):
        log.append(name + str(i))
        await asyncio.sleep(0)


class Account:
    def __init__(self):
        self.balance = 0

    async def deposit(self, amount):
        balance = self.balance
        await asyncio.sleep(0)
        self.balance = balance + amount


async def cleanup(log):
    try:
        await asyncio.sleep(100)
    finally:
        log.append("cleaned")


async def main():
    print(await add(1, 2), await add("x", "y"), (await add(1.5, 2)) * 2)
    print(await work("w", 0.001))
    print(await asyncio.gather(work("a", 0.06), work("b", 0.02), work("c", 0.04)))
    print(await chain(5))

    task = asyncio.create_task(work("task", 0))
    print("created", task.done())
    print(await task, task.done(), task.result(), await task)

    log: list[str] = []
    await asyncio.gather(step("a", log), step("b", log), step("c", log))
    print(log)

    print(await asyncio.gather(*[add(i, i) for i in range(5)]))
    print([await add(i, 1) for i in range(3)])
    tasks = [asyncio.create_task(add(i, i * i)) for i in range(4)]
    print([await t for t in tasks])

    try:
        await failing("direct")
    except ValueError as e:
        print("caught", e)
    try:
        await add(3, await failing_number())
    except ValueError as e:
        print("caught", e)
    bad = asyncio.create_task(failing("in a task"))
    try:
        await bad
    except ValueError as e:
        print("caught", e)

    account = Account()
    await asyncio.gather(account.deposit(5), account.deposit(7))
    print(account.balance)
    await account.deposit(1)
    print(account.balance)
    coroutine = add(2, 3)
    print(await coroutine)
    try:
        print(await coroutine)
    except RuntimeError as e:
        print(e)
    left = asyncio.create_task(cleanup(events))
    await asyncio.sleep(0)
    return "done"


async def failing_number():
    await failing("nested")
    return 1


async def producer(queue):
    for i in range(3):
        queue.append("item" + str(i))
        await asyncio.sleep(0)
    queue.append("stop")


async def consumer(queue):
    seen = []
    while True:
        while not queue:
            await asyncio.sleep(0)
        item = queue.pop(0)
        if item == "stop":
            return seen
        seen.append(item)


async def pipe():
    queue: list[str] = []
    task = asyncio.create_task(producer(queue))
    result = await consumer(queue)
    await task
    return result


events: list[str] = []
print(asyncio.run(main()))
print(events)
print(asyncio.run(pipe()))


async def broken():
    await failing("out of run")


try:
    asyncio.run(broken())
except ValueError as e:
    print("run raised", e)


async def forever():
    while True:
        await asyncio.sleep(0)


async def starts():
    asyncio.create_task(forever())
    await asyncio.sleep(0.001)
    print("leaving")


asyncio.run(starts())
