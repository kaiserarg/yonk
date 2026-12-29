import unittest

import ops


class Add(unittest.TestCase):
    def test_add(self):
        self.assertEqual(ops.add(1, 2), 3)
