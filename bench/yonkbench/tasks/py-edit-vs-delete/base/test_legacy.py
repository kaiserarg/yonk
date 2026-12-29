import unittest

import legacy


class Total(unittest.TestCase):
    def test_total(self):
        self.assertEqual(legacy.new_total([1, 2]), 3)
