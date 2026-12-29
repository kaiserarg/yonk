import unittest

import stats


class TestStats(unittest.TestCase):
    def test_mean(self):
        self.assertEqual(stats.mean([1, 2, 3]), 2)


if __name__ == "__main__":
    unittest.main()
