# The runtime starts the programs, see `src/runtime/tools.rs`. The compiler adds the
# argument `_like`, which has the type of the output: "" for text, and b"" for bytes.

import os as _os
from _io import BinaryFile as _BinaryFile, TextIOWrapper as _TextIOWrapper
from os.path import _WINDOWS

PIPE = -1
STDOUT = -2
DEVNULL = -3


class SubprocessError(Exception):
    pass


class CalledProcessError(SubprocessError):
    def __init__(self, returncode, cmd, output=None, stderr=None):
        super().__init__(returncode, cmd)
        self.returncode = returncode
        self.cmd = cmd
        self.output = output
        self.stderr = stderr

    @property
    def stdout(self):
        return self.output

    def __str__(self):
        if self.returncode < 0:
            name = _SIGNALS.get(-self.returncode)
            if name is not None:
                return f"Command '{self.cmd}' died with <Signals.{name}: {-self.returncode}>."
            return f"Command '{self.cmd}' died with unknown signal {-self.returncode}."
        return f"Command '{self.cmd}' returned non-zero exit status {self.returncode}."


class TimeoutExpired(SubprocessError):
    def __init__(self, cmd, timeout, output=None, stderr=None):
        super().__init__(cmd, timeout)
        self.cmd = cmd
        self.timeout = timeout
        self.output = output
        self.stderr = stderr

    @property
    def stdout(self):
        return self.output

    def __str__(self):
        return f"Command '{self.cmd}' timed out after {self.timeout} seconds"


if _WINDOWS:
    _SIGNALS = {2: "SIGINT", 4: "SIGILL", 8: "SIGFPE", 11: "SIGSEGV", 15: "SIGTERM", 21: "SIGBREAK", 22: "SIGABRT"}
else:
    _SIGNALS = {1: "SIGHUP", 2: "SIGINT", 3: "SIGQUIT", 4: "SIGILL", 6: "SIGABRT", 8: "SIGFPE", 9: "SIGKILL",
                11: "SIGSEGV", 13: "SIGPIPE", 14: "SIGALRM", 15: "SIGTERM"}


class CompletedProcess:
    def __init__(self, args, returncode, stdout=None, stderr=None):
        self.args = args
        self.returncode = returncode
        self.stdout = stdout
        self.stderr = stderr

    def check_returncode(self):
        if self.returncode:
            raise CalledProcessError(self.returncode, self.args, self.stdout, self.stderr)

    def __repr__(self):
        parts = [f"args={self.args!r}", f"returncode={self.returncode!r}"]
        if self.stdout is not None:
            parts.append(f"stdout={self.stdout!r}")
        if self.stderr is not None:
            parts.append(f"stderr={self.stderr!r}")
        return "CompletedProcess(" + ", ".join(parts) + ")"


def list2cmdline(seq):
    # As programs for Windows take a command line apart
    words: list[str] = []
    for item in seq:
        word = _os.fspath(item)
        parts: list[str] = []
        slashes = 0
        for letter in word:
            if letter == "\\":
                slashes += 1
                continue
            parts.append("\\" * (slashes * 2 + 1 if letter == '"' else slashes) + letter)
            slashes = 0
        if not word or " " in word or "\t" in word:
            words.append('"' + "".join(parts) + "\\" * (slashes * 2) + '"')
        else:
            words.append("".join(parts) + "\\" * slashes)
    return " ".join(words)


