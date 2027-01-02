#!/usr/bin/env python3
"""Build the Yonk project site into site/dist/ (or --out DIR).

Offline and dependency-free: Python 3 standard library only. Run it through
site/build.sh. Inputs, all checked in:

- site/src/          layout.html (every page's frame), pages/, CSS, JS, favicon
- site/hero/         the three-way merge shown in the hero (base, ours, theirs,
                     and the real git and yonk results; test_site.py re-runs both)
- site/data/         what `yonk demo` prints (demo.txt; test_site.py re-runs it)
                     and the agent-PR comparison (agent-prs.json, transcribed
                     from docs/BENCHMARK.md), and the terminal output of
                     the Checks and Tools pages (sessions.json, recorded by
                     sessions.py)
- docs/*.md, integrations/README.md  the pages under docs/ (see DOCS below)
- bench/latest.json  the benchmark run docs/BENCHMARK.md's headline table shows
- docs/social/social-preview.png, llms.txt, llms-full.txt
- site/playground/   the browser playground, copied to playground/ and linked
                     from the page once site/playground/build.sh has written
                     its WebAssembly bundle (pkg/). Without the bundle the page
                     has no playground link; --require-playground fails instead.
"""

from __future__ import annotations

import argparse
import difflib
import html
import json
import re
import shutil
import sys
from pathlib import Path

SITE = Path(__file__).resolve().parent
sys.path.insert(0, str(SITE))

import mdlite  # noqa: E402

ROOT = SITE.parent
REPO_URL = "https://github.com/kaiserarg/yonk"
SITE_URL = "https://kaiserarg.github.io/yonk/"

BENCH = ROOT / "bench" / "latest.json"
COPIED = (
    (SITE / "src" / "style.css", "style.css"),
    (SITE / "src" / "site.js", "site.js"),
    (SITE / "src" / "theme.js", "theme.js"),
    *((SITE / "src" / "fonts" / f, f"fonts/{f}")
      for f in ("instrument-sans.woff2", "commit-mono-400.woff2", "commit-mono-700.woff2", "LICENSE.txt")),
    (SITE / "src" / "favicon.svg", "favicon.svg"),
    (SITE / "src" / "flock.svg", "flock.svg"),
    (ROOT / "docs" / "social" / "social-preview.png", "social-preview.png"),
    (ROOT / "llms.txt", "llms.txt"),
    (ROOT / "llms-full.txt", "llms-full.txt"),
)
PLAYGROUND = SITE / "playground"
PLAYGROUND_FILES = ("index.html", "playground.css", "playground.js", "examples.js", "share.js",
                    "pkg/yonk_wasm.js", "pkg/yonk_wasm_bg.wasm")
SUMMARY_KEYS = (
    "merges",
    "git_conflicts",
    "yonk_conflicts",
    "conflicts_removed",
    "git_conflicted_merges",
    "yonk_conflicted_merges",
)


class BuildError(Exception):
    pass


def esc(text: str) -> str:
    return html.escape(text, quote=True)


def fmt(n: int) -> str:
    return f"{n:,}"


# ---------------------------------------------------------------- hero


def _added_blocks(base: list[str], side: list[str]) -> list[list[str]]:
    """Runs of lines the side inserted or rewrote, blank edges trimmed."""
    blocks = []
    sm = difflib.SequenceMatcher(a=base, b=side, autojunk=False)
    for tag, _i1, _i2, j1, j2 in sm.get_opcodes():
        if tag in ("insert", "replace"):
            block = side[j1:j2]
            while block and not block[0].strip():
                block = block[1:]
            while block and not block[-1].strip():
                block = block[:-1]
            if block:
                blocks.append(block)
    return blocks


def render_code(lines: list[str], classes: list[str]) -> str:
    out = []
    for line, cls in zip(lines, classes):
        cls_attr = f"line {cls}".strip()
        out.append(f'<span class="{cls_attr}">{esc(line) or " "}</span>')
    return "".join(out)


def classify_result(lines, ours_blocks, theirs_blocks) -> list[str]:
    classes = [""] * len(lines)
    side = None  # inside a conflict: "add-ours" or "add-theirs"
    i = 0
    while i < len(lines):
        line = lines[i]
        if line.startswith("<<<<<<<"):
            classes[i], side = "marker", "add-ours"
        elif line.startswith("=======") and side:
            classes[i], side = "marker", "add-theirs"
        elif line.startswith(">>>>>>>"):
            classes[i], side = "marker", None
        elif side:
            classes[i] = side
        else:
            for blocks, cls in ((ours_blocks, "add-ours"), (theirs_blocks, "add-theirs")):
                hit = next((b for b in blocks if lines[i : i + len(b)] == b), None)
                if hit:
                    for k in range(len(hit)):
                        classes[i + k] = cls
                    i += len(hit)
                    break
            else:
                i += 1
            continue
        i += 1
    return classes


def hero() -> dict[str, str]:
    def read(name: str) -> list[str]:
        path = SITE / "hero" / name
        try:
            return path.read_text(encoding="utf-8").rstrip("\n").split("\n")
        except OSError as e:
            raise BuildError(f"cannot read {path}: {e}") from e

    base, ours, theirs = read("base.ts"), read("ours.ts"), read("theirs.ts")
    ours_b, theirs_b = _added_blocks(base, ours), _added_blocks(base, theirs)
    git, yonk = read("git.ts"), read("yonk.ts")
    return {
        "HERO_OURS": render_code(ours, classify_result(ours, ours_b, [])),
        "HERO_THEIRS": render_code(theirs, classify_result(theirs, [], theirs_b)),
        "HERO_GIT": render_code(git, classify_result(git, ours_b, theirs_b)),
        "HERO_YONK": render_code(yonk, classify_result(yonk, ours_b, theirs_b)),
    }


# ---------------------------------------------------------------- demo

