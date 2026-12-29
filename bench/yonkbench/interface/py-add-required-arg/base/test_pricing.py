import unittest

from pricing import invoice


class Invoice(unittest.TestCase):
    def test_invoice(self):
        self.assertEqual(invoice([10, 20]), 36.0)
