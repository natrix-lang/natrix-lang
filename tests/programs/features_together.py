# What two batches changed at the same time: comparing in containers, None, cycles,
# __del__, nested types and the class that __exit__ gets.
import gc
import weakref


class Point:
    def __init__(self, x):
        self.x = x

    def __eq__(self, other):
        if other is None:
            return self.x == 0
        if not isinstance(other, Point):
            return NotImplemented
        return self.x == other.x

    def __hash__(self):
        return hash(self.x)


class Near(Point):
    def __eq__(self, other):
        if isinstance(other, int):
            return self.x == other
        if other is None:
            return False
        return isinstance(other, Point) and abs(self.x - other.x) < 2


class Plain:
    def __init__(self, x):
        self.x = x


class Never:
    def __eq__(self, other):
        return False


points = [Point(1), Point(2), None]
print(Point(2) in points, Point(3) in points, points.index(Point(2)), None in points, points.count(None))
print(Point(0) == None, None == Point(0), [Point(0)] == [None], [None] == [Point(0)], [Point(1)] == [None])
print(5 in [Near(5)], [Near(1)] == [Point(2)], [Point(1)] == [Near(2)], Near(1) in [Point(2)], {Point(1): "a"}[Point(1)])
never = Never()
print(never in [never], never == never, [never] == [never], never != never, [Plain(1)] == [Plain(1)])


class Node:
    gone = []

    def __init__(self, name):
        self.name = name
        self.links = []
        self.table = {}

    def __del__(self):
        Node.gone.append(self.name)


def circle(size):
    nodes = [Node(f"n{i}") for i in range(size)]
    for i, node in enumerate(nodes):
        node.links.append([nodes[(i + 1) % size]])
        node.table["next"] = (i, nodes[(i + 2) % size])
    return weakref.ref(nodes[0])


ref = circle(4)
gc.collect()
print(ref() is None, sorted(Node.gone))


def nest(depth):
    value = [Node("deep")]
    for i in range(depth):
        value = [value, i]
    return value


Node.gone.clear()
tree = nest(50)
print(len(Node.gone), len(tree))
del tree
gc.collect()
print(Node.gone)


class Guard:
    def __init__(self, *kinds):
        self.kinds = kinds
        self.node = Node("guard")

    def __enter__(self):
        return self.node

    def __exit__(self, kind, error, trace):
        return kind is not None and issubclass(kind, self.kinds)


def guarded():
    with Guard(KeyError, IndexError) as node:
        node.links.append([node])
        raise KeyError(node.name)


Node.gone.clear()
guarded()
gc.collect()
print(Node.gone)


def numbers():
    node = Node("generator")
    try:
        yield from (node.name, 1)
        yield [node.name, [2, [3]]]
    finally:
        print("closed")


Node.gone.clear()
it = numbers()
print(next(it))
del it
gc.collect()
print(Node.gone)