DEMO_ROW = re.compile(r"  (agent-\d+)\s+(\S+)\s+(.+?)\s{2,}(ok clean|x \d+ conflicts?)\s{2,}"
                      r"(ok clean|x \d+ conflicts?|! clean, \d+ warnings?)\s{2,}\d+ / \d+$")


def demo_rows(text: str) -> str:
    """The table `yonk demo` prints, as HTML rows. The one merge Yonk warns
    about is the one Git merged silently."""
    out = []
    for line in text.splitlines():
        m = DEMO_ROW.match(line)
        if not m:
            continue
        agent, file, change, git, yonk = m.groups()
        warned = yonk.startswith("!")
        git_cell = ('<td><span class="badge bad">Conflict</span></td>' if git.startswith("x")
                    else '<td><span class="badge missed">Broken, silent</span></td>' if warned else "<td>Clean</td>")
        yonk_cell = ('<td><span class="badge bad">Conflict</span></td>' if yonk.startswith("x")
                     else '<td><span class="badge ok">Flagged</span></td>' if warned else "<td>Clean</td>")
        what = re.sub(r"[\w$]+\(\)|(?<=rename )\w+|(?<=-> )\w+|(?<=calls )\w+",
                      lambda w: f"<code>{w.group()}</code>", change.lstrip("+~ "))
        what = what.replace("->", "to").replace("rename ", "renames ", 1)
        if change.startswith("+"):
            what = "adds " + what
        out.append(f'<tr><th scope="row">{esc(agent.replace("agent-", "Agent "))}</th>'
                   f"<td>{what}</td>{git_cell}{yonk_cell}</tr>")
    if not out:
        raise BuildError("site/data/demo.txt has no table rows")
    return "\n      ".join(out)


# ----------------------------------------------------------- benchmark


def load_bench(path: Path | None = None) -> tuple[Path, dict]:
    path = path or BENCH
    try:
        return path, json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as e:
        raise BuildError(f"cannot read benchmark data {path}: {e}") from e


def bench_rows(data: dict) -> tuple[list[dict], dict]:
    """The repos that ran, and totals computed from them (checked against
    the file's own totals, so a typo in the data fails the build)."""
    rows = []
    for repo in data.get("repos", []):
        if repo.get("status", "ok") != "ok":
            continue
        s = repo.get("summary") or {}
        missing = [k for k in SUMMARY_KEYS if not isinstance(s.get(k), int)]
        if missing or not isinstance(repo.get("name"), str):
            raise BuildError(f"benchmark repo {repo.get('name')!r} lacks {missing or ['name']}")
        # Caught breaks (files git merged cleanly into a broken result, which
        # Yonk conflicts on) are wanted conflicts, not added ones.
        caught = s.get("caught_breaks", 0)
        if not isinstance(caught, int) or caught < 0:
            raise BuildError(f"{repo['name']}: caught_breaks is not a count")
        added = s["yonk_conflicts"] - s["git_conflicts"] + s["conflicts_removed"] - caught
        if added < 0 or ("conflicts_added" in s and s["conflicts_added"] != added):
            raise BuildError(f"{repo['name']}: conflict counts do not add up")
        rows.append({**s, "conflicts_added": added, "caught_breaks": caught, "name": repo["name"],
                     "url": repo.get("url", ""), "language": repo.get("language", ""),
                     "commit": repo.get("commit", "")})
    if not rows:
        raise BuildError("benchmark data has no repo with status ok")
    totals = {k: sum(r[k] for r in rows) for k in SUMMARY_KEYS + ("conflicts_added", "caught_breaks")}
    for k, v in (data.get("totals") or {}).items():
        if k in totals and v != totals[k]:
            raise BuildError(f"benchmark totals: {k} is {v} in the file but the repos sum to {totals[k]}")
    return rows, totals


def bench_table(rows: list[dict], totals: dict) -> str:
    def num(n: int, win: bool = False) -> str:
        cls = "num win" if win else "num"
        return f'<td class="{cls}">{fmt(n)}</td>'

    head = (
        '<div class="table-scroll" role="region" aria-labelledby="bench-caption" tabindex="0">'
        "<table>"
        '<caption id="bench-caption">Conflicted files and merges, Git line merge versus Yonk, per repository</caption>'
        "<thead><tr>"
        '<th scope="col">Repository</th>'
        '<th scope="col" class="num">Merges</th>'
        '<th scope="col" class="num">Git conflicts (files)</th>'
        '<th scope="col" class="num">Yonk conflicts (files)</th>'
        '<th scope="col" class="num">Removed by Yonk</th>'
        '<th scope="col" class="num">Added by Yonk</th>'
        '<th scope="col" class="num">Merges conflicted, Git / Yonk</th>'
        "</tr></thead><tbody>"
    )
    body = []
    for r in rows:
        name = esc(r["name"])
        if r["url"].startswith("https://"):
            name = f'<a href="{esc(r["url"])}">{name}</a>'
        meta = " ".join(x for x in (r["language"], f'at {r["commit"][:10]}' if r["commit"] else "") if x)
        meta_html = f' <span class="lang">{esc(meta)}</span>' if meta else ""
        body.append(
            f'<tr><th scope="row">{name}{meta_html}</th>'
            + num(r["merges"])
            + num(r["git_conflicts"])
            + num(r["yonk_conflicts"])
            + num(r["conflicts_removed"], r["conflicts_removed"] > 0)
            + num(r["conflicts_added"])
            + f'<td class="num">{fmt(r["git_conflicted_merges"])} / {fmt(r["yonk_conflicted_merges"])}</td>'
            + "</tr>"
        )
    t = totals
    foot = (
        f'</tbody><tfoot><tr><th scope="row">Total, {len(rows)} repositories</th>'
        + num(t["merges"])
        + num(t["git_conflicts"])
        + num(t["yonk_conflicts"])
        + num(t["conflicts_removed"])
        + num(t["conflicts_added"])
        + f'<td class="num">{fmt(t["git_conflicted_merges"])} / {fmt(t["yonk_conflicted_merges"])}</td>'
        + "</tr></tfoot></table></div>"
    )
    return head + "".join(body) + foot


