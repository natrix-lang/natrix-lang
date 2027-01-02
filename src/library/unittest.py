# The compiler adds the names of the tests to classes, see `src/testcases.rs`.

import logging as _logging
import re as _re
import sys as _sys
import time as _time
import warnings as _warnings
from collections import Counter as _Counter
from difflib import ndiff as _ndiff
from pprint import pformat as _pformat


class SkipTest(Exception):
    pass


class _Stop(Exception):
    """A test class cannot be set up."""


def skip(reason=""):
    raise TypeError("skip() only works as a decorator of a test or a class with tests")


skipIf = skip
skipUnless = skip
expectedFailure = skip


# ---- Messages ----


def _shortened(text, start, end):
    left = len(text) - start - end
    return f"{text[:start]}[{left} chars]{text[len(text) - end:]}" if left > 12 else text


def _short_reprs(first, second):
    # Both in at most 80 letters, so that the first difference can be seen
    a, b = repr(first), repr(second)
    longest = max(len(a), len(b))
    if longest <= 80:
        return a, b
    same = 0
    while same < min(len(a), len(b)) and a[same] == b[same]:
        same += 1
    room = 80 - (longest - same + 17)
    if room > 5:
        start = _shortened(a[:same], 5, room)
        return start + a[same:], start + b[same:]
    start = _shortened(a[:same], 5, 5)
    return start + _shortened(a[same:], 41, 5), start + _shortened(b[same:], 41, 5)


def _lines_differ(first, second):
    return "\n" + "\n".join(_ndiff(_pformat(first).splitlines(), _pformat(second).splitlines()))


def _name_of(classes):
    if isinstance(classes, tuple):
        return str(classes)
    else:
        return classes.__name__


# ---- Contexts ----


class _Raises:
    def __init__(self, case, expected, name, pattern, message):
        self._case = case
        # A function, so that it is compiled for the classes of each call
        self._matches = lambda error: isinstance(error, expected)
        self._name = name
        self._pattern = pattern
        self._message = message
        self.exception: BaseException | None = None

    def __enter__(self):
        return self

    def __exit__(self, kind, error, trace):
        if error is None:
            self._case._fail(self._message, f"{self._name} not raised")
            return False
        if not self._matches(error):
            return False
        self.exception = error
        pattern = self._pattern
        if pattern is not None and not _re.search(pattern, str(error)):
            self._case._fail(self._message, f'"{pattern}" does not match "{error}"')
        return True


class _Logs:
    def __init__(self, case, logger, level, wanted):
        self._case = case
        self._logger = _logging.getLogger(logger) if logger is None or isinstance(logger, str) else logger
        self._level = _logging.INFO if level is None else _logging._check_level(level)
        self._wanted = wanted
        self._handler = _Capture()
        self._handler.setLevel(self._level)
        self._before = (self._logger.handlers, self._logger.level, self._logger.propagate)
        self.records = self._handler.records
        self.output = self._handler.output

    def __enter__(self):
        logger = self._logger
        self._before = (logger.handlers, logger.level, logger.propagate)
        logger.handlers = [self._handler]
        logger.setLevel(self._level)
        logger.propagate = False
        return self

    def __exit__(self, kind, error, trace):
        self._logger.handlers, self._logger.propagate = self._before[0], self._before[2]
        self._logger.setLevel(self._before[1])
        if error is not None:
            return False
        if self._wanted:
            if not self.records:
                level = _logging.getLevelName(self._level)
                self._case._fail(None, f"no logs of level {level} or higher triggered on {self._logger.name}")
        elif self.records:
            self._case._fail(None, f"Unexpected logs found: {self.output!r}")
        return False


class _Capture(_logging.Handler):
    def __init__(self):
        super().__init__()
        self.records: list[_logging.LogRecord] = []
        self.output: list[str] = []

    def emit(self, record):
        self.records.append(record)
        self.output.append(f"{record.levelname}:{record.name}:{record.getMessage()}")


