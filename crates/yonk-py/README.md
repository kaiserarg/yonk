# yonk-core (Python)

In-process Python bindings for [Yonk](https://github.com/kaiserarg/yonk), the
entity-level (function by function) merge engine, for Python agent harnesses
such as OpenHands and SWE-agent. This is the library; the `yonk` command line
tool is a separate package.

```bash
cd crates/yonk-py && maturin develop   # `pip install yonk-core` once it is on PyPI
```

## Example

Two agents each add a function at the end of the same file. Git's line
merge conflicts there, because both insertions land at the same spot; Yonk
keeps both functions:

```python
import yonk

base = """def greet(name):
    return "Hello " + name
"""
ours = base + """

def bye(name):
    return "Bye " + name
"""
theirs = base + """

def welcome(name):
    return "Welcome " + name
"""

result = yonk.merge(base, ours, theirs, "greetings.py")
assert result.clean, result.text
print(result.text)        # greet, bye and welcome, no conflict markers
print(result.strategy)    # "entity"

for entity in yonk.parse_entities(result.text, "greetings.py"):
    print(entity.kind, entity.name)   # function greet / bye / welcome
```

`yonk.merge(base, ours, theirs, path)` returns a `MergeResult` with `text`,
`conflicts` (0 when clean), `clean` and `strategy`. It gives the same text as
the `yonk merge` git driver with default settings, and like the driver it
falls back to a line merge for languages it can't parse. `path` picks the
language; an empty path raises `ValueError`.

`yonk.parse_entities(text, path)` returns the named top-level entities
(`kind`, `name`, `text`, and `start`/`end` as UTF-8 byte offsets). It raises
`ValueError` for an unsupported language or source with a syntax error.

## Tests

```bash
cd crates/yonk-py
python -m venv .venv && . .venv/bin/activate
pip install maturin pytest && maturin develop
cargo build -p yonk          # the CLI the tests compare against
pytest tests
```

CI does this in `.github/workflows/python.yml` on every PR or agent branch
that touches `crates/yonk-py` (or core, the CLI, or the lockfile): one job
runs it after `maturin develop`, and the `wheel` job builds the wheel with
maturin, installs it into a clean venv and runs this whole suite from outside
the checkout, so it tests what users install.

## Releases

`.github/workflows/pypi.yml` runs on every release tag `v<version>`: it builds
one abi3 wheel (CPython 3.9+) per platform with maturin (Linux x86_64 and
aarch64 manylinux, macOS x86_64 and arm64, Windows x64) plus an sdist,
installs the native wheels into a clean Python and runs
`tests/smoke_wheel.py`, and, for a stable tag only, publishes them to PyPI as
`yonk-core` with trusted publishing (no API token). Pre-release tags build
and test but publish nothing.

One-time setup, by a maintainer: on pypi.org add a (pending) trusted
publisher for `yonk-core` (owner `kaiserarg`, repository `yonk`, workflow
`pypi.yml`, environment `pypi`), create the `pypi` environment in the
repository settings, and set the repository variable `PYPI_TRUSTED_PUBLISHER`
to `true`. Until then the publish job is skipped.