# The kinds `yonk bench` reports (crates/yonk/src/bench/kinds.rs), in its order.
KINDS = ("code", "lockfile", "changelog", "config", "docs", "other")
KIND_FIELDS = ("git_conflicts", "removed", "added")


def _repo_by_kind(repo: dict) -> dict | None:
    """A repo's `by_kind` object: `summary.by_kind` (what `yonk bench`
    writes) or a top-level `by_kind`; None when the repo has neither."""
    s = repo.get("summary") or {}
    by_kind = s.get("by_kind", repo.get("by_kind"))
    if by_kind is None:
        return None
    if not isinstance(by_kind, dict):
        raise BuildError(f"{repo.get('name')!r}: by_kind is not an object")
    return by_kind


def by_kind_totals(data: dict) -> tuple[dict[str, dict[str, int]], int, int] | None:
    """Per-kind counts summed over the repos that ran: ({kind: {git_conflicts,
    removed, added}}, repos with by_kind, repos that ran). None when no repo
    has a by_kind breakdown. Each repo's kinds must add up to its own totals,
    so a typo in the data fails the build instead of showing wrong numbers."""
    sums: dict[str, dict[str, int]] = {}
    with_kinds = ran = 0
    for repo in data.get("repos", []):
        if repo.get("status", "ok") != "ok":
            continue
        ran += 1
        by_kind = _repo_by_kind(repo)
        if by_kind is None:
            continue
        with_kinds += 1
        name = repo.get("name")
        repo_sum = dict.fromkeys(KIND_FIELDS, 0)
        for kind, counts in by_kind.items():
            if not isinstance(counts, dict):
                raise BuildError(f"{name!r}: by_kind.{kind} is not an object")
            vals = {f: counts.get(f, 0) for f in KIND_FIELDS}
            if any(not isinstance(v, int) or isinstance(v, bool) or v < 0 for v in vals.values()):
                raise BuildError(f"{name!r}: by_kind.{kind} has a count that is not a whole number")
            if vals["removed"] > vals["git_conflicts"]:
                raise BuildError(f"{name!r}: by_kind.{kind} removed more conflicts than Git had")
            acc = sums.setdefault(kind, dict.fromkeys(KIND_FIELDS, 0))
            for f, v in vals.items():
                acc[f] += v
                repo_sum[f] += v
        s = repo.get("summary") or {}
        checks = (("git_conflicts", "git_conflicts"), ("removed", "conflicts_removed"))
        for field, key in checks:
            if isinstance(s.get(key), int) and repo_sum[field] != s[key]:
                raise BuildError(f"{name!r}: by_kind {field} sums to {repo_sum[field]}, but {key} is {s[key]}")
        # `added` per kind leaves out caught breaks, so it may be below the total.
        added = s.get("conflicts_added")
        if isinstance(added, int) and repo_sum["added"] > added:
            raise BuildError(f"{name!r}: by_kind added sums to {repo_sum['added']}, above conflicts_added {added}")
    if not with_kinds:
        return None
    order = [k for k in KINDS if k in sums] + sorted(k for k in sums if k not in KINDS)
    return {k: sums[k] for k in order}, with_kinds, ran


def by_kind_table(kinds: dict[str, dict[str, int]], with_kinds: int, ran: int) -> str:
    """The per-kind table, or "" when there is nothing to show. A kind
    with no conflicts at all is left out, except the five named ones."""
    rows = {k: c for k, c in kinds.items() if k in KINDS[:5] or any(c.values())}
    if not rows:
        return ""

    def num(n: int, win: bool = False) -> str:
        return f'<td class="{"num win" if win else "num"}">{fmt(n)}</td>'

    def pct(c: dict[str, int]) -> str:
        if not c["git_conflicts"]:
            return '<td class="num">-</td>'
        return f'<td class="num">{100.0 * c["removed"] / c["git_conflicts"]:.1f}%</td>'

    scope = (f"all {ran} repositories" if with_kinds == ran
             else f"the {with_kinds} of {ran} repositories that report it")
    out = [
        '<div class="table-scroll" role="region" aria-labelledby="kind-caption" tabindex="0">'
        "<table>"
        f'<caption id="kind-caption">Conflicted files by kind of file, Git line merge versus Yonk, summed over {esc(scope)}</caption>'
        "<thead><tr>"
        '<th scope="col">Kind of file</th>'
        '<th scope="col" class="num">Git conflicts (files)</th>'
        '<th scope="col" class="num">Removed by Yonk</th>'
        '<th scope="col" class="num">Share removed</th>'
        '<th scope="col" class="num">Added by Yonk</th>'
        "</tr></thead><tbody>"
    ]
    for kind, c in rows.items():
        out.append(
            f'<tr><th scope="row">{esc(kind)}</th>'
            + num(c["git_conflicts"]) + num(c["removed"], c["removed"] > 0) + pct(c) + num(c["added"])
            + "</tr>"
        )
    total = {f: sum(c[f] for c in rows.values()) for f in KIND_FIELDS}
    out.append(
        '</tbody><tfoot><tr><th scope="row">All kinds</th>'
        + num(total["git_conflicts"]) + num(total["removed"]) + pct(total) + num(total["added"])
        + "</tr></tfoot></table></div>"
    )
    return "".join(out)


def bar(parts: list[tuple[str, int]], whole: int) -> str:
    """One bar: (class, count) segments as shares of `whole`."""
    cells = "".join(f'<i class="{cls}" style="width:{100 * n / whole:.2f}%"></i>' if cls
                    else f'<i style="width:{100 * n / whole:.2f}%"></i>' for cls, n in parts if n)
    return cells


