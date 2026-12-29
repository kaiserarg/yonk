#!/usr/bin/env bash
# Scripted fake agent: append div() to mathx.py and add its test.
set -euo pipefail
printf '\n\ndef div(a, b):\n    return a / b\n' >> mathx.py
cat > test_div.py <<'PY'
import unittest

import mathx


class Div(unittest.TestCase):
    def test_div(self):
        self.assertEqual(mathx.div(6, 3), 2)
PY
