#!/usr/bin/env bash
# Scripted fake agent: add a new caller of prices.net in a new module.
set -euo pipefail
cat > summary.py <<'PY'
from prices import net


def total_net(grosses):
    return sum(net(g) for g in grosses)
PY
cat > test_summary.py <<'PY'
import unittest

import summary


class Summary(unittest.TestCase):
    def test_total(self):
        self.assertEqual(summary.total_net([12, 24]), 30.0)
PY