def kind_bars(data: dict) -> str:
    """Conflicts removed by kind of file, most conflicts first; "" without by_kind."""
    found = by_kind_totals(data)
    if not found:
        return ""
    names = {"code": "Source code", "lockfile": "Lockfiles", "changelog": "Changelogs",
             "config": "Config files", "docs": "Docs"}
    kinds = sorted(((k, c) for k, c in found[0].items() if k in names and c["git_conflicts"]),
                   key=lambda kc: -kc[1]["git_conflicts"])
    if not kinds:
        return ""
    most = kinds[0][1]["git_conflicts"]
    rows = []
    for kind, c in kinds:
        g, r = c["git_conflicts"], c["removed"]
        rows.append(f'<li><div class="label"><strong>{names[kind]}</strong><span>{fmt(r)} of {fmt(g)}</span></div>'
                    f'<div class="bar" style="width:{max(100 * g / most, 2):.2f}%">{bar([("", r)], g)}</div></li>')
    return f'<ul class="bars">{"".join(rows)}</ul>'


def agent_bars() -> str:
    """Yonk, weave and Mergiraf on the same agent pull requests, with the
    merges found wrong and those left unclear each in a color of their own, and
    Yonk's unclear ones named. Git is last: it left every one of these files."""
    d = json.loads((SITE / "data" / "agent-prs.json").read_text(encoding="utf-8"))
    most = max(t["removed"] for t in d["tools"])
    rows = []
    for t in d["tools"]:
        cls = "bar" if t["name"] == "Yonk" else "bar other"
        parts = [("", t["removed"] - t["wrong"] - t["unsure"]), ("wrong", t["wrong"]), ("unclear", t["unsure"])]
        wrong = f'{t["wrong"]} wrong' if t["wrong"] else "none found wrong"
        if t["unsure"]:
            wrong += f', {t["unsure"]} unclear'
        rows.append(f'<li><div class="label"><strong>{esc(t["name"])}</strong>'
                    f'<span>{t["removed"]} merged, {wrong}</span></div>'
                    f'<div class="{cls}">{bar(parts, most)}</div></li>')
    rows.append(git_row(d["files"]))
    yonk = next(t for t in d["tools"] if t["name"] == "Yonk")
    if len(d["unclear"]) != yonk["unsure"]:
        raise BuildError("agent-prs.json: name each of Yonk's unclear merges under `unclear`")
    named = "".join(f'<li><strong>{esc(u["repo"])}</strong> <code>{esc(u["file"])}</code>: {esc(u["why"])}</li>'
                    for u in d["unclear"])
    raised = (f'<div class="raised"><strong>{yonk["unsure"]} of Yonk\u2019s {yonk["removed"]} are unclear</strong>'
              f"<ul>{named}</ul></div>") if named else ""
    others = " and ".join(f'{t["checked"]} of {t["removed"]} for {esc(t["name"].split()[0])}'
                          for t in d["tools"] if t is not yonk)
    return (f'<p class="figure"><strong>{yonk["removed"]}</strong> of {d["files"]} conflicted files merged, '
            "on agents\u2019 own pull requests</p>"
            f'<ul class="bars">{"".join(rows)}</ul>'
            '<ul class="key"><li><i class="wrong"></i>Found wrong</li><li><i class="unclear"></i>Unclear</li></ul>'
            f"{raised}"
            f'<p class="small">Files that Git left in conflict, from pull requests in {d["repos"]} '
            f"repositories, run on {d['date']}. All {yonk['checked']} of Yonk\u2019s results were read and "
            f"{yonk['wrong'] or 'none'} found wrong. Also read: {others}. "
            f'<a href="{REPO_URL}/blob/main/{esc(d["source"])}">Method and verdicts</a></p>')


def git_row(files: int) -> str:
    return (f'<li><div class="label"><strong>Git</strong><span>0 merged, all {fmt(files)} left in conflict</span></div>'
            '<div class="bar other"></div></li>')


def human_bars() -> str:
    """The same tools on merges people made, from docs/BENCHMARK.md."""
    d = json.loads((SITE / "data" / "human-merges.json").read_text(encoding="utf-8"))
    most = max(t["removed"] for t in d["tools"])
    rows = "".join(
        f'<li><div class="label"><strong>{esc(t["name"])}</strong><span>{t["removed"]} merged, {t["added"]} added</span></div>'
        f'<div class="{"bar" if t["name"] == "Yonk" else "bar other"}">{bar([("", t["removed"])], most)}</div></li>'
        for t in d["tools"]) + git_row(d["files"])
    yonk = next(t for t in d["tools"] if t["name"] == "Yonk")
    return (f'<p class="figure"><strong>{yonk["removed"]}</strong> of {d["files"]} conflicted files merged, '
            "on merges people made</p>"
            f'<ul class="bars">{rows}</ul>'
            f'<p class="small">{fmt(d["merges"])} merges from {d["repos"]} repositories, run on {d["date"]}. '
            "\u201cAdded\u201d counts files that Git merged and the tool left in conflict. "
            f'<a href="{REPO_URL}/blob/main/{esc(d["source"])}">Method and results</a></p>')


def agent_fields() -> dict[str, str]:
    """What the agent pull requests show, in words."""
    d = json.loads((SITE / "data" / "agent-prs.json").read_text(encoding="utf-8"))
    yonk, *others = sorted(d["tools"], key=lambda t: -t["removed"])
    if yonk["name"] != "Yonk" or any(t["code"] >= yonk["code"] for t in others):
        raise BuildError("agent-prs.json: Yonk no longer merges the most files, so the pages can't say so")

    def rest(field: str) -> str:
        return " and ".join(f"{t['name'].split()[0]} merged {t[field]}" for t in others)

    return {
        "AGENT_HEADLINE": esc(
            f"Git left {d['files']} files in conflict on pull requests written by AI agents. Yonk merged "
            f"{yonk['removed']} of them, more than any other merge tool we ran: "
            f"{rest('removed')}."),
        "CODE_WIN": esc(
            f"On the agents\u2019 pull requests, Yonk merged {yonk['code']} of {d['code_files']} conflicted source "
            f"files. {rest('code')}."),
    }


