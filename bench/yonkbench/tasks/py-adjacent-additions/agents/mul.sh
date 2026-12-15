#!/usr/bin/env bash
# Scripted fake agent: append mul() to mathx.py and add its test.
set -euo pipefail
printf '\n\ndef mul(a, b):\n    return a * b\n' >> mathx.py
cat > test_mul.py <<'PY'
import unittest

import mathx


class Mul(unittest.TestCase):
    def test_mul(self):
        self.assertEqual(mathx.mul(4, 3), 12)
PY