class _Warns:
    def __init__(self, case, expected, pattern, message):
        self._case = case
        self._matches = lambda error: isinstance(error, expected)
        self._name = _name_of(expected)
        self._pattern = pattern
        self._message = message
        self._catching = _warnings.catch_warnings(record=True)
        self.warnings: list[_warnings.WarningMessage] = []
        self.warning: Warning | None = None
        self.filename = ""
        self.lineno = 0

    def __enter__(self):
        found = self._catching.__enter__()
        if found is not None:
            self.warnings = found
        _warnings.simplefilter("always")
        return self

    def __exit__(self, kind, error, trace):
        self._catching.__exit__(None, None, None)
        if error is not None:
            return
        first: Warning | None = None
        for warning in self.warnings:
            if not self._matches(warning.message):
                continue
            if first is None:
                first = warning.message
            pattern = self._pattern
            if pattern is not None and not _re.search(pattern, str(warning.message)):
                continue
            self.warning = warning.message
            self.filename = warning.filename
            self.lineno = warning.lineno
            return
        if first is not None:
            self._case._fail(self._message, f'"{self._pattern}" does not match "{first}"')
        self._case._fail(self._message, f"{self._name} not triggered")


class _SubTest:
    def __init__(self, case, title):
        self._case = case
        self._title = title

    def __enter__(self):
        self._before = self._case._subtest
        outer = self._before
        # The values of a test around it are shown too.
        self._case._subtest = self._title if not outer else outer[:-1] + ", " + self._title[1:] if outer[-1] == ")" and self._title[0] == "(" else outer + " " + self._title
        return self

    def __exit__(self, kind, error, trace):
        title = self._case._subtest
        self._case._subtest = self._before
        if error is None or not isinstance(error, Exception):
            return False
        result = self._case._result
        if result is None:
            return False
        if isinstance(error, SkipTest):
            result.addSkip(self._case, str(error))
            return True
        self._case._failed_part = True
        result._add_part(self._case, title, error)
        return not result.failfast