def bench_fields(path: Path, data: dict) -> dict[str, str]:
    rows, t = bench_rows(data)
    repos = f"{len(rows)} open-source repositor{'y' if len(rows) == 1 else 'ies'}"
    headline = (f"We replayed {fmt(t['merges'])} real merges from {repos}, once with Git and once with Yonk. "
                f"Yonk left {fmt(t['conflicts_added'])} files in conflict that Git had merged correctly.")
    if t["caught_breaks"]:
        headline += f" It also stopped {fmt(t['caught_breaks'])} that Git had merged into broken code."
    resolved = path.resolve()
    source = resolved.relative_to(ROOT).as_posix() if resolved.is_relative_to(ROOT) else "bench/latest.json"
    when = str(data.get("generated_at") or "")[:10]
    version = str(data.get("yonk_main") or data.get("yonk_version") or "")
    run = " ".join(x for x in (when, f"on Yonk {version}" if version else "") if x)
    found = by_kind_totals(data)
    breaks = (f"{fmt(t['caught_breaks'])} files in these replays merged without a word in Git and came out broken. "
              "Yonk stopped each one." if t["caught_breaks"] else "Yonk checks Git\u2019s clean merges for broken references.")
    return {"BENCH_HEADLINE": esc(headline), "BREAKS_WIN": esc(breaks), "BENCH_REMOVED": fmt(t["conflicts_removed"]),
            "BENCH_GIT": fmt(t["git_conflicts"]), "BENCH_BARS": kind_bars(data),
            "BENCH_TABLE": bench_table(rows, t), "BENCH_KIND_TABLE": by_kind_table(*found) if found else "",
            "BENCH_RUN": (f"Run {esc(run)}. " if run else "")
            + f'Data: <a href="{REPO_URL}/blob/main/{esc(source)}">{esc(source)}</a>.'}


# ----------------------------------------------- checks and tools pages


def sessions() -> dict:
    return json.loads((SITE / "data" / "sessions.json").read_text(encoding="utf-8"))


# id in data/sessions.json, heading, what happened
BREAK_TEXT = (
    ("rename", "A renamed function, a new caller",
     "Agent A renames a function. Agent B, in another file, starts calling the old name."),
    ("arity", "A new argument, an old call",
     "Agent A adds a parameter and fixes every call it can see. Agent B adds one more, written the old way."),
    ("field", "A new required field, an old object",
     "Agent A makes a field required. Agent B builds an object without it."),
    ("dependency", "A removed package, a new import",
     "Agent A drops a dependency nobody uses any more. Agent B has just started to use it."),
    ("duplicate", "One helper, defined twice",
     "Both agents need the same helper and put it in different files of one Go package."),
    ("both", "Two edits to one function",
     "Each agent changed another part of the same function. The result may well be right, but no one has read it, so Yonk asks for a review."),
)


def diff_code(lines: list[str]) -> str:
    cls = {"+": " plus", "-": " minus"}
    return "".join(f'<span class="line{cls.get(line[:1], "")}">{esc(line) or " "}</span>' for line in lines)


def breaks_html() -> str:
    data = sessions()["breaks"]
    out = []
    for key, title, text in BREAK_TEXT:
        b = data[key]
        sides = "".join(
            f'<figure class="{k}"><figcaption><strong>Agent {k.upper()}</strong> <code>{esc(b[k]["path"])}</code></figcaption>'
            f'<pre tabindex="0" role="region" aria-label="Agent {k.upper()}\u2019s change to {esc(b[k]["path"])}">'
            f'<code>{diff_code(b[k]["diff"])}</code></pre></figure>' for k in ("a", "b"))
        # The first line is the finding: `file: kind: message`.
        file, kind, message = b["out"].splitlines()[0].split(": ", 2)
        out.append(
            f'<article class="break" id="{key}"><div class="lead"><h3>{esc(title)}</h3><p>{esc(text)}</p></div>'
            f'<div class="panel"><div class="sides">{sides}</div><div class="finding{" review" if not b["exit"] else ""}">'
            f"<p><strong>{esc(file)}: {esc(kind)}:</strong> {ticks(message)}</p></div></div></article>")
    return "\n".join(out)


def ticks(text: str) -> str:
    return re.sub(r"`([^`]+)`", r"<code>\1</code>", esc(text))


def terminal(steps: list[dict]) -> str:
    """Commands and what they printed, each tagged with the agent that ran it."""
    out = []
    for s in steps:
        # Work trees are called agent-a and agent-b; other repos have no agent.
        side = s["at"][-1] if s["at"].startswith("agent-") else ""
        who = f"Agent {side.upper()} runs" if side else "Terminal:"
        tag = f'<span class="who {side}">Agent {side.upper()}</span>' if side else ""
        body = f'<span class="line cmdline">$ {esc(s["cmd"])}</span>' + "".join(
            f'<span class="line">{esc(line) or " "}</span>' for line in s["out"].splitlines())
        out.append(f'<div class="step">{tag}'
                   f'<pre tabindex="0" role="region" aria-label="{who} {esc(s["cmd"].split(" src/")[0])}">'
                   f"<code>{body}</code></pre></div>")
    return f'<div class="panel term">{"".join(out)}</div>'


def ci_savings() -> str:
    """The example output in docs/guides/ci-savings.md, which is a real run."""
    text = (ROOT / "docs" / "guides" / "ci-savings.md").read_text(encoding="utf-8")
    out = re.search(r"```text\n(.+?)\n```", text, re.S)
    if not out:
        raise BuildError("docs/guides/ci-savings.md has no example output")
    return terminal([{"at": "", "cmd": "yonk ci savings", "out": out[1]}])


ACTION_YAML = """\
# .github/workflows/yonk.yml
on: pull_request
permissions:
  contents: read
  pull-requests: write   # for the comment on a conflict
jobs:
  yonk:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0   # the check needs the merge base
      - uses: kaiserarg/yonk/action@main
        with:
          version: 0.0.1-beta.1"""


# ---------------------------------------------------------------- docs