def _words(command):
    # The same the other way round
    words: list[str] = []
    word = ""
    started = False
    quoted = False
    slashes = 0
    for letter in command:
        if letter == "\\":
            slashes += 1
            started = True
            continue
        if letter == '"':
            word += "\\" * (slashes // 2)
            if slashes % 2:
                word += '"'
            else:
                quoted = not quoted
            started = True
        elif letter in " \t" and not quoted:
            word += "\\" * slashes
            if started:
                words.append(word)
            word = ""
            started = False
        else:
            word += "\\" * slashes + letter
            started = True
        slashes = 0
    if started:
        words.append(word + "\\" * slashes)
    return words


def _stream(given):
    # The number that the runtime uses
    if given is None:
        return 0
    elif isinstance(given, int):
        if given < 0:
            return -given if given == PIPE else 3 if given == STDOUT else 2
        return given + 10
    else:
        given.flush()
        return given.fileno() + 10


def _decoded(data, like, encoding, errors):
    if isinstance(like, str):
        return data.decode(encoding or "utf-8", errors or "strict").replace("\r\n", "\n").replace("\r", "\n")
    else:
        return data


def _encoded(data, encoding, errors):
    if isinstance(data, str):
        return (data.replace("\n", "\r\n") if _WINDOWS else data).encode(encoding or "utf-8", errors or "strict")
    else:
        return bytes(data)


def _file(process, which, mode, like, encoding, errors):
    number = __process_file(process, which, encoding or "utf-8", errors or "strict")
    if isinstance(like, str):
        return _TextIOWrapper(number, number, mode, encoding or "utf-8", errors or "strict")
    else:
        return _BinaryFile(number, number, mode + "b")


def _check_kind(is_text, like):
    if is_text and not isinstance(like, str):
        raise NotImplementedError("natrix needs True or False as the argument 'text', and not a variable")


class Popen:
    def __init__(self, args, bufsize=-1, executable=None, stdin=None, stdout=None, stderr=None, preexec_fn=None,
                 close_fds=True, shell=False, cwd=None, env=None, universal_newlines=None, startupinfo=None,
                 creationflags=0, restore_signals=True, start_new_session=False, pass_fds=(), *, user=None, group=None,
                 extra_groups=None, encoding=None, errors=None, text=None, umask=-1, pipesize=-1, process_group=None,
                 _like=b""):
        if executable is not None or preexec_fn is not None or start_new_session or process_group is not None:
            raise NotImplementedError("natrix does not support the arguments executable, preexec_fn, start_new_session and process_group")
        if user is not None or group is not None or umask != -1:
            raise NotImplementedError("natrix does not support the arguments user, group and umask")
        self._encoding = encoding
        self._problems = errors
        _check_kind(text or universal_newlines, _like)
        self.args = args
        self.returncode: int | None = None
        words: list[str] = []
        command = ""
        if isinstance(args, str):
            if shell:
                command = args
            elif _WINDOWS:
                words = _words(args)
            else:
                words = [args]
        elif isinstance(args, (list, tuple)):
            for item in args:
                words.append(_os.fspath(item))
            if shell:
                if len(words) > 1 and not _WINDOWS:
                    raise NotImplementedError("natrix needs a string for a command of the shell")
                command = list2cmdline(words) if _WINDOWS else words[0]
                words = []
        else:
            words = [_os.fspath(args)]
        if not words and not command:
            raise IndexError("list index out of range")
        folder = "" if cwd is None else _os.fspath(cwd)
        variables: list[str] = []
        if env is not None:
            for name, value in env.items():
                variables.append(name)
                variables.append(value)
        self._input = _stream(stdin)
        self._output = _stream(stdout)
        self._errors = _stream(stderr)
        self._number = __process_start(words, command, folder, variables, env is not None, self._input, self._output, self._errors)
        self.pid = __process_number(self._number)
        self.stdin = _file(self._number, 0, "w", _like, encoding, errors) if self._input == 1 else None
        self.stdout = _file(self._number, 1, "r", _like, encoding, errors) if self._output == 1 else None
        self.stderr = _file(self._number, 2, "r", _like, encoding, errors) if self._errors == 1 else None
        self._like = _like

    def _done(self, code):
        if code == -9223372036854775808:
            return None
        self.returncode = code
        return code

    def poll(self):
        if self.returncode is None:
            return self._done(__process_wait(self._number, 0.0))
        return self.returncode

    def wait(self, timeout=None):
        found = self.returncode
        if found is None:
            found = self._done(__process_wait(self._number, -1.0 if timeout is None else float(timeout)))
            if found is None:
                raise TimeoutExpired(self.args, timeout)
        return found

    def _talk(self, input, timeout):
        if self.stdin is not None:
            __process_return(self._number, 0, self.stdin._handle)
        if self.stdout is not None:
            __process_return(self._number, 1, self.stdout._handle)
        if self.stderr is not None:
            __process_return(self._number, 2, self.stderr._handle)
        data = b"" if input is None else _encoded(input, self._encoding, self._problems)
        if not __process_talk(self._number, data, input is not None, -1.0 if timeout is None else float(timeout)):
            raise TimeoutExpired(self.args, timeout)
        self.wait()
        return __process_output(self._number, 0), __process_output(self._number, 1)

    def communicate(self, input=None, timeout=None):
        data, problems = self._talk(input, timeout)
        return (_decoded(data, self._like, self._encoding, self._problems) if self._output == 1 else None,
                _decoded(problems, self._like, self._encoding, self._problems) if self._errors == 1 else None)

    def send_signal(self, signal):
        if self.poll() is None:
            __process_signal(self._number, signal)

    def terminate(self):
        self.send_signal(15)

    def kill(self):
        self.send_signal(9)

    def __enter__(self):
        return self

    def __exit__(self, kind, error, trace):
        if self.stdout is not None:
            self.stdout.close()
        if self.stderr is not None:
            self.stderr.close()
        if self.stdin is not None:
            self.stdin.close()
        self.wait()

    def __repr__(self):
        return f"<Popen: returncode: {self.returncode} args: {self.args!r}>"


def run(args, bufsize=-1, executable=None, stdin=None, stdout=None, stderr=None, preexec_fn=None, close_fds=True, shell=False,
        cwd=None, env=None, universal_newlines=None, startupinfo=None, creationflags=0, *, input=None, capture_output=False,
        timeout=None, check=False, encoding=None, errors=None, text=None, _like=b""):
    given = _stream(stdin)
    out = _stream(stdout)
    err = _stream(stderr)
    if input is not None:
        if stdin is not None:
            raise ValueError("stdin and input arguments may not both be used.")
        given = 1
    if capture_output:
        if stdout is not None or stderr is not None:
            raise ValueError("stdout and stderr arguments may not be used with capture_output.")
        out = 1
        err = 1
    process = Popen(args, bufsize, executable, _given(given), _given(out), _given(err), preexec_fn, close_fds, shell, cwd, env,
                    None, startupinfo, creationflags, encoding=encoding, errors=errors)
    _check_kind(text or universal_newlines, _like)
    try:
        data, other = process._talk(input, timeout)
    except TimeoutExpired:
        process.kill()
        data, other = process._talk(None, None)
        raise TimeoutExpired(args, timeout, _decoded(data, _like, encoding, errors) if out == 1 else None,
                             _decoded(other, _like, encoding, errors) if err == 1 else None) from None
    found = _decoded(data, _like, encoding, errors) if out == 1 else None
    problems = _decoded(other, _like, encoding, errors) if err == 1 else None
    code = process.wait()
    if check and code:
        raise CalledProcessError(code, args, found, problems)
    return CompletedProcess(args, code, found, problems)


def _given(number):
    # Back to what a program would write
    if number == 1:
        return PIPE
    if number == 2:
        return DEVNULL
    if number == 3:
        return STDOUT
    return number - 10 if number else None


def call(args, *, stdin=None, stdout=None, stderr=None, shell=False, cwd=None, env=None, timeout=None):
    return run(args, stdin=stdin, stdout=stdout, stderr=stderr, shell=shell, cwd=cwd, env=env, timeout=timeout).returncode


def check_call(args, *, stdin=None, stdout=None, stderr=None, shell=False, cwd=None, env=None, timeout=None):
    return run(args, stdin=stdin, stdout=stdout, stderr=stderr, shell=shell, cwd=cwd, env=env, timeout=timeout, check=True).returncode


def check_output(args, *, stdin=None, stderr=None, shell=False, cwd=None, env=None, timeout=None, input=None,
                 universal_newlines=None, encoding=None, errors=None, text=None, _like=b""):
    found = run(args, stdin=stdin, stdout=PIPE, stderr=stderr, shell=shell, cwd=cwd, env=env, timeout=timeout, input=input,
                universal_newlines=universal_newlines, encoding=encoding, errors=errors, text=text, check=True, _like=_like).stdout
    assert found is not None
    return found


def getstatusoutput(cmd, *, encoding=None, errors=None):
    found = run(cmd, shell=True, text=True, stdout=PIPE, stderr=STDOUT, encoding=encoding, errors=errors, _like="")
    text = found.stdout
    assert text is not None
    return found.returncode, text[:-1] if text[-1:] == "\n" else text


def getoutput(cmd, *, encoding=None, errors=None):
    return getstatusoutput(cmd, encoding=encoding, errors=errors)[1]
