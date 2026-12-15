import unittest

import handlers


class TestDispatch(unittest.TestCase):
    def test_start(self):
        self.assertEqual(handlers.dispatch("start", "x"), "started x")

    def test_every_handler_is_callable(self):
        for name, fn in handlers.HANDLERS.items():
            self.assertTrue(callable(fn), name)


if __name__ == "__main__":
    unittest.main()