# (group, [(path under docs/, source file, name in the menu)])
DOCS = (
    ("Start", (("quickstart", "docs/QUICKSTART.md", "Quickstart"),
               ("agents", "integrations/README.md", "Connect your agents"),
               ("workflows", "docs/WORKFLOWS.md", "Rebase, cherry-pick, stash"),
               ("jj", "docs/jj.md", "Jujutsu"))),
    ("Guides", (("parallel-agents", "docs/guides/parallel-agents.md", "Many agents, one repo"),
                ("merge-queue", "docs/guides/merge-queue.md", "Merge queue"),
                ("affected-tests", "docs/guides/affected-tests.md", "Only the affected tests"),
                ("verify-any-ci", "docs/guides/verify-any-ci.md", "Affected tests in any CI"),
                ("ci-savings", "docs/guides/ci-savings.md", "Cheaper CI"),
                ("dependency-bots", "docs/guides/dependency-bots.md", "Dependency bots"))),
    ("Understand", (("how-it-works", "docs/HOW_IT_WORKS.md", "How it works"),
                    ("comparison", "docs/COMPARISON.md", "How Yonk compares"))),
    ("Reference", (("cli", "docs/CLI.md", "Commands"),
                   ("mcp", "docs/mcp.md", "MCP server"),
                   ("embedding", "docs/EMBEDDING.md", "Embed in a harness"),
                   ("language-packs", "docs/LANGUAGE_PACKS.md", "Add a language"))),
)
DOC_TEXT = {
    "quickstart": "Install Yonk and merge two agents\u2019 work on one file, in about a minute.",
    "agents": "Claude Code, Codex, Cursor, OpenCode, Gemini CLI and Grok Build.",
    "workflows": "Yonk runs wherever Git merges, not only in git merge.",
    "jj": "Use Yonk as the merge tool of a jj repository.",
    "parallel-agents": "Four agents, four worktrees, one file. Run it yourself in about five minutes.",
    "merge-queue": "Land pull requests together, tested as they will be on main, with a GitHub label.",
    "affected-tests": "Run the tests a change can reach, and check first what skipping the rest would miss.",
    "verify-any-ci": "The same in GitLab CI, Buildkite or a script on your own machine.",
    "ci-savings": "See which workflows cost a lot and find almost nothing.",
    "dependency-bots": "Stop Renovate and Dependabot pull requests from conflicting with each other.",
    "how-it-works": "What happens inside one merge, and when Yonk steps back and lets Git do it.",
    "comparison": "Yonk next to Git, rerere, weave, Mergiraf, Gitslice and Aura.",
    "cli": "Every command and every option.",
    "mcp": "Claims, outlines, edits and conflicts as tools for any MCP client.",
    "embedding": "Call Yonk from your own agent harness, with JSON output.",
    "language-packs": "Teach Yonk to merge another language by function.",
}
# The commands by what you want to do. test_site.py checks that none is missing.
COMMANDS = (
    ("Set up", ("init", "setup", "doctor", "demo", "undo", "completions", "capabilities")),
    ("Before an edit", ("orient", "plan", "claim", "who", "radar", "headsup", "dupes")),
    ("Read code by function", ("outline", "show", "context", "find", "blame", "log", "diff", "status")),
    ("Change code by function", ("edit", "refactor", "save")),
    ("Merge", ("merge", "preview", "check", "explain", "sync", "restack", "stats", "bench", "report")),
    ("Solve a conflict", ("conflicts", "resolve", "why", "lock")),
    ("Test", ("verify", "tests-for", "daemon", "run")),
    ("Land", ("land", "queue", "ci", "sync-pr", "policy", "audit")),
    ("Serve", ("mcp", "env")),
)
SECTION = re.compile(r"^## `yonk ([\w -]+)`\n", re.M)


def cli_commands() -> dict[str, str]:
    """docs/CLI.md cut by top-level command; a subcommand goes with its parent."""
    parts = SECTION.split((ROOT / "docs" / "CLI.md").read_text(encoding="utf-8"))
    out: dict[str, str] = {}
    for name, body in zip(parts[1::2], parts[2::2]):
        top, _, sub = name.partition(" ")
        out[top] = out.get(top, "") + (f"## `yonk {name}`\n" if sub else f"# `yonk {name}`\n") + body
    listed = [c for _, names in COMMANDS for c in names]
    if sorted(listed) != sorted(out):
        raise BuildError(f"COMMANDS and docs/CLI.md differ: {sorted(set(listed) ^ set(out))}")
    return out


def doc_linker(source: str, root: str):
    """Turns a link in `source` (a path in the repo) into one for the site: to
    the page made from that file if there is one, else to the file on GitHub."""
    pages = {src: path for _, items in DOCS for path, src, _ in items}

    def link(url: str) -> str:
        if re.match(r"[a-z]+:", url):
            return url
        path, _, anchor = url.partition("#")
        if not path:
            return url
        target = (ROOT / source).parent.joinpath(path).resolve()
        rel = target.relative_to(ROOT).as_posix() if target.is_relative_to(ROOT) else ""
        if rel == "docs/CLI.md" and anchor.startswith("yonk-"):
            top = max((c for c in cli_commands() if anchor[5:] == c or anchor[5:].startswith(c + "-")), key=len, default="")
            if top:
                return f"{root}docs/cli/{top}/#{anchor}"
        if rel in pages:
            return f"{root}docs/{pages[rel]}/" + (f"#{anchor}" if anchor else "")
        kind = "tree" if target.is_dir() else "blob"
        return f"{REPO_URL}/{kind}/main/{rel}" + (f"#{anchor}" if anchor else "")

    return link


def docs_menu(current: str, root: str) -> str:
    def item(path: str, name: str) -> str:
        here = ' aria-current="page"' if path == current else ""
        return f'<li><a href="{root}docs/{path}/"{here}>{name}</a></li>'

    groups = [f'<h2>{group}</h2><ul>{"".join(item(path, esc(name)) for path, _, name in items)}</ul>'
              for group, items in DOCS]
    if current == "cli" or current.startswith("cli/"):
        groups += [f'<h2>{group}</h2><ul class="mono">{"".join(item(f"cli/{c}", c) for c in names)}</ul>'
                   for group, names in COMMANDS]
    return f'<nav class="docs-menu" id="docs-menu" aria-label="Docs">{"".join(groups)}</nav>'


