items = [10, 20, 30, 40]
class Config: 
    def __init__(self): self.step = 1; self.data = [1, 2, 3]
config = Config()
class Cut:
    def __init__(self, n): self.n = n
    def __del__(self):
        global total
        items.append(self.n)
        config.data = [self.n] * 5
        config.step += 1
        total += 100
total = 0
def loop():
    global total
    c = Cut(0)
    for i in range(1, 6):
        c = Cut(i)
        for k in range(len(config.data)):
            total += config.data[k] * config.step
        print(i, total, len(items), items[-1], config.data)
loop()
print(total, items)
def grow():
    n = 0
    i = 0
    while i < len(items):
        n += items[i]
        if i < 5: Cut(i)
        i += 1
    return n
print(grow(), items)
def mid(a, b): return a + b
print(mid(Cut(7).n, config.data[0]), config.data)
s = "abc"
class Name:
    def __init__(self, n): self.n = n
    def __del__(self):
        global s
        s = s + self.n
def use():
    x = Name("x")
    return s
print(use(), s)
print(s + Name("q").n + s)
matrix = [[1, 2], [3, 4]]
class Wipe:
    def __init__(self): self.v = 1
    def __del__(self): matrix.clear()
def walk():
    row = matrix[0]
    for v in matrix[1]:
        print(v, Wipe().v, len(matrix), row)
walk()
