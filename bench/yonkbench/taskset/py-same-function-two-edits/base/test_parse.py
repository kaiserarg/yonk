import unittest

from parse import parse_line


class TestParse(unittest.TestCase):
    def test_pair(self):
        self.assertEqual(parse_line(" a = 1 "), ("a", "1"))


if __name__ == "__main__":
    unittest.main()
