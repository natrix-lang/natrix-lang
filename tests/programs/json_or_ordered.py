import json
from collections import OrderedDict


# JSON values have texts as keys, but these get a number too. What loops over both must
# not mix them up.
def show(value):
    if isinstance(value, dict):
        for key, item in value.items():
            print("item", key, item, isinstance(key, str))
        for key in value.keys():
            print("key", key)
        for item in value.values():
            print("value", item)
        for key in value:
            print(key, value[key])
        print(list(value.items()), len(value.items()), len(value.keys()))
        print({key: show(item) for key, item in value.items()})
    return 1


ordered = json.loads('{"x": 1, "y": [{"z": null}]}', object_pairs_hook=OrderedDict)
if isinstance(ordered, OrderedDict):
    ordered[2] = 3
show(ordered)
show(json.loads('{"x": 1, "y": {"z": null}}'))
print(json.loads('{"x": [1, {"y": 2.5}]}', object_hook=lambda found: found)["x"][1]["y"])
