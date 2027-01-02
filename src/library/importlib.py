# The compiler replaces `name = import_module("module")`, see `src/module_names.rs`.


def import_module(name, package=None):
    raise NotImplementedError("natrix needs 'name = import_module(\"module\")' with a constant, because it compiles the modules into the program")


def invalidate_caches():
    pass
