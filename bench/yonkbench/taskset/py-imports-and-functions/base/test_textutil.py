import unittest

import textutil


class TestWords(unittest.TestCase):
    def test_words(self):
        self.assertEqual(textutil.words("a b, c"), ["a", "b", "c"])


if __name__ == "__main__":
    unittest.main()
