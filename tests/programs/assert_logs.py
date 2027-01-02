import io
import logging
import unittest


class T(unittest.TestCase):
    def test_logs(self):
        with self.assertLogs("app", level="INFO") as cm:
            logging.getLogger("app").info("first %d", 1)
            logging.getLogger("app.sub").error("second")
            logging.getLogger("app").debug("hidden")
        print(cm.output, [r.levelname for r in cm.records], cm.records[0].getMessage())

    def test_none(self):
        with self.assertNoLogs("app"):
            pass
        with self.assertRaises(AssertionError) as e:
            with self.assertLogs() as cm:
                pass
        print(e.exception)
        with self.assertRaises(AssertionError) as e:
            with self.assertNoLogs():
                logging.warning("oops")
        print(e.exception)


result = unittest.TextTestRunner(stream=io.StringIO()).run(unittest.defaultTestLoader.loadTestsFromTestCase(T))
print(result.testsRun, result.wasSuccessful())
