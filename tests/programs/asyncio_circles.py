# Circles that lead through tasks, coroutines and the variables that exceptions keep.
import asyncio
import gc
import weakref

gone = []


class Node:
    def __init__(self, name):
        self.name = name
        self.task = None
        self.links = []

    def __del__(self):
        gone.append(self.name)


async def work(node):
    await asyncio.sleep(0)
    return node


async def forever(node):
    try:
        await asyncio.Event().wait()
    finally:
        gone.append("ended " + node.name)


async def fails(node):
    node.links.append(node)
    await asyncio.sleep(0)
    raise ValueError(node.name)


async def result():
    # The object has the task, and the task has the object as its result.
    node = Node("result")
    node.task = asyncio.create_task(work(node))
    await node.task


async def late():
    node = Node("late")
    try:
        async with asyncio.timeout(0.001):
            await asyncio.Event().wait()
    except TimeoutError as e:
        print(type(e).__name__, type(e.__cause__).__name__)


async def failed():
    node = Node("failed")
    task = asyncio.create_task(fails(node))
    for outcome in await asyncio.gather(task, return_exceptions=True):
        print(repr(outcome))


async def cancelled():
    node = Node("cancelled")
    task = asyncio.create_task(forever(node))
    await asyncio.sleep(0)
    task.cancel()
    try:
        await task
    except asyncio.CancelledError:
        print("cancelled", task.cancelled())


async def main():
    for function in (result, late, failed, cancelled):
        await function()
    kept = Node("kept")
    kept.task = asyncio.create_task(work(kept))
    ref = weakref.ref(kept)
    await kept.task
    gc.collect()
    print(ref() is kept, "kept" in gone)
    try:
        await Node("empty").task
    except TypeError as e:
        print(e)


asyncio.run(main())
gc.collect()
# When exactly each one ends is up to the search.
print(sorted(gone))
