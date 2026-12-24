#!/usr/bin/env python3
"""Rebuild the tables of bench/landing/public/README.md from data/. Offline.

    python3 -I report.py           write the tables between the README's marks
    python3 -I report.py --check   exit 1 if they are not up to date

Every number comes from measure.py's `compute`. A missing file, or one that
doesn't match repos.toml, is an error: no repo is ever left out quietly.
"""

import argparse
import sys
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

import measure  # noqa: E402

BASELINE = HERE.parent / "baseline-yonk.json"
START, END = "<!-- tables:start (report.py writes this part) -->", "<!-- tables:end -->"
TOO_FEW = "too few to compare"
HEAD = ["Repo", "Days", "Merged PRs", "Main commits counted", "Red, failing tests", "Time to green, median",
        "Time to green, longest", "Never green again", "Without a result", "Ready to merged, median",
        "Ready to merged, p90"]


def read_config(root: Path) -> dict:
    with open(root / "repos.toml", "rb") as f:
        return tomllib.load(f)


def data_path(root: Path, repo: str) -> Path:
    return root / "data" / (repo.replace("/", "-") + ".json")


def load(root: Path, cfg: dict) -> list[dict]:
    """The saved history of each repo, in the order of repos.toml."""
    missing = [r["name"] for r in cfg["repo"] if not data_path(root, r["name"]).exists()]
    if missing:
        raise measure.MeasureError(f"no saved history for {', '.join(missing)}: run collect.py")
    out = []
    for r in cfg["repo"]:
        path = data_path(root, r["name"])
        data = measure.load(path)
        want = {"repo": r["name"], "since": f"{cfg['since']}T00:00:00Z", "until": f"{cfg['until']}T00:00:00Z",
                "workflows": [f".github/workflows/{r['workflow']}"]}
        for k, v in want.items():
            if data[k] != v:
                raise measure.MeasureError(f"{path}: {k} is {data[k]!r}, but repos.toml says {v!r}")
        out.append(data)
    return out


def table(head: list[str], rows: list[list], right_from: int) -> list[str]:
    align = ["---" if i < right_from else "--:" for i in range(len(head))]
    return ["| " + " | ".join(head) + " |", "|" + "|".join(align) + "|",
            *("| " + " | ".join(map(str, r)) + " |" for r in rows)]


def numbers(m: dict) -> list[str]:
    """One row under HEAD. A number that doesn't exist is n/a, never 0."""
    first = [m["repo"], measure.num(m["days"]), str(m["merged_prs"])]
    if not m["enough"]:
        return first + [TOO_FEW] + [""] * (len(HEAD) - len(first) - 1)
    tests, runner, wait = m["main"]["tests"], m["main"]["runner"], m["wait"]
    none = tests["commits"] is None  # no required run on main ended

    def commits(g: dict) -> str:
        return "n/a" if none else f"{g['commits']} ({measure.pct(g['share'])})"

    return first + [str(m["main"]["commits"]), commits(tests), measure.dur(tests["median"]),
                    measure.dur(tests["longest"]), "n/a" if none else str(len(tests["still_red"])),
                    commits(runner), measure.dur(wait["median"]), measure.dur(wait["p90"])]


def render(cfg: dict, histories: list[dict], baseline: dict) -> str:
    queued = [sum(r["event"] == "merge_group" for r in d["runs"]) for d in histories]
    used = sum(map(bool, queued))
    picks = [[r["name"], r["lang"], f"`{r['workflow']}`", r["why"], n] for r, n in zip(cfg["repo"], queued)]
    seen = (f"{used} of the {len(queued)} repos had merge queue runs in the period." if used else
            "No repo had a merge queue run in the period, so these numbers say nothing about queues.")
    own = measure.compute(baseline)
    return "\n".join([
        "## The repos", "",
        *table(["Repo", "Language", "Workflow counted", "Why picked", "Merge queue runs seen"], picks, 4), "", seen, "",
        f"## How their pull requests landed, {cfg['since']} to {cfg['until']}", "",
        *table(HEAD, [numbers(measure.compute(d)) for d in histories], 1), "",
        "## Our own repo, for comparison", "",
        f"{measure.num(own['days'])} days from {own['since'][:10]} to {own['until'][:10]}, not the same period as above; "
        f"job times from a sample of {len(baseline['sample'])} runs, not {cfg['job_sample']}.", "",
        *table(HEAD, [numbers(own)], 1)])


def splice(readme: str, tables: str) -> str:
    head, rest = readme.split(START, 1)
    return f"{head}{START}\n\n{tables}\n\n{END}{rest.split(END, 1)[1]}"


def main(argv: list[str], root: Path = HERE) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--check", action="store_true", help="exit 1 if the README is not up to date")
    a = ap.parse_args(argv)
    path = root / "README.md"
    old = path.read_text(encoding="utf-8")
    try:
        cfg = read_config(root)
        new = splice(old, render(cfg, load(root, cfg), measure.load(BASELINE)))
    except measure.MeasureError as e:
        print(f"report.py: {e}", file=sys.stderr)
        return 1
    if a.check:
        if new != old:
            print(f"{path} is not up to date: run report.py", file=sys.stderr)
        return int(new != old)
    path.write_text(new, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
