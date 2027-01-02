"""The search for objects that refer to each other in a circle.

Numbers of collections and thresholds are kept, but change nothing: a search runs by itself
when there are many more objects than after the last one.
"""

DEBUG_STATS = 1
DEBUG_COLLECTABLE = 2
DEBUG_UNCOLLECTABLE = 4
DEBUG_SAVEALL = 32
DEBUG_LEAK = 38

_thresholds = [2000, 10, 10]
_flags = [0]


def collect(generation=2):
    if generation < 0 or generation > 2:
        raise ValueError("invalid generation")
    return __gc_collect()


def enable():
    __gc_enable(True)


def disable():
    __gc_enable(False)


def isenabled():
    return __gc_is_enabled()


def get_count():
    return (__gc_count(), 0, 0)


def get_threshold():
    return (_thresholds[0], _thresholds[1], _thresholds[2])


def set_threshold(threshold0, threshold1=10, threshold2=10):
    _thresholds[0] = threshold0
    _thresholds[1] = threshold1
    _thresholds[2] = threshold2
    if threshold0 == 0:
        __gc_enable(False)


def set_debug(flags):
    _flags[0] = flags


def get_debug():
    return _flags[0]


def freeze():
    pass


def unfreeze():
    pass


def get_freeze_count():
    return 0