class TestCase:
    failureException = AssertionError
    longMessage = True
    maxDiff = 640

    def __init__(self, methodName="runTest"):
        self._testMethodName = methodName
        self._cleanups = [lambda: None]
        self._cleanups.clear()
        self._result: TestResult | None = None
        self._subtest = ""
        self._failed_part = False

    # The compiler writes these for classes with tests.
    def _test_names(self):
        names: list[str] = []
        return names

    def _call_test(self, name):
        raise ValueError(f"no such test method in {type(self).__name__}: {name}")

    def _test_module(self):
        return "__main__"

    def _test_doc(self, name):
        return ""

    def _test_expected(self, name):
        return False

    def _test_skipped(self, name):
        found: str | None = None
        return found

    def setUp(self):
        pass

    def tearDown(self):
        pass

    @classmethod
    def setUpClass(cls):
        pass

    @classmethod
    def tearDownClass(cls):
        pass

    def id(self):
        return f"{self._test_module()}.{type(self).__qualname__}.{self._testMethodName}"

    def shortDescription(self):
        return self._test_doc(self._testMethodName) or None

    def countTestCases(self):
        return 1

    def __str__(self):
        return f"{self._testMethodName} ({self.id()})"

    def __repr__(self):
        return f"<{self._test_module()}.{type(self).__qualname__} testMethod={self._testMethodName}>"

    def addCleanup(self, function, /, *args, **kwargs):
        self._cleanups.append(lambda: _ignored(function(*args, **kwargs)))

    def doCleanups(self):
        while self._cleanups:
            self._cleanups.pop()()

    def skipTest(self, reason):
        raise SkipTest(reason)

    def subTest(self, msg=None, **params):
        parts: list[str] = []
        if msg is not None:
            parts.append(f"[{msg}]")
        if params:
            parts.append("(" + ", ".join([f"{name}={value!r}" for name, value in params.items()]) + ")")
        return _SubTest(self, " ".join(parts) or "(<subtest>)")

    def _step(self, result, step):
        # Runs a part of a test. Returns whether it went well.
        try:
            step()
        except SkipTest as error:
            self._skipped = True
            result.addSkip(self, str(error))
            return False
        except AssertionError as error:
            if self._expects:
                self._failed_as_expected = True
            else:
                result.addFailure(self, error)
            return False
        except Exception as error:
            if self._expects:
                self._failed_as_expected = True
            else:
                result.addError(self, error)
            return False
        return True

    def run(self, result=None):
        if result is None:
            result = TestResult()
        name = self._testMethodName
        self._result = result
        self._skipped = False
        self._expects = self._test_expected(name)
        self._failed_as_expected = False
        self._failed_part = False
        result.startTest(self)
        reason = self._test_skipped(name)
        if reason is not None:
            result.addSkip(self, reason)
            result.stopTest(self)
            return result
        good = False
        if self._step(result, self.setUp):
            good = self._step(result, lambda: self._call_test(name))
            good = self._step(result, self.tearDown) and good
        good = self._step(result, self.doCleanups) and good
        if self._expects:
            if self._failed_as_expected:
                result.addExpectedFailure(self)
            elif not self._skipped:
                result.addUnexpectedSuccess(self)
        elif good and not self._failed_part:
            result.addSuccess(self)
        result.stopTest(self)
        self._result = None
        return result

    def __call__(self, result=None):
        return self.run(result)

    def _fail(self, msg, standard):
        if msg is None:
            raise AssertionError(standard)
        elif self.longMessage:
            raise AssertionError(f"{standard} : {msg}")
        else:
            raise AssertionError(msg)

    def _with_diff(self, text, diff):
        most = self.maxDiff
        if most is None or len(diff) <= most:
            return text + diff
        return text + f"\nDiff is {len(diff)} characters long. Set self.maxDiff to None to see it."

    def fail(self, msg=None):
        if msg is None:
            raise AssertionError(None)
        else:
            raise AssertionError(msg)

    def assertTrue(self, expr, msg=None):
        if not expr:
            self._fail(msg, f"{expr!r} is not true")

    def assertFalse(self, expr, msg=None):
        if expr:
            self._fail(msg, f"{expr!r} is not false")

    def assertEqual(self, first, second, msg=None):
        if isinstance(first, str) and isinstance(second, str):
            self.assertMultiLineEqual(first, second, msg)
        elif isinstance(first, list) and isinstance(second, list):
            self._same_items(first, second, msg, "List")
        elif isinstance(first, tuple) and isinstance(second, tuple):
            if type(first).__name__ == type(second).__name__ == "tuple":
                if not first == second:
                    self._items_differ(list(first), list(second), *_short_reprs(first, second), _lines_differ(first, second), msg, "Tuple")
            elif not first == second:
                a, b = _short_reprs(first, second)
                self._fail(msg, f"{a} != {b}")
        elif isinstance(first, dict) and isinstance(second, dict):
            self.assertDictEqual(first, second, msg)
        elif isinstance(first, set) and isinstance(second, set):
            self.assertSetEqual(first, second, msg)
        elif isinstance(first, frozenset) and isinstance(second, frozenset):
            self.assertSetEqual(first, second, msg)
        elif not first == second:
            a, b = _short_reprs(first, second)
            self._fail(msg, f"{a} != {b}")

    def assertNotEqual(self, first, second, msg=None):
        if not first != second:
            self._fail(msg, f"{first!r} == {second!r}")

    def assertMultiLineEqual(self, first, second, msg=None):
        if first == second:
            return
        lines, others = first.splitlines(True), second.splitlines(True)
        if len(lines) == 1 and first.strip("\r\n") == first:
            lines = [first + "\n"]
            others = (second + "\n").splitlines(True)
        a, b = _short_reprs(first, second)
        text = f"{a} != {b}"
        if len(first) <= 65536 and len(second) <= 65536:
            text = self._with_diff(text, "\n" + "".join(_ndiff(lines, others)))
        self._fail(msg, text)

    def _same_items(self, first, second, msg, kind):
        if not first == second:
            self._items_differ(list(first), list(second), *_short_reprs(first, second), _lines_differ(first, second), msg, kind)

    def _items_differ(self, first, second, a, b, diff, msg, kind):
        word = kind.lower() if kind else "sequence"
        text = f"{kind or 'Sequence'}s differ: {a} != {b}\n"
        shorter = min(len(first), len(second))
        for i in range(shorter):
            if first[i] != second[i]:
                x, y = _short_reprs(first[i], second[i])
                text += f"\nFirst differing element {i}:\n{x}\n{y}\n"
                break
        if len(first) > len(second):
            text += f"\nFirst {word} contains {len(first) - len(second)} additional elements.\nFirst extra element {len(second)}:\n{first[len(second)]!r}\n"
        elif len(first) < len(second):
            text += f"\nSecond {word} contains {len(second) - len(first)} additional elements.\nFirst extra element {len(first)}:\n{second[len(first)]!r}\n"
        self._fail(msg, self._with_diff(text, diff))

    def assertSequenceEqual(self, seq1, seq2, msg=None, seq_type=None):
        if list(seq1) != list(seq2):
            self._items_differ(list(seq1), list(seq2), *_short_reprs(seq1, seq2), _lines_differ(seq1, seq2), msg, "")

    def assertListEqual(self, list1, list2, msg=None):
        for which, x in (("First", list1), ("Second", list2)):
            if not isinstance(x, list):
                self._fail(None, f"{which} sequence is not a list: {x!r}")
        self._same_items(list1, list2, msg, "List")

    def assertTupleEqual(self, tuple1, tuple2, msg=None):
        if not isinstance(tuple1, tuple):
            self._fail(None, f"First sequence is not a tuple: {tuple1!r}")
        if not isinstance(tuple2, tuple):
            self._fail(None, f"Second sequence is not a tuple: {tuple2!r}")
        self._same_items(tuple1, tuple2, msg, "Tuple")

    def assertDictEqual(self, d1, d2, msg=None):
        if d1 != d2:
            a, b = _short_reprs(d1, d2)
            self._fail(msg, self._with_diff(f"{a} != {b}", _lines_differ(d1, d2)))

    def assertSetEqual(self, set1, set2, msg=None):
        lines: list[str] = []
        left = [item for item in set1 if item not in set2]
        right = [item for item in set2 if item not in set1]
        if left:
            lines.append("Items in the first set but not the second:")
            for item in left:
                lines.append(repr(item))
        if right:
            lines.append("Items in the second set but not the first:")
            for item in right:
                lines.append(repr(item))
        if lines:
            self._fail(msg, "\n".join(lines))

    def assertCountEqual(self, first, second, msg=None):
        a, b = list(first), list(second)
        lines: list[str] = []
        for i in range(len(a)):
            if a.index(a[i]) == i and a.count(a[i]) != b.count(a[i]):
                lines.append(f"First has {a.count(a[i])}, Second has {b.count(a[i])}:  {a[i]!r}")
        for i in range(len(b)):
            if b.index(b[i]) == i and not a.count(b[i]):
                lines.append(f"First has 0, Second has {b.count(b[i])}:  {b[i]!r}")
        if lines:
            text = "Element counts were not equal:\n"
            self._fail(msg, self._with_diff(text, "\n".join(lines)))

    def assertIs(self, expr1, expr2, msg=None):
        if not _is_same(expr1, expr2):
            self._fail(msg, f"{expr1!r} is not {expr2!r}")

    def assertIsNot(self, expr1, expr2, msg=None):
        if _is_same(expr1, expr2):
            self._fail(msg, f"unexpectedly identical: {expr1!r}")

    def assertIsNone(self, obj, msg=None):
        if obj is not None:
            self._fail(msg, f"{obj!r} is not None")

    def assertIsNotNone(self, obj, msg=None):
        if obj is None:
            self._fail(msg, "unexpectedly None")

    def assertIn(self, member, container, msg=None):
        if member not in container:
            self._fail(msg, f"{member!r} not found in {container!r}")

    def assertNotIn(self, member, container, msg=None):
        if member in container:
            self._fail(msg, f"{member!r} unexpectedly found in {container!r}")

    def assertIsInstance(self, obj, cls, msg=None):
        if not isinstance(obj, cls):
            self._fail(msg, f"{obj!r} is not an instance of {cls!r}")

    def assertNotIsInstance(self, obj, cls, msg=None):
        if isinstance(obj, cls):
            self._fail(msg, f"{obj!r} is an instance of {cls!r}")

    def assertAlmostEqual(self, first, second, places=None, msg=None, delta=None):
        if first == second:
            if delta is not None and places is not None:
                raise TypeError("specify delta or places not both")
            return
        diff = abs(first - second)
        if delta is not None:
            if places is not None:
                raise TypeError("specify delta or places not both")
            if diff <= delta:
                return
            self._fail(msg, f"{first!r} != {second!r} within {delta!r} delta ({diff!r} difference)")
        else:
            digits = 7 if places is None else places
            if round(diff, digits) == 0:
                return
            self._fail(msg, f"{first!r} != {second!r} within {digits!r} places ({diff!r} difference)")

    def assertNotAlmostEqual(self, first, second, places=None, msg=None, delta=None):
        diff = abs(first - second)
        if delta is not None:
            if places is not None:
                raise TypeError("specify delta or places not both")
            if not first == second and diff > delta:
                return
            self._fail(msg, f"{first!r} == {second!r} within {delta!r} delta ({diff!r} difference)")
        else:
            digits = 7 if places is None else places
            if not first == second and round(diff, digits) != 0:
                return
            self._fail(msg, f"{first!r} == {second!r} within {digits!r} places")

    def assertGreater(self, a, b, msg=None):
        if not a > b:
            self._fail(msg, f"{a!r} not greater than {b!r}")

    def assertGreaterEqual(self, a, b, msg=None):
        if not a >= b:
            self._fail(msg, f"{a!r} not greater than or equal to {b!r}")

    def assertLess(self, a, b, msg=None):
        if not a < b:
            self._fail(msg, f"{a!r} not less than {b!r}")

    def assertLessEqual(self, a, b, msg=None):
        if not a <= b:
            self._fail(msg, f"{a!r} not less than or equal to {b!r}")

    def assertRegex(self, text, expected_regex, msg=None):
        if not _re.search(expected_regex, text):
            self._fail(msg, f"Regex didn't match: {_pattern(expected_regex)!r} not found in {text!r}")

    def assertNotRegex(self, text, unexpected_regex, msg=None):
        found = _re.search(unexpected_regex, text)
        if found:
            self._fail(msg, f"Regex matched: {found.group()!r} matches {_pattern(unexpected_regex)!r} in {text!r}")

    def assertRaises(self, expected_exception, *args, msg=None, **kwargs):
        name = _name_of(expected_exception)
        if not args:
            return _Raises(self, expected_exception, name, None, msg)
        else:
            self._calls(expected_exception, name, None, *args, **kwargs)
            return None

    def assertRaisesRegex(self, expected_exception, expected_regex, *args, msg=None, **kwargs):
        name = _name_of(expected_exception)
        pattern = _pattern(expected_regex)
        if not args:
            return _Raises(self, expected_exception, name, pattern, msg)
        else:
            self._calls(expected_exception, name, pattern, *args, **kwargs)
            return None

    def _calls(self, expected, name, pattern, function, /, *args, **kwargs):
        text = ""
        try:
            function(*args, **kwargs)
        except expected as error:
            if pattern is None or _re.search(pattern, str(error)):
                return
            text = f'"{pattern}" does not match "{error}"'
        self._fail(None, text or f"{name} not raised by {function.__name__}")

    def assertLogs(self, logger=None, level=None):
        return _Logs(self, logger, level, True)

    def assertNoLogs(self, logger=None, level=None):
        return _Logs(self, logger, level, False)

    def assertWarns(self, expected_warning, *, msg=None):
        return _Warns(self, expected_warning, None, msg)

    def assertWarnsRegex(self, expected_warning, expected_regex, *, msg=None):
        return _Warns(self, expected_warning, _pattern(expected_regex), msg)


