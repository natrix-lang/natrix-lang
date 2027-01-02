from _io import TextIOWrapper
from os import path
from os.path import _WINDOWS

if _WINDOWS:
    name = "nt"
    sep = "\\"
    linesep = "\r\n"
    pathsep = ";"
    devnull = "nul"
    defpath = ".;C:\\bin"
    altsep: str | None = "/"
else:
    name = "posix"
    sep = "/"
    linesep = "\n"
    pathsep = ":"
    devnull = "/dev/null"
    defpath = "/bin:/usr/bin"
    altsep: str | None = None
curdir = "."
pardir = ".."
extsep = "."
SEEK_SET = 0
SEEK_CUR = 1
SEEK_END = 2
F_OK = 0
X_OK = 1
W_OK = 2
R_OK = 4
error = OSError


# The environment of the process
class _Environ:
    def __getitem__(self, key):
        if not __os_has_variable(key):
            raise KeyError(key)
        return __os_variable(key)

    def __setitem__(self, key, value):
        _text(key)
        _text(value)
        __os_set_variable(key, value)

    def __delitem__(self, key):
        if not __os_has_variable(key):
            raise KeyError(key)
        __os_remove_variable(key)

    def __contains__(self, key):
        return isinstance(key, str) and __os_has_variable(key)

    def __len__(self):
        return len(self.keys())

    def __iter__(self):
        return iter(self.keys())

    def copy(self):
        parts = __os_variables()
        # Windows shows the names in capitals, and has hidden ones with "=" at the start.
        return {parts[i].upper() if _WINDOWS else parts[i]: parts[i + 1] for i in range(0, len(parts), 2)
                if parts[i][:1] != "="}

    def keys(self):
        return list(self.copy())

    def values(self):
        return list(self.copy().values())

    def items(self):
        return list(self.copy().items())

    def get(self, key, default=None):
        if __os_has_variable(key):
            return __os_variable(key)
        return default

    def setdefault(self, key, value):
        if key not in self:
            self[key] = value
        return self[key]

    def pop(self, key, *default):
        if __os_has_variable(key):
            found = __os_variable(key)
            __os_remove_variable(key)
            return found
        if default:
            return default[0]
        raise KeyError(key)

    def update(self, other=(), /, **more):
        if isinstance(other, (dict, _Environ)):
            for name, value in other.items():
                self[name] = value
        else:
            for name, value in other:
                self[name] = value
        for name, value in more.items():
            self[name] = value

    def clear(self):
        for name in self.keys():
            __os_remove_variable(name)

    def __or__(self, other):
        found = self.copy()
        found.update(other.items())
        return found

    def __eq__(self, other):
        return self.copy() == (other.copy() if isinstance(other, _Environ) else other)

    def __repr__(self):
        return f"environ({self.copy()!r})"


environ = _Environ()


def _text(value):
    if not isinstance(value, str):
        raise TypeError(f"str expected, not {type(value).__name__}")


def putenv(name, value, /):
    __os_set_variable(name, value)


def unsetenv(name, /):
    __os_remove_variable(name)


