# Merge time cost of the repeated-key check on large Python files

Bead yonk-05k4l, measured 2026-12-29 at commit `c09983ce9`. The check (bead
yonk-kzrpo) refuses a clean merge in which both sides added one key to a dict,
or one keyword argument to a call, inside a function.

**On a 6,357-line module the check adds about 30 ms to a merge of about 125 ms,
and about 50 ms to one of 150 ms when both sides changed 78 methods. The cost
grows with the size of the syntax tree: on one dict just under the 1 MiB file
limit it adds 0.4 s, and 1.7 s if the file already repeats a key.**

| Case | Lines | KB | Checks | Time in check, ms | Without, ms | With, ms | Difference |
|---|--:|--:|--:|--:|--:|--:|--:|
| _pydecimal.py, 1 method changed by both | 6,357 | 222 | 2 | 26.9 | 126.1 | 161.4 | +35.2 (+28%) |
| _pydecimal.py, 10 methods changed by both | 6,357 | 222 | 11 | 30.6 | 123.3 | 155.5 | +32.2 (+26%) |
| _pydecimal.py, 78 methods changed by both | 6,357 | 222 | 79 | 52.9 | 150.8 | 199.4 | +48.7 (+32%) |
| pydoc_data/topics.py, one dict | 13,902 | 548 | 2 | 10.6 | 96.9 | 115.1 | +18.2 (+19%) |
| function returning a 1000-entry dict | 1,003 | 23 | 2 | 8.9 | 12.5 | 23.1 | +10.6 (+85%) |
| function returning a 10000-entry dict | 10,003 | 251 | 2 | 107.7 | 78.8 | 186.5 | +107.6 (+137%) |
| function returning a 36000-entry dict | 36,003 | 962 | 2 | 448.9 | 373.1 | 801.2 | +428.2 (+115%) |
| function returning a 50000-entry dict | 50,003 | 1,345 | 0 | 0.0 | 29.6 | 31.1 | +1.6 (+5%) |
| 10000-entry dict, a key repeated in base | 10,005 | 251 | 2 | 434.6 | 106.2 | 518.1 | +411.9 (+388%) |
| 36000-entry dict, a key repeated in base | 36,005 | 962 | 2 | 1750.0 | 397.5 | 2113.3 | +1715.8 (+432%) |

A second full run gave the same picture:

| Case | With minus without, run 1 | Run 2 |
|---|--:|--:|
| _pydecimal.py, 1 method changed by both | +35.2 (+28%) | +27.2 (+22%) |
| _pydecimal.py, 10 methods changed by both | +32.2 (+26%) | +28.4 (+24%) |
| _pydecimal.py, 78 methods changed by both | +48.7 (+32%) | +45.6 (+31%) |
| pydoc_data/topics.py, one dict | +18.2 (+19%) | +17.3 (+18%) |
| function returning a 1000-entry dict | +10.6 (+85%) | +9.8 (+76%) |
| function returning a 10000-entry dict | +107.6 (+137%) | +113.8 (+113%) |
| function returning a 36000-entry dict | +428.2 (+115%) | +422.3 (+109%) |
| function returning a 50000-entry dict | +1.6 (+5%) | +0.7 (+3%) |
| 10000-entry dict, a key repeated in base | +411.9 (+388%) | +414.2 (+334%) |
| 36000-entry dict, a key repeated in base | +1715.8 (+432%) | +1719.2 (+407%) |

- **With** is `yonk merge` from a release build. **Without** is the same commit
  with the Python rules of the check turned off (below), so the difference is the
  dict check and the keyword-argument check together. Every case merges cleanly
  and both builds write the same bytes.
- Each time is the median of 30 runs of the whole `yonk merge` process, the two
  builds alternating, after one uncounted round.
- **Checks** is how often the check ran in one merge, and **time in check** the
  median over 7 runs of a third build that times it.
- The `_pydecimal.py` cases add one line holding a `dict(...)` call near the top
  of each changed method (ours) and one holding a dict near its end (theirs).

