import unittest

import config


class Config(unittest.TestCase):
    def test_retries(self):
        self.assertEqual(config.retries(), 3)

    def test_timeout_positive(self):
        self.assertGreater(config.timeout_seconds(), 0)


if __name__ == "__main__":
    unittest.main()