class stat_result:
    def __init__(self, numbers):
        self.st_mode, self.st_ino, self.st_dev, self.st_nlink, self.st_uid, self.st_gid, self.st_size = numbers[:7]
        self.st_atime_ns, self.st_mtime_ns, self.st_ctime_ns = numbers[7:]
        self.st_atime = self.st_atime_ns / 1000000000
        self.st_mtime = self.st_mtime_ns / 1000000000
        self.st_ctime = self.st_ctime_ns / 1000000000

    def _all(self):
        return (self.st_mode, self.st_ino, self.st_dev, self.st_nlink, self.st_uid, self.st_gid, self.st_size,
                self.st_atime_ns // 1000000000, self.st_mtime_ns // 1000000000, self.st_ctime_ns // 1000000000)

    def __iter__(self):
        return iter(self._all())

    def __len__(self):
        return 10

    def __getitem__(self, index):
        return self._all()[index]

    def __eq__(self, other):
        return self._all() == other._all()

    def __repr__(self):
        names = ("mode", "ino", "dev", "nlink", "uid", "gid", "size", "atime", "mtime", "ctime")
        return "os.stat_result(" + ", ".join([f"st_{name}={value}" for name, value in zip(names, self._all())]) + ")"


def stat(path, *, follow_symlinks=True):
    return stat_result(__os_stat(path, follow_symlinks))


def lstat(path):
    return stat_result(__os_stat(path, False))


def access(path, mode):
    return __os_access(path, mode)


def chmod(path, mode):
    __os_mode(path, mode)


def utime(path, times=None, *, ns=None):
    if times is not None:
        if ns is not None:
            raise ValueError("utime: you may specify either 'times' or 'ns' but not both")
        used, changed = times
        __os_times(path, int(used * 1000000000) if isinstance(used, int) else _nanoseconds(used),
                   int(changed * 1000000000) if isinstance(changed, int) else _nanoseconds(changed))
    elif ns is not None:
        first, second = ns
        __os_times(path, first, second)
    else:
        now = __time_time_ns()
        __os_times(path, now, now)


def _nanoseconds(seconds):
    whole = int(seconds // 1.0)
    return whole * 1000000000 + int((seconds - whole) * 1000000000.0)


def link(src, dst):
    __os_link(src, dst, 0)


def symlink(src, dst, target_is_directory=False):
    folder = target_is_directory or path.isdir(path.join(path.dirname(dst), src))
    __os_link(src, dst, 2 if folder else 1)


def readlink(path):
    return __os_read_link(path)


def truncate(path, length):
    with open(path, "r+b") as file:
        file.truncate(length)


def chdir(path):
    __os_enter(path)


def getpid():
    return __os_process()


def cpu_count():
    found = __os_processors()
    return found if found else None


process_cpu_count = cpu_count


def _exit(status):
    __os_end(status)


def abort():
    __os_end(3 if _WINDOWS else 134)


def urandom(size, /):
    if size < 0:
        raise ValueError("negative argument not allowed")
    return __os_random(size)


def strerror(code, /):
    return __os_error_text(code)


def isatty(fd, /):
    return __os_is_terminal(fd)


class terminal_size:
    def __init__(self, sizes):
        self.columns, self.lines = sizes

    def __iter__(self):
        return iter((self.columns, self.lines))

    def __len__(self):
        return 2

    def __getitem__(self, index):
        return (self.columns, self.lines)[index]

    def __eq__(self, other):
        columns, lines = other
        return self.columns == columns and self.lines == lines

    def __repr__(self):
        return f"os.terminal_size(columns={self.columns}, lines={self.lines})"


def get_terminal_size(fd=1, /):
    found = __os_terminal()
    if not found:
        if _WINDOWS:
            raise OSError("[WinError 6] The handle is invalid")
        raise OSError(25, "Inappropriate ioctl for device")
    return terminal_size((found >> 16, found & 65535))


def fsencode(filename):
    return __os_path(filename).encode()


def fsdecode(filename):
    if isinstance(filename, bytes):
        return filename.decode()
    return __os_path(filename)


def get_exec_path(env=None):
    found = environ.get("PATH") if env is None else env.get("PATH")
    return (defpath if found is None else found).split(pathsep)


class DirEntry:
    def __init__(self, folder, name):
        self.name = name
        self.path = path.join(folder, name)

    def is_dir(self, *, follow_symlinks=True):
        return __os_is(self.path, 2) and (follow_symlinks or not __os_is(self.path, 3))

    def is_file(self, *, follow_symlinks=True):
        return __os_is(self.path, 1) and (follow_symlinks or not __os_is(self.path, 3))

    def is_symlink(self):
        return __os_is(self.path, 3)

    def stat(self, *, follow_symlinks=True):
        return stat_result(__os_stat(self.path, follow_symlinks))

    def inode(self):
        return __os_stat(self.path, False)[1]

    def __fspath__(self):
        return self.path

    def __repr__(self):
        return f"<DirEntry {self.name!r}>"


class _Scan:
    def __init__(self, folder):
        self._folder = folder
        self._names = __os_list(folder)
        self._at = 0

    def __iter__(self):
        return self

    def __next__(self):
        if self._at >= len(self._names):
            raise StopIteration
        self._at += 1
        return DirEntry(self._folder, self._names[self._at - 1])

    def close(self):
        self._names = self._names[:0]

    def __enter__(self):
        return self

    def __exit__(self, kind, error, trace):
        self.close()


def scandir(path="."):
    return _Scan(__os_path(path))


def _status(code):
    # What system() and popen() return for an exit code
    if _WINDOWS:
        return code - 4294967296 if code >= 2147483648 else code
    return code << 8 if code >= 0 else -code


def system(command):
    none: list[str] = []
    return _status(__process_wait(__process_start(none, command, "", none, False, 0, 0, 0), -1.0))


class _Popen:
    def __init__(self, command, mode):
        none: list[str] = []
        reads = mode == "r"
        self._process = __process_start(none, command, "", none, False, 0 if reads else 1, 1 if reads else 0, 0)
        self._file = TextIOWrapper(__process_file(self._process, 1 if reads else 0, "utf-8", "strict"), "<pipe>", mode, "utf-8")

    def read(self, size=-1, /):
        return self._file.read(size)

    def readline(self):
        return self._file.readline()

    def readlines(self):
        return self._file.readlines()

    def write(self, text, /):
        return self._file.write(text)

    def flush(self):
        self._file.flush()

    def __iter__(self):
        return self

    def __next__(self):
        line = self._file.readline()
        if not line:
            raise StopIteration
        return line

    def close(self):
        self._file.close()
        code = _status(__process_wait(self._process, -1.0))
        return code if code else None

    def __enter__(self):
        return self

    def __exit__(self, kind, error, trace):
        self.close()


def popen(cmd, mode="r", buffering=-1):
    if mode not in ("r", "w"):
        raise ValueError(f"invalid mode {mode!r}")
    return _Popen(cmd, mode)


def removedirs(name):
    folder = __os_path(name)
    rmdir(folder)
    head, tail = path.split(folder)
    if not tail:
        head, tail = path.split(head)
    while head and tail:
        try:
            __os_change(head, 2)
        except OSError:
            break
        head, tail = path.split(head)


def renames(old, new):
    head, tail = path.split(new)
    if head and tail and not path.exists(head):
        makedirs(head)
    rename(old, new)
    head, tail = path.split(old)
    if head and tail:
        try:
            removedirs(head)
        except OSError:
            pass


def remove(path):
    __os_change(path, 0)


def unlink(path):
    __os_change(path, 0)


def mkdir(path):
    __os_change(path, 1)


def rmdir(path):
    __os_change(path, 2)


def fspath(path):
    return __os_path(path)


def makedirs(name, exist_ok=False):
    folder = __os_path(name)
    head = path.dirname(folder.rstrip("/\\") if _WINDOWS else folder.rstrip("/"))
    if head and not path.exists(head):
        makedirs(head, True)
    if not (exist_ok and path.isdir(folder)):
        __os_change(folder, 1)


def rename(src, dst):
    __os_rename(src, dst, False)


def replace(src, dst):
    __os_rename(src, dst, True)


def listdir(path="."):
    return __os_list(path)


def walk(top, topdown=True):
    folder = __os_path(top)
    try:
        names = __os_list(folder)
    except OSError:
        return
    folders = [name for name in names if path.isdir(path.join(folder, name))]
    files = [name for name in names if not path.isdir(path.join(folder, name))]
    if topdown:
        yield folder, folders, files
    # The program can have changed the list.
    for name in folders:
        inside = path.join(folder, name)
        if not path.islink(inside):
            for found in walk(inside, topdown):
                yield found
    if not topdown:
        yield folder, folders, files


def getcwd():
    return __os_folder()


def getenv(key, default=None):
    if __os_has_variable(key):
        return __os_variable(key)
    return default
