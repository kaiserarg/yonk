import unittest

import money


class TestMoney(unittest.TestCase):
    def test_receipt(self):
        self.assertEqual(money.receipt([("tea", 2)]), "tea: $2.00")

    def test_total(self):
        self.assertEqual(money.total([("a", 1), ("b", 2)]), 3)


if __name__ == "__main__":
    unittest.main()
