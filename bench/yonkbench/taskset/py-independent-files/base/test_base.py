import unittest

import geometry
import units


class TestBase(unittest.TestCase):
    def test_area(self):
        self.assertEqual(geometry.area(2, 3), 6)

    def test_cm(self):
        self.assertEqual(units.cm_to_m(250), 2.5)


if __name__ == "__main__":
    unittest.main()