def _is_same(a, b):
    if isinstance(b, bool):
        return isinstance(a, bool) and a == b
    elif isinstance(a, bool):
        return False
    else:
        return a is b


def _ignored(value):
    return None


def _pattern(regex):
    return regex if isinstance(regex, str) else regex.pattern


# ---- Results ----


class TestResult:
    def __init__(self, stream=None, descriptions=True, verbosity=1):
        self.failures: list[tuple[TestCase, str]] = []
        self.errors: list[tuple[TestCase, str]] = []
        self.skipped: list[tuple[TestCase, str]] = []
        self.expectedFailures: list[tuple[TestCase, str]] = []
        self.unexpectedSuccesses: list[TestCase] = []
        self.testsRun = 0
        self.shouldStop = False
        self.failfast = False
        self._stream = stream
        self._verbosity = verbosity
        # The title and the text of every error and failure
        self._error_texts: list[tuple[str, str]] = []
        self._failure_texts: list[tuple[str, str]] = []
        self._new_line = True

    def _write(self, text):
        stream = self._stream
        if stream is not None:
            stream.write(text)
            stream.flush()

    def _title(self, test):
        doc = test.shortDescription()
        return f"{test}\n{doc}" if doc is not None else str(test)

    def _show(self, short, long):
        if self._verbosity > 1:
            self._write(long + "\n")
        elif self._verbosity == 1:
            self._write(short)

    def startTest(self, test):
        self.testsRun += 1
        if self._verbosity > 1:
            self._write(self._title(test) + " ... ")
            self._new_line = False

    def stopTest(self, test):
        pass

    def stop(self):
        self.shouldStop = True

    def wasSuccessful(self):
        return not (self._error_texts or self._failure_texts or self.unexpectedSuccesses)

    def addSuccess(self, test):
        self._show(".", "ok")

    def addError(self, test, error):
        text = _trace(error)
        self.errors.append((test, text))
        self._error_texts.append((self._title(test), text))
        self._show("E", "ERROR")
        self.shouldStop = self.shouldStop or self.failfast

    def addFailure(self, test, error):
        text = _trace(error)
        self.failures.append((test, text))
        self._failure_texts.append((self._title(test), text))
        self._show("F", "FAIL")
        self.shouldStop = self.shouldStop or self.failfast

    def _add_part(self, test, title, error):
        text = _trace(error)
        doc = test.shortDescription()
        whole = f"{test} {title}" + (f"\n{doc}" if doc is not None else "")
        failed = isinstance(error, AssertionError)
        if failed:
            self.failures.append((test, text))
            self._failure_texts.append((whole, text))
        else:
            self.errors.append((test, text))
            self._error_texts.append((whole, text))
        if self._verbosity > 1:
            if not self._new_line:
                self._write("\n")
                self._new_line = True
            self._write(f"  {whole} ... ")
        self._show("F" if failed else "E", "FAIL" if failed else "ERROR")
        self.shouldStop = self.shouldStop or self.failfast

    def _add_class(self, title, error):
        self._error_texts.append((title, _trace(error)))
        self._show("E", "ERROR")

    def addSkip(self, test, reason):
        self.skipped.append((test, reason))
        self._show("s", f"skipped {reason!r}")

    def addExpectedFailure(self, test, error=None):
        self.expectedFailures.append((test, ""))
        self._show("x", "expected failure")

    def addUnexpectedSuccess(self, test):
        self.unexpectedSuccesses.append(test)
        self._show("u", "unexpected success")
        self.shouldStop = self.shouldStop or self.failfast

    def printErrors(self):
        if self._verbosity:
            self._write("\n")
        for kind, found in (("ERROR", self._error_texts), ("FAIL", self._failure_texts)):
            for title, text in found:
                self._write(f"{'=' * 70}\n{kind}: {title}\n{'-' * 70}\n{text}\n")
        if self.unexpectedSuccesses:
            self._write("=" * 70 + "\n")
            for test in self.unexpectedSuccesses:
                self._write(f"UNEXPECTED SUCCESS: {test}\n")

    def __repr__(self):
        return (f"<unittest.runner.TextTestResult run={self.testsRun} errors={len(self._error_texts)} "
                f"failures={len(self._failure_texts)}>")


