import unittest

from inventory import Inventory


class TestInventory(unittest.TestCase):
    def test_add_and_count(self):
        inv = Inventory()
        inv.add("apple", 2)
        inv.add("apple")
        self.assertEqual(inv.count("apple"), 3)

    def test_missing_is_zero(self):
        self.assertEqual(Inventory().count("pear"), 0)


if __name__ == "__main__":
    unittest.main()
