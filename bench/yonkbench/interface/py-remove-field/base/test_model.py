import unittest

from model import User


class Model(unittest.TestCase):
    def test_user(self):
        self.assertEqual(User("Ada", "ada@example.com").email, "ada@example.com")
