import unittest

import report


class Report(unittest.TestCase):
    def test_line(self):
        self.assertEqual(report.line(12), "net 10.0")


if __name__ == "__main__":
    unittest.main()