def docs_page(body: str, current: str, root: str, toc: str = "", source: str = "") -> str:
    edit = (f'<p class="small source"><a href="{REPO_URL}/blob/main/{source}">This page on GitHub</a></p>' if source else "")
    return (f'<div class="band docs"><p class="menu-link"><a href="#docs-menu">All docs</a></p>'
            f'<article class="md">{body}{edit}</article>{toc}{docs_menu(current, root)}</div>')


def toc_html(page: mdlite.Page) -> str:
    items = [(i, t) for level, i, t in page.toc if level == 2]
    if len(items) < 3:
        return ""
    rows = "".join(f'<li><a href="#{i}">{re.sub(r"</?a[^>]*>", "", t)}</a></li>' for i, t in items)
    return f'<nav class="toc" aria-label="On this page"><h2>On this page</h2><ul>{rows}</ul></nav>'


def first_sentence(page_html: str) -> str:
    m = re.search(r"<p>(.*?)</p>", page_html, re.S)
    text = html.unescape(re.sub(r"\s+", " ", re.sub(r"<[^>]+>", "", m[1]))) if m else ""
    return text if len(text) < 200 else text[:197].rsplit(" ", 1)[0] + "..."


def common_options() -> str:
    """The options of `yonk` itself, which every command takes too."""
    text = SECTION.split((ROOT / "docs" / "CLI.md").read_text(encoding="utf-8"))[0]
    page = mdlite.Page("", lambda url: url)
    page.COMMON = ()
    block = text.split("```text\n", 1)[1].split("```", 1)[0].splitlines()
    usage = page.usage(["Usage: yonk", *block[block.index("Options:"):]])
    return "<section><h2>Options for every command</h2>" + usage[usage.index("<dl"):] + "</section>"


def docs_pages() -> dict[str, tuple[str, str, str]]:
    """{site path: (title, description, main)} for everything under docs/."""
    out = {}
    root = "../"
    cards = "".join(
        f'<section><h2>{group}</h2><ul class="cards">'
        + "".join(f'<li><a href="{root}docs/{path}/">{esc(name)}</a><span>{esc(DOC_TEXT[path])}</span></li>' for path, _, name in items)
        + "</ul></section>" for group, items in DOCS)
    out["docs/"] = ("Yonk docs", "Install Yonk, connect your agents, and look up every command.",
                    docs_page(f"<h1>Docs</h1><p>New here? Start with the <a href=\"{root}docs/quickstart/\">quickstart</a>. "
                              f"To see it work first, run <code>npx yonk-cli demo</code>.</p>{cards}", "", root))
    for _, items in DOCS:
        for path, source, name in items:
            if path == "cli":
                continue
            page = mdlite.Page((ROOT / source).read_text(encoding="utf-8"), doc_linker(source, "../../"),
                               f"{REPO_URL}/blob/main/{source}")
            out[f"docs/{path}/"] = (f"{page.title} | Yonk docs" if "Yonk" not in page.title else page.title,
                                    DOC_TEXT[path], docs_page(page.html, path, "../../", toc_html(page), source))
    commands = cli_commands()
    about = {}
    for name, text in commands.items():
        page = mdlite.Page(text, doc_linker("docs/CLI.md", "../../../"))
        about[name] = re.search(r"<p>(.*?)</p>", page.html, re.S)[1]
        out[f"docs/cli/{name}/"] = (f"yonk {name} | Yonk docs", first_sentence(page.html),
                                    docs_page(page.html, f"cli/{name}", "../../../", toc_html(page), "docs/CLI.md"))
    groups = "".join(
        f'<section data-group><h2>{group}</h2><ul class="commands">'
        + "".join(f'<li><a href="{c}/"><code>yonk {c}</code></a><span>{about[c]}</span></li>' for c in names)
        + "</ul></section>" for group, names in COMMANDS)
    out["docs/cli/"] = ("Commands | Yonk docs", DOC_TEXT["cli"], docs_page(
        f'<h1>Commands</h1><p>All {len(commands)} commands, by what you want to do. Many print JSON with '
        "<code>--json</code>, and <code>--dry-run</code> shows what a command would change.</p>"
        '<p class="filter" hidden><label for="filter">Filter</label> <input id="filter" type="search" autocomplete="off" spellcheck="false"></p>'
        f'<p id="no-match" role="status"></p>{groups}{common_options()}', "cli", "../../", "", "docs/CLI.md"))
    return out


# ---------------------------------------------------------------- page

# The pages in the header's Product menu, each with a line on what it is.
PRODUCT = (("checks/", "Checks", "Breaks that Git merges without a word"),
           ("queue/", "Merge queue", "Pull requests tested together, then landed"),
           ("tools/", "Agent tools", "Claims, edits and tests by function"),
           ("playground/", "Playground", "Try a merge in the browser"))
NAV = (("benchmark/", "Benchmark"), ("docs/", "Docs"))
FOOT = (("Product", (("checks/", "Checks"), ("queue/", "Merge queue"), ("tools/", "Agent tools"),
                     ("playground/", "Playground"))),
        ("Learn", (("docs/", "Docs"), ("docs/cli/", "Commands"), ("benchmark/", "Benchmark"),
                   ("docs/comparison/", "Comparison"))),
        ("Project", ((REPO_URL, "GitHub"), (REPO_URL + "/blob/main/CHANGELOG.md", "Changelog"),
                     (REPO_URL + "/blob/main/SECURITY.md", "Security"), ("llms.txt", "llms.txt"))))
# Our own pages: the address, and the file in src/pages/.
PAGES = (("", "home.html"), ("checks/", "checks.html"), ("queue/", "queue.html"),
         ("tools/", "tools.html"), ("benchmark/", "benchmark.html"))
