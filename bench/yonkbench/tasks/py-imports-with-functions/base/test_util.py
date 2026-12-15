import unittest

import util


class Home(unittest.TestCase):
    def test_home(self):
        self.assertTrue(util.home())
