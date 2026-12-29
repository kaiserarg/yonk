import unittest

import temp


class ToF(unittest.TestCase):
    def test_to_f(self):
        self.assertEqual(temp.to_f(100), 212)