## Where the time goes

- The check runs on each definition that both sides changed and that merged
  cleanly, and again on the whole merged file. In `_pydecimal.py` the run on the
  whole file is nearly all of it: about 27 ms, against about 1 ms for a 6 KB
  definition. More methods changed by both add little.
- Each run parses its text itself. When the merged text repeats no key, that is
  the only parse. When it repeats one, base, ours and theirs are parsed too, to
  see whether an input already did: four parses instead of one, which is the
  last two rows.
- The tree's size matters more than the file's. `pydoc_data/topics.py` is 548 KB
  of mostly long strings and costs less than the 251 KB dict of 10,000 entries.
- In a file that is one function, the definition and the file are the same text,
  and it is checked twice.
- Above 1 MiB (`max_file_bytes`) Yonk merges by line and the check does not run:
  the 50,000-entry row.

These are one machine's numbers, taken while other builds and tests could run on
it (load average 3 to 5 on 4 CPUs). Read differences of a few milliseconds as
noise.

## Machine

Shared cloud container: 4 vCPUs, Intel Xeon at 2.10 GHz, 15 GB of memory, Linux
6.18.44, git 2.43.0, cargo 1.101.0, Python 3.13.18 (its standard library is the
source of `_pydecimal.py` and `pydoc_data/topics.py`).

## Commands

In `yonk/`, build the three binaries with `cargo build --release -p yonk`,
copying `target/release/yonk` aside after each:

1. **With:** the commit as it is.
2. **Without:** in `crates/yonk-core/src/merge/local_literal.rs`, change the arm
   `Language::Python => Some(&python::RULES)` of `rules` to
   `Language::Python => None`.
3. **Timed:** on the unchanged commit, rename `doubled` in the same file to
   `doubled_timed` and add this in its place:

```rust
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    let start = std::time::Instant::now();
    let found = doubled_timed(lang, texts, merged);
    if lang == Language::Python {
        eprintln!("REPKEY {} {} {}", start.elapsed().as_nanos(), merged.len(), found);
    }
    found
}
```

Then save this as `measure.py` and run
`python3 -I measure.py EMPTY_DIR WITH WITHOUT TIMED` with absolute paths:

