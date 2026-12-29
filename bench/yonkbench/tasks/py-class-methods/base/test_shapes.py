import unittest

import shapes


class Area(unittest.TestCase):
    def test_area(self):
        self.assertEqual(shapes.Rect(2, 3).area(), 6)