PLAYGROUND_CTA = '<a class="button ghost" href="{{ROOT}}playground/">Try it in the browser</a>'


def nav(path: str, root: str, with_playground: bool) -> str:
    def current(target: str) -> str:
        return ' aria-current="page"' if path == target else ' aria-current="true"' if path.startswith(target) else ""

    items = [i for i in PRODUCT if with_playground or i[0] != "playground/"]
    here = ' aria-current="true"' if any(path.startswith(t) for t, _, _ in items) else ""
    menu = "".join(f'<a href="{root}{t}"{current(t)}><strong>{name}</strong> <span>{text}</span></a>'
                   for t, name, text in items)
    return (f'<details class="menu"><summary{here}>Product</summary><div class="drop">{menu}</div></details> '
            + " ".join(f'<a href="{root}{t}"{current(t)}>{name}</a>' for t, name in NAV))


def foot(root: str, with_playground: bool) -> str:
    out = []
    for title, items in FOOT:
        links = "".join(f'<li><a href="{t if t.startswith("http") else root + t}">{name}</a></li>'
                        for t, name in items if with_playground or t != "playground/")
        out.append(f"<div><h3>{title}</h3><ul>{links}</ul></div>")
    return "".join(out)


def page_source(name: str) -> tuple[str, str, str]:
    """A file of src/pages/: its title, description and content."""
    text = (SITE / "src" / "pages" / name).read_text(encoding="utf-8")
    m = re.match(r"<!-- title: (.+) -->\n<!-- description: (.+) -->\n", text)
    if not m:
        raise BuildError(f"src/pages/{name} must begin with its title and description")
    return esc(m[1]), esc(m[2]), text[m.end():].strip("\n")


def render(template: str, fields: dict[str, str]) -> str:
    for key, value in fields.items():
        template = template.replace("{{" + key + "}}", value)
    if "{{" in template:
        start = template.index("{{")
        raise BuildError(f"unfilled placeholder in template: {template[start:start + 40]!r}")
    return template


def build(out: Path, bench: Path | None = None, playground: Path = PLAYGROUND,
          require_playground: bool = False) -> Path:
    for src, _ in COPIED:
        if not src.is_file():
            raise BuildError(f"missing input {src}")
    with_playground = (playground / "pkg").is_dir()
    if require_playground and not with_playground:
        raise BuildError(f"no {playground / 'pkg'}: run site/playground/build.sh first")
    if with_playground:
        for name in PLAYGROUND_FILES:
            if not (playground / name).is_file():
                raise BuildError(f"missing input {playground / name}")
    path, data = load_bench(bench)
    fields = {"REPO": REPO_URL, "SITE": SITE_URL,
              "BREAKS": breaks_html(), "ACTION_YAML": esc(ACTION_YAML), "COMMAND_COUNT": str(len(cli_commands())),
              "HUMAN_BARS": human_bars(), **agent_fields(),
              **{f"TOOL_{k.upper()}": terminal(v) for k, v in sessions()["tools"].items()},
              **{f"QUEUE_{k.upper()}": terminal(v) for k, v in sessions()["queue"].items()},
              "CI_SAVINGS": ci_savings(),
              "DEMO_ROWS": demo_rows((SITE / "data" / "demo.txt").read_text(encoding="utf-8")),
              "AGENT_BARS": agent_bars(),
              "PLAYGROUND_CTA": PLAYGROUND_CTA if with_playground else ""}
    fields.update(hero())
    fields.update(bench_fields(path, data))
    pages = {path: page_source(name) for path, name in PAGES}
    pages.update({path: (esc(t), esc(d), main) for path, (t, d, main) in docs_pages().items()})
    layout = (SITE / "src" / "layout.html").read_text(encoding="utf-8")
    rendered = {}
    for path, (title, description, main) in pages.items():
        root = "../" * path.count("/") or "./"
        # The docs are finished HTML (and may show braces); only our own pages have placeholders.
        if not path.startswith("docs/"):
            main = render(main, {**fields, "ROOT": root})
        frame = render(layout.replace("{{MAIN}}", "\0"),
                       {"TITLE": title, "DESCRIPTION": description, "PATH": path, "ROOT": root, "SITE": SITE_URL,
                        "REPO": REPO_URL, "NAV": nav(path, root, with_playground),
                        "FOOT": foot(root, with_playground)})
        rendered[path] = frame.replace("\0", main)

    if out.exists():
        # Only ever replace a previous build, never an unrelated directory.
        if any(out.iterdir()) and not (out / "index.html").is_file():
            raise BuildError(f"{out} is not empty and holds no previous build; refusing to replace it")
        shutil.rmtree(out)
    out.mkdir(parents=True)
    for path_, page in rendered.items():
        (out / path_).mkdir(parents=True, exist_ok=True)
        (out / path_ / "index.html").write_text(page, encoding="utf-8")
    urls = [*rendered, *(["playground/"] if with_playground else [])]
    (out / "sitemap.xml").write_text(
        '<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n'
        + "".join(f"  <url><loc>{SITE_URL}{u}</loc></url>\n" for u in urls) + "</urlset>\n", encoding="utf-8")
    for src, name in COPIED:
        (out / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, out / name)
    if with_playground:
        for name in PLAYGROUND_FILES:
            dest = out / "playground" / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(playground / name, dest)
    (out / ".nojekyll").write_text("", encoding="utf-8")
    return out


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, default=SITE / "dist", help="output directory (replaced)")
    ap.add_argument("--bench", type=Path, help="benchmark JSON to use instead of the default")
    ap.add_argument("--require-playground", action="store_true",
                    help="fail unless the playground's WebAssembly bundle is built")
    args = ap.parse_args(argv)
    try:
        out = build(args.out.resolve(), args.bench, require_playground=args.require_playground)
    except BuildError as e:
        print(f"site/build.sh: error: {e}", file=sys.stderr)
        return 1
    print(f"site/build.sh: wrote {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