def _trace(error):
    return "".join(__error_lines(error, True, 1000000))


class TestSuite:
    def __init__(self, tests=()):
        self._tests: list[TestCase] = []
        self.addTests(tests)

    def addTest(self, test):
        if isinstance(test, TestSuite):
            self._tests.extend(test._tests)
        else:
            self._tests.append(test)

    def addTests(self, tests):
        for test in tests:
            self.addTest(test)

    def countTestCases(self):
        return len(self._tests)

    def __iter__(self):
        return iter(self._tests)

    def run(self, result):
        last: TestCase | None = None
        name = ""
        good = True
        for test in self._tests:
            if result.shouldStop:
                break
            new = f"{test._test_module()}.{type(test).__qualname__}"
            if new != name:
                if last is not None and good:
                    _for_class(result, last, name, "tearDownClass")
                good = test._test_skipped("") is not None or _for_class(result, test, new, "setUpClass")
                last, name = test, new
            if good:
                test.run(result)
        if last is not None and good:
            _for_class(result, last, name, "tearDownClass")
        return result

    def __call__(self, result):
        return self.run(result)


def _for_class(result, test, name, step):
    try:
        if test._test_skipped("") is not None:
            return True
        if step == "setUpClass":
            test.setUpClass()
        else:
            test.tearDownClass()
    except SkipTest as error:
        result.addSkip(test, str(error))
        return False
    except Exception as error:
        result._add_class(f"{step} ({name})", error)
        return False
    return True


