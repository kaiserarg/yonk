import unittest

import names


class TestNames(unittest.TestCase):
    def test_full(self):
        self.assertEqual(names.full_name(" ada ", "lovelace"), "ada lovelace")


if __name__ == "__main__":
    unittest.main()
