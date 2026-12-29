import unittest

import text


class Middle(unittest.TestCase):
    def test_middle(self):
        self.assertEqual(text.middle("abc"), "b")
