import unittest

import handlers


class Get(unittest.TestCase):
    def test_get(self):
        self.assertEqual(handlers.HANDLERS["get"](1), ("get", 1))
