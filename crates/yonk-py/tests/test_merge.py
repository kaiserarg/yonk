"""pytest for the `yonk` Python module (crates/yonk-py).

Run after `maturin develop` (see README.md). The CLI comparison uses the
`yonk` binary from $YONK_BIN, else target/{debug,release}/yonk, else builds it.
"""

import os
import re
import subprocess
from pathlib import Path

import pytest

import yonk

CRATE = Path(__file__).resolve().parents[1]
REPO = CRATE.parents[1]


def yonk_bin():
    env = os.environ.get("YONK_BIN")
    if env:
        return env
    for profile in ("debug", "release"):
        exe = REPO / "target" / profile / "yonk"
        if exe.is_file():
            return str(exe)
    subprocess.run(["cargo", "build", "-q", "-p", "yonk"], cwd=REPO, check=True)
    return str(REPO / "target" / "debug" / "yonk")


def cli_merge(tmp_path, base, ours, theirs, path):
    """`yonk merge` on temp files; returns (text, exit code)."""
    files = {}
    for name, text in (("base", base), ("ours", ours), ("theirs", theirs)):
        files[name] = tmp_path / name
        files[name].write_bytes(text.encode())
    out = tmp_path / "out"
    proc = subprocess.run(
        [yonk_bin(), "merge", "--conflict-style", "merge", "-o", str(out),
         str(files["base"]), str(files["ours"]), str(files["theirs"]), path],
        cwd=tmp_path,
        env={**os.environ, "YONK_STATS": "0"},
        capture_output=True,
    )
    assert proc.returncode in (0, 1), proc.stderr.decode()
    return out.read_bytes().decode(), proc.returncode


def readme_example():
    """Run the first ```python block of README.md; return its namespace."""
    readme = (CRATE / "README.md").read_text()
    block = re.search(r"```python\n(.*?)```", readme, re.S).group(1)
    ns = {}
    exec(compile(block, "README.md", "exec"), ns)  # noqa: S102 (our own README)
    return ns


def test_readme_example_matches_cli(tmp_path):
    """Merges the README example; the text is byte-identical to `yonk merge`."""
    ns = readme_example()
    result = ns["result"]
    assert result.clean and result.conflicts == 0
    assert result.strategy == "entity"
    for name in ("greet", "bye", "welcome"):
        assert f"def {name}(name):" in result.text
    text, code = cli_merge(tmp_path, ns["base"], ns["ours"], ns["theirs"], "greetings.py")
    assert (text, code) == (result.text, 0)


CASES = {
    # Both sides edit the same function: a conflict, with identical markers.
    "conflict": ("def f():\n    return 1\n", "def f():\n    return 2\n",
                 "def f():\n    return 3\n", "app.py"),
    # Unsupported language: the line-merge fallback.
    "line_fallback": ("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n", "notes.txt"),
    # A side with a syntax error: still the line fallback, never an exception.
    "parse_error": ("x = 1\n", "x = (\n", "x = 1\ny = 2\n", "m.py"),
    "typescript": ("function a() { return 1; }\n\nfunction b() { return 2; }\n",
                   "function a() { return 10; }\n\nfunction b() { return 2; }\n",
                   "function a() { return 1; }\n\nfunction b() { return 20; }\n",
                   "src/x.ts"),
}


@pytest.mark.parametrize("case", sorted(CASES))
def test_merge_matches_cli(tmp_path, case):
    base, ours, theirs, path = CASES[case]
    result = yonk.merge(base, ours, theirs, path)
    text, code = cli_merge(tmp_path, base, ours, theirs, path)
    assert result.text == text
    assert result.clean == (code == 0)
    if not result.clean:
        assert "<<<<<<<" in result.text and result.conflicts >= 1


def test_parse_entities():
    src = "import os\n\n\nclass C:\n    def m(self):\n        pass\n\n\ndef f():\n    pass\n"
    entities = yonk.parse_entities(src, "m.py")
    pairs = [(e.kind, e.name) for e in entities]
    assert ("class", "C") in pairs and ("function", "f") in pairs
    data = src.encode()
    for e in entities:
        assert data[e.start:e.end].decode() == e.text


@pytest.mark.parametrize(
    "call",
    [
        lambda: yonk.parse_entities("x = 1\n", "notes.txt"),   # unsupported language
        lambda: yonk.parse_entities("def f(:\n", "m.py"),       # syntax error
        lambda: yonk.parse_entities("x = 1\n", ""),             # empty path
        lambda: yonk.merge("a\n", "b\n", "c\n", ""),            # empty path
    ],
    ids=["unsupported", "syntax", "parse-empty-path", "merge-empty-path"],
)
def test_bad_input_raises_value_error(call):
    with pytest.raises(ValueError):
        call()
