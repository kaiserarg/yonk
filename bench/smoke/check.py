#!/usr/bin/env python3
"""Check `yonk bench --json` results against bench/smoke/thresholds.toml.

    check.py [--thresholds FILE] REPO=RESULT.json ...   # exit 0 pass, 1 fail, 2 bad input
    check.py [--thresholds FILE] --repos                # pinned repos, tab-separated:
                                                        # name, url, head, limit

A repo fails when its `summary.conflicts_added` is above `max_added`, or when
a known false clean merge reappears: a merge whose hash starts with the
listed commit has the listed file among the conflicts Yonk removed
(`merges[].removed_vs_human[].path`), i.e. Yonk merged that file cleanly again.

Caught breaks (`summary.caught_breaks`: files git merged cleanly into a
broken reference and Yonk rightly conflicted on, `merges[].caught_break_files`)
are not conflicts added: they are listed and allowed, up to the optional
`max_caught_breaks` (no limit when absent). A document from a `yonk bench`
without the field counts 0 caught breaks.
Standard library only (Python 3.11+).
"""

from __future__ import annotations

import argparse
import json
import sys
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEFAULT_THRESHOLDS = HERE / "thresholds.toml"


class BadInput(Exception):
    """A thresholds or result file that can't be used."""


def load_thresholds(path: Path) -> dict:
    try:
        data = tomllib.loads(path.read_text())
    except (OSError, tomllib.TOMLDecodeError) as e:
        raise BadInput(f"{path}: {e}") from e
    max_added = data.get("max_added")
    if not isinstance(max_added, int) or max_added < 0:
        raise BadInput(f"{path}: max_added must be a non-negative integer")
    max_caught = data.get("max_caught_breaks")
    if max_caught is not None and (not isinstance(max_caught, int) or max_caught < 0):
        raise BadInput(f"{path}: max_caught_breaks must be a non-negative integer")
    for r in data.get("repo", []):
        for key in ("name", "url", "head", "limit"):
            if key not in r:
                raise BadInput(f"{path}: a [[repo]] has no {key}")
    for f in data.get("false_clean", []):
        for key in ("repo", "commit", "file"):
            if not isinstance(f.get(key), str) or not f[key]:
                raise BadInput(f"{path}: a [[false_clean]] has no {key}")
    return data


def check_summary(repo: str, doc: dict, thresholds: dict) -> list[str]:
    """The failures for one repo's `yonk bench --json` document (empty: pass)."""
    try:
        added = doc["summary"]["conflicts_added"]
        merges = doc.get("merges", [])
    except (KeyError, TypeError) as e:
        raise BadInput(f"{repo}: not a `yonk bench --json` document ({e})") from e
    if not isinstance(added, int):
        raise BadInput(f"{repo}: summary.conflicts_added is not an integer")
    caught = caught_breaks(repo, doc)
    failures = []
    if added > thresholds["max_added"]:
        added_in = [
            f"{m.get('commit', '?')[:12]} "
            + ", ".join(
                f
                for f in m.get("yonk_conflicted_files", [])
                if f not in m.get("git_conflicted_files", [])
                and f not in m.get("caught_break_files", [])
            )
            for m in merges
            if m.get("conflicts_added", 0) > 0
        ]
        failures.append(
            f"{added} conflicts added (max {thresholds['max_added']})"
            + "".join(f"\n    {line}" for line in added_in)
        )
    max_caught = thresholds.get("max_caught_breaks")
    if max_caught is not None and caught > max_caught:
        failures.append(
            f"{caught} caught breaks (max {max_caught})"
            + "".join(f"\n    {line}" for line in caught_break_lines(doc))
        )
    for known in thresholds.get("false_clean", []):
        if known["repo"] != repo:
            continue
        for m in merges:
            commit = m.get("commit", "")
            if not (commit.startswith(known["commit"]) or known["commit"].startswith(commit or "\0")):
                continue
            if any(r.get("path") == known["file"] for r in m.get("removed_vs_human", [])):
                failures.append(
                    f"known false clean merge reappeared: {known['commit']} {known['file']}"
                    + (f" ({known['bead']})" if known.get("bead") else "")
                )
    return failures


def caught_breaks(repo: str, doc: dict) -> int:
    """`summary.caught_breaks`, 0 when absent (a bench from before the field)."""
    caught = doc["summary"].get("caught_breaks", 0)
    if not isinstance(caught, int) or caught < 0:
        raise BadInput(f"{repo}: summary.caught_breaks is not a non-negative integer")
    return caught


def caught_break_lines(doc: dict) -> list[str]:
    """`<commit12> <file>, ...` for each merge with caught breaks."""
    return [
        f"{m.get('commit', '?')[:12]} {', '.join(m['caught_break_files'])}"
        for m in doc.get("merges", [])
        if m.get("caught_break_files")
    ]


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--thresholds", type=Path, default=DEFAULT_THRESHOLDS)
    ap.add_argument("--repos", action="store_true", help="print the pinned repos and exit")
    ap.add_argument("results", nargs="*", metavar="REPO=RESULT.json")
    args = ap.parse_args(argv)
    try:
        thresholds = load_thresholds(args.thresholds)
        if args.repos:
            for r in thresholds.get("repo", []):
                print(f"{r['name']}\t{r['url']}\t{r['head']}\t{r['limit']}")
            return 0
        if not args.results:
            raise BadInput("no results given (REPO=RESULT.json)")
        failed = False
        for item in args.results:
            repo, sep, path = item.partition("=")
            if not sep or not repo or not path:
                raise BadInput(f"{item!r}: expected REPO=RESULT.json")
            try:
                doc = json.loads(Path(path).read_text())
            except (OSError, json.JSONDecodeError) as e:
                raise BadInput(f"{path}: {e}") from e
            failures = check_summary(repo, doc, thresholds)
            if failures:
                failed = True
                for f in failures:
                    print(f"FAIL {repo}: {f}")
            else:
                s = doc["summary"]
                print(
                    f"ok   {repo}: {s.get('merges', '?')} merges, "
                    f"{s.get('conflicts_removed', '?')} removed, {s['conflicts_added']} added, "
                    f"{caught_breaks(repo, doc)} caught breaks"
                )
                for line in caught_break_lines(doc):
                    print(f"     caught break: {line}")
        return 1 if failed else 0
    except BadInput as e:
        print(f"check.py: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
