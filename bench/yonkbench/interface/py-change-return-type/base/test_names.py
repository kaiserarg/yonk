import unittest

from names import split_name


class SplitName(unittest.TestCase):
    def test_first(self):
        self.assertEqual(split_name("Ada Lovelace"), "Ada")