class TestLoader:
    def loadTestsFromTestCase(self, testCaseClass):
        suite = TestSuite()
        first = testCaseClass("")
        for name in _names_of(first):
            suite.addTest(testCaseClass(name))
        return suite

    def getTestCaseNames(self, testCaseClass):
        return _names_of(testCaseClass(""))


def _names_of(case):
    names = sorted(set([name for name in case._test_names() if name != "runTest"]))
    return names or [name for name in case._test_names()][:1]


defaultTestLoader = TestLoader()


class TextTestRunner:
    def __init__(self, stream=None, descriptions=True, verbosity=1, failfast=False):
        self._stream = _sys.stderr if stream is None else stream
        self._verbosity = verbosity
        self._failfast = failfast

    def run(self, test):
        return self._run(test, lambda: None, lambda: None)

    def _run(self, test, before, after):
        result = TestResult(self._stream, True, self._verbosity)
        result.failfast = self._failfast
        start = _time.perf_counter()
        good = True
        try:
            before()
        except Exception as error:
            result._add_class("setUpModule (__main__)", error)
            good = False
        if good:
            test.run(result)
            try:
                after()
            except Exception as error:
                result._add_class("tearDownModule (__main__)", error)
        took = _time.perf_counter() - start
        result.printErrors()
        count = result.testsRun
        result._write("-" * 70 + f"\nRan {count} test{'' if count == 1 else 's'} in {took:.3f}s\n\n")
        parts: list[str] = []
        for name, number in (("failures", len(result._failure_texts)), ("errors", len(result._error_texts)),
                             ("skipped", len(result.skipped)), ("expected failures", len(result.expectedFailures)),
                             ("unexpected successes", len(result.unexpectedSuccesses))):
            if number:
                parts.append(f"{name}={number}")
        word = "FAILED" if not result.wasSuccessful() else "NO TESTS RAN" if count == 0 and not result.skipped else "OK"
        result._write(word + (f" ({', '.join(parts)})" if parts else "") + "\n")
        return result


