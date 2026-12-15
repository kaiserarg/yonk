import unittest

import orders


class TestOrders(unittest.TestCase):
    def test_total(self):
        self.assertEqual(orders.order_total([(2, 3), (1, 4)]), 10)


if __name__ == "__main__":
    unittest.main()
