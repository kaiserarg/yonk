#!/usr/bin/env python3
"""Build the Yonk project site into site/dist/ (or --out DIR).

Offline and dependency-free: Python 3 standard library only. Run it through
site/build.sh. Inputs, all checked in:

- site/src/          page template, CSS, JS and favicon
- site/hero/         the three-way merge shown in the hero (base, ours, theirs,
                     and the real git and yonk results; test_site.py re-runs both)
- bench/results.json the `yonk bench` results, when the repo has them;
                     otherwise site/data/benchmark.json (same schema,
                     transcribed from docs/BENCHMARK.md)
- docs/assets/demo.gif, llms.txt, llms-full.txt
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
import shutil
import struct
import sys
from pathlib import Path

SITE = Path(__file__).resolve().parent
ROOT = SITE.parent
REPO_URL = "https://github.com/kaiserarg/yonk"

BENCH_CANDIDATES = (ROOT / "bench" / "results.json", SITE / "data" / "benchmark.json")
COPIED = (
    (SITE / "src" / "style.css", "style.css"),
    (SITE / "src" / "tabs.js", "tabs.js"),
    (SITE / "src" / "favicon.svg", "favicon.svg"),
    (ROOT / "docs" / "assets" / "demo.gif", "demo.gif"),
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
        "HERO_BASE": render_code(base, [""] * len(base)),
        "HERO_OURS": render_code(ours, classify_result(ours, ours_b, [])),
        "HERO_THEIRS": render_code(theirs, classify_result(theirs, [], theirs_b)),
        "HERO_GIT": render_code(git, classify_result(git, ours_b, theirs_b)),
        "HERO_YONK": render_code(yonk, classify_result(yonk, ours_b, theirs_b)),
    }


# ----------------------------------------------------------- benchmark


def load_bench(path: Path | None = None) -> tuple[Path, dict]:
    candidates = (path,) if path else BENCH_CANDIDATES
    for cand in candidates:
        if cand and cand.is_file():
            try:
                return cand, json.loads(cand.read_text(encoding="utf-8"))
            except (OSError, ValueError) as e:
                raise BuildError(f"cannot read benchmark data {cand}: {e}") from e
    raise BuildError("no benchmark data: expected bench/results.json or site/data/benchmark.json")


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


def by_kind_fields(data: dict) -> dict[str, str]:
    """BENCH_BY_KIND: the per-kind section, or "" when the data has no by_kind."""
    found = by_kind_totals(data)
    table = by_kind_table(*found) if found else ""
    if not table:
        return {"BENCH_BY_KIND": ""}
    kinds = found[0]
    total = sum(c["git_conflicts"] for c in kinds.values())
    not_code = total - kinds.get("code", {}).get("git_conflicts", 0)
    lead = (f"{fmt(not_code)} of the {fmt(total)} files Git left conflicted were not code. "
            if total else "")
    return {"BENCH_BY_KIND": (
        '<div class="full">'
        f"<p>{esc(lead)}By kind of file, the conflicts Git left and the ones Yonk removed and added:</p>"
        f"{table}</div>"
    )}


def bench_fields(path: Path, data: dict) -> dict[str, str]:
    rows, t = bench_rows(data)
    pct = 100.0 * t["conflicts_removed"] / t["git_conflicts"] if t["git_conflicts"] else 0.0
    repos = f"{len(rows)} open-source repositor{'y' if len(rows) == 1 else 'ies'}"
    headline = (
        f"Over {fmt(t['merges'])} real merges in {repos}, Yonk merged "
        f"{fmt(t['conflicts_removed'])} of the {fmt(t['git_conflicts'])} files Git left conflicted "
        f"({pct:.1f}%), and left {fmt(t['conflicts_added'])} files conflicted that Git had merged."
    )
    if t["caught_breaks"]:
        headline += (
            f" It also flagged {fmt(t['caught_breaks'])} files Git merged cleanly into broken code."
        )
    if t["conflicts_added"] == 0 and t["conflicts_removed"] > 0:
        headline += " Never worse than Git, and a small win."
    source = data.get("source")
    if not source:
        resolved = path.resolve()
        source = resolved.relative_to(ROOT).as_posix() if resolved.is_relative_to(ROOT) else "bench/results.json"
    when = data.get("run") or data.get("generated_at") or ""
    version = data.get("yonk_version")
    run = "Run: " + esc(", ".join(x for x in (when, version) if x)) + ". " if when or version else ""
    run += f'Data: <a href="{REPO_URL}/blob/main/{esc(source)}">{esc(source.split("#")[0])}</a>.'
    return {"BENCH_HEADLINE": esc(headline), "BENCH_TABLE": bench_table(rows, t), "BENCH_RUN": run,
            **by_kind_fields(data)}


# ---------------------------------------------------------------- page


def gif_size(path: Path) -> tuple[int, int]:
    head = path.read_bytes()[:10]
    if head[:6] not in (b"GIF87a", b"GIF89a"):
        raise BuildError(f"{path} is not a GIF")
    return struct.unpack("<HH", head[6:10])


PLAYGROUND_BUTTON = '<a class="button ghost" href="playground/">Try it in your browser</a>'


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
    width, height = gif_size(ROOT / "docs" / "assets" / "demo.gif")
    fields = {"REPO": REPO_URL, "DEMO_WIDTH": str(width), "DEMO_HEIGHT": str(height),
              "PLAYGROUND_BUTTON": PLAYGROUND_BUTTON if with_playground else ""}
    fields.update(hero())
    fields.update(bench_fields(path, data))
    page = render((SITE / "src" / "index.html").read_text(encoding="utf-8"), fields)

    if out.exists():
        # Only ever replace a previous build, never an unrelated directory.
        if any(out.iterdir()) and not (out / "index.html").is_file():
            raise BuildError(f"{out} is not empty and holds no previous build; refusing to replace it")
        shutil.rmtree(out)
    out.mkdir(parents=True)
    (out / "index.html").write_text(page, encoding="utf-8")
    for src, name in COPIED:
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