```python
"""Time `yonk merge` on large Python files with and without the repeated-key check.

Run: python3 -I measure.py WORKDIR WITH_BINARY WITHOUT_BINARY TIMED_BINARY [RUNS]
"""
import ast, os, statistics, subprocess, sys, sysconfig, time

work, with_, without, timed = sys.argv[1:5]
runs = int(sys.argv[5]) if len(sys.argv) > 5 else 30
lib = sysconfig.get_paths()["stdlib"]


def functions(src, limit):
    """Edit up to `limit` methods: ours adds a line at the top, theirs at the end."""
    found = []
    for node in ast.walk(ast.parse(src)):
        if isinstance(node, ast.ClassDef):
            for f in node.body:
                if isinstance(f, ast.FunctionDef) and len(f.body) >= 4:
                    first = f.body[1]  # after the docstring or first statement
                    last = f.body[-1]
                    if last.lineno - first.lineno >= 4:
                        found.append((first.lineno - 1, last.lineno - 1, first.col_offset))
    found.sort()
    found = found[:limit]
    lines = src.splitlines(True)
    ours, theirs = list(lines), list(lines)
    for first, last, col in reversed(found):
        ours.insert(first, " " * col + "_ours = dict(a=1, b=2)\n")
        theirs.insert(last, " " * col + "_theirs = {'a': 1, 'b': 2}\n")
    return "".join(ours), "".join(theirs), len(found)


def literal(entries, extra=""):
    body = "".join(f"        'key_{i}': {i},\n" for i in range(entries))
    return f"def settings():\n    return {{\n{extra}{body}    }}\n"


def insert(src, at, line):
    lines = src.splitlines(True)
    lines.insert(at if at >= 0 else len(lines) + at, line)
    return "".join(lines)


def cases():
    dec = open(os.path.join(lib, "_pydecimal.py")).read()
    for n in (1, 10, 1000):
        ours, theirs, got = functions(dec, n)
        yield f"_pydecimal.py, {got} methods changed by both", dec, ours, theirs
    topics = open(os.path.join(lib, "pydoc_data", "topics.py")).read()
    start = topics.index("topics = {")
    head = start + len("topics = {")
    ours = topics[:head] + "'aaa_ours': 'x',\n          " + topics[head:]
    end = topics.rindex("}")
    theirs = topics[:end] + " 'zzz_theirs': 'y',\n" + topics[end:]
    yield "pydoc_data/topics.py, one dict", topics, ours, theirs
    for entries in (1000, 10000, 36000, 50000):
        base = literal(entries)
        ours = insert(base, 2, "        'ours': 1,\n")
        theirs = insert(base, -1, "        'theirs': 2,\n")
        yield f"function returning a {entries}-entry dict", base, ours, theirs
    base = literal(10000, "        'old': 0,\n        'old': 0,\n")
    ours = insert(base, 4, "        'ours': 1,\n")
    theirs = insert(base, -1, "        'theirs': 2,\n")
    yield "10000-entry dict, a key repeated in base", base, ours, theirs
    base = literal(36000, "        'old': 0,\n        'old': 0,\n")
    ours = insert(base, 4, "        'ours': 1,\n")
    theirs = insert(base, -1, "        'theirs': 2,\n")
    yield "36000-entry dict, a key repeated in base", base, ours, theirs


def run(binary, name, env=None):
    cmd = [binary, "merge", "-o", "out.py", "base.py", "ours.py", "theirs.py", "m.py"]
    start = time.perf_counter()
    p = subprocess.run(cmd, cwd=work, capture_output=True, env=env)
    return time.perf_counter() - start, p


env = {"PATH": os.environ["PATH"], "HOME": work, "GIT_CONFIG_NOSYSTEM": "1"}
print("| Case | Lines | KB | Checks | Time in check, ms | Without, ms | With, ms | Difference |")
print("|---|--:|--:|--:|--:|--:|--:|--:|")
spread = []
for name, base, ours, theirs in cases():
    for f, text in (("base.py", base), ("ours.py", ours), ("theirs.py", theirs)):
        open(os.path.join(work, f), "w").write(text)
    outputs = {}
    inside = []
    for _ in range(7):
        _, p = run(timed, name, env)
        assert p.returncode == 0, (name, p.returncode, p.stderr[-500:])
        calls = [l.split() for l in p.stderr.decode().splitlines() if l.startswith("REPKEY")]
        inside.append(sum(int(c[1]) for c in calls) / 1e6)
    times = {with_: [], without: []}
    for i in range(runs + 1):
        for b in (with_, without) if i % 2 else (without, with_):
            t, p = run(b, name, env)
            assert p.returncode == 0, (name, p.returncode, p.stderr[-500:])
            outputs[b] = open(os.path.join(work, "out.py")).read()
            if i:  # the first round warms the cache
                times[b].append(t * 1000)
    assert outputs[with_] == outputs[without], name
    w, wo = statistics.median(times[with_]), statistics.median(times[without])
    print(
        f"| {name} | {base.count(chr(10)):,} | {len(base) // 1024:,} | {len(calls)} "
        f"| {statistics.median(inside):.1f} | {wo:.1f} | {w:.1f} | {w - wo:+.1f} ({(w - wo) / wo:+.0%}) |",
        flush=True,
    )
    q = lambda xs: statistics.quantiles(xs, n=4)
    spread.append(f"{name}: without {q(times[without])[0]:.1f}-{q(times[without])[2]:.1f}, with {q(times[with_])[0]:.1f}-{q(times[with_])[2]:.1f}")
print("\nMiddle half of the runs, ms:", *spread, sep="\n")
```