TextTestResult = TestResult


class _Program:
    def __init__(self, result):
        self.result = result


def _nothing():
    pass


def main(module="__main__", defaultTest=None, argv=None, testRunner=None, testLoader=None, exit=True, verbosity=1,
         failfast=None, catchbreak=None, buffer=None, warnings=None, *, tb_locals=False, durations=None, _cases=[],
         _before=_nothing, _after=_nothing):
    wanted: list[str] = []
    patterns: list[str] = []
    stops = bool(failfast)
    arguments = (_sys.argv if argv is None else argv)[1:]
    while arguments:
        argument = arguments.pop(0)
        if argument in ("-v", "--verbose"):
            verbosity = 2
        elif argument in ("-q", "--quiet"):
            verbosity = 0
        elif argument in ("-f", "--failfast"):
            stops = True
        elif argument in ("-b", "--buffer", "-c", "--catch", "--locals"):
            raise NotImplementedError(f"natrix does not support the option {argument} of unittest")
        elif argument == "-k" and arguments:
            pattern = arguments.pop(0)
            patterns.append(pattern if "*" in pattern else f"*{pattern}*")
        elif argument[:1] == "-":
            raise NotImplementedError(f"natrix does not support the option {argument} of unittest")
        else:
            wanted.append(argument)
    if not wanted and defaultTest is not None:
        wanted = [defaultTest] if isinstance(defaultTest, str) else list(defaultTest)
    suite = TestSuite()
    for name in wanted or [""]:
        found = False
        for case in _cases:
            first = case("")
            for method in _names_of(first):
                test = case(method)
                title = type(first).__name__
                if name in ("", title, f"{title}.{method}"):
                    found = True
                    if not patterns or any([_fits(test.id(), pattern) for pattern in patterns]):
                        suite.addTest(test)
        if name and not found:
            raise NotImplementedError(f"natrix only finds classes with tests and their methods, and not {name!r}")
    result = TextTestRunner(verbosity=verbosity, failfast=stops)._run(suite, _before, _after)
    if exit:
        if result.testsRun == 0 and not result.skipped:
            _sys.exit(5)
        _sys.exit(not result.wasSuccessful())
    return _Program(result)


def _fits(text, pattern):
    return _re.fullmatch(_re.escape(pattern).replace(r"\*", ".*"), text) is not None
