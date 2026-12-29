import unittest

import mathx


class Base(unittest.TestCase):
    def test_add(self):
        self.assertEqual(mathx.add(2, 3), 5)

    def test_sub(self):
        self.assertEqual(mathx.sub(5, 3), 2)


if __name__ == "__main__":
    unittest.main()
