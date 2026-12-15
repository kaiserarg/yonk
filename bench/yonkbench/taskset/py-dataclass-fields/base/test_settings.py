import unittest

from settings import Settings


class TestSettings(unittest.TestCase):
    def test_url(self):
        self.assertEqual(Settings().url(), "http://localhost:8080")


if __name__ == "__main__":
    unittest.main()
