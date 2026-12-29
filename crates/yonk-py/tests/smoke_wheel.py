"""Smoke test for a built yonk-core wheel: python smoke_wheel.py

The release workflow (.github/workflows/pypi.yml) installs each wheel it
built into a clean environment and runs this before anything is published.
Standard library only, so it needs nothing but the wheel. Not collected by
pytest (the file name has no test_ prefix); test_merge.py is the full suite.
"""

import yonk

base = "def a():\n    return 1\n"
ours = base + "\n\ndef b():\n    return 2\n"
theirs = base + "\n\ndef c():\n    return 3\n"
result = yonk.merge(base, ours, theirs, "m.py")
assert result.clean, result.text
assert "def b" in result.text and "def c" in result.text, result.text
assert result.strategy == "entity", result.strategy
names = [e.name for e in yonk.parse_entities(result.text, "m.py")]
assert names == ["a", "b", "c"], names
print("yonk-core wheel smoke test: ok,", result.strategy)
