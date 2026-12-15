import unittest

import pricing


class Invoice(unittest.TestCase):
    def test_invoice(self):
        self.assertEqual(pricing.invoice([10, 20]), 36.0)
