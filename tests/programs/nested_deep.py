# Values that are nested very deep.

def test_deep_free():
    x = None
    for i in range(100000): x = [x]
    print(len(x)); x = None; print("ok")


test_deep_free()


def test_deep_print():
    x = None
    for i in range(100000): x = [x]
    try: print(len(repr(x)))
    except RecursionError as e: print("R", e)
    y = None
    for i in range(100000): y = [y]
    try: print(x == y)
    except RecursionError as e: print("R", e)


test_deep_print()


def test_deep_tuple():
    x = None
    for i in range(100000): x = (x, 1)
    print(len(x)); x = None; print("ok")


test_deep_tuple()


def test_deep_dict():
    x = {}
    for i in range(100000): x = {"a": x}
    print(len(x)); del x; print("ok")


test_deep_dict()
