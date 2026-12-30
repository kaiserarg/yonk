#!/usr/bin/env python3
"""Helper for bench/run.sh: read bench/repos.toml and merge per-repo
`yonk bench --json` outputs into one results.json and a markdown table.

Standard library only (Python 3.11+ for tomllib). No network.

    aggregate.py list CONFIG [--repos N] [--only NAME,NAME]
        One tab-separated line per selected repo:
        name, slug, url, commit, language, max_merges, mode.
        mode is `history` for a repos.toml (replay the merges reachable from
        `commit`) or `list` for the agent-PR corpus (bead yonk-m0fk).

        CONFIG may also be the agent-PR corpus (bench/agent-prs/corpus.toml:
        `[[merge]]` entries, no `[[repo]]`). Each distinct `repo` becomes one
        repo: url `https://github.com/<repo>` (or the entries' optional `url`),
        commit = its first entry's merge (checked out only to have a worktree),
        language = `lang`, max_merges = its number of entries.

    aggregate.py merges CORPUS NAME
        The corpus entries of repo NAME, one tab-separated line each:
        merge, ours, theirs, kind, pr. bench/run.sh fetches what is missing
        (a squash merge's PR side via refs/pull/<pr>/head) and passes the
        first three columns to `yonk bench --merges`.

    aggregate.py combine CONFIG WORKDIR OUT_JSON OUT_MD [--repos N] [--only ...]
        Reads WORKDIR/<slug>.bench.json (yonk bench --json) and
        WORKDIR/<slug>.meta.json ({"status", "seconds", "error"}) for every
        selected repo, writes OUT_JSON and OUT_MD. A repo with no meta file is
        reported as "not_run", never as zero conflicts.

        Each repo that ran also gets the flat fields of the public run format
        (`bench/latest.json`, read by `yonk bench --markdown` and `yonk bench
        compare`): `repo`, `head`, `merges`, `git_conflicts`, `removed`,
        `removed_by_bump`, `added`, `caught_breaks` and `clean_merges_refused`,
        copied from its `summary`. `caught_breaks` (conflicts Yonk added where git's clean
        result has a broken reference) and `clean_merges_refused` (of `added`,
        the clean merges the driver refused on structure alone) are 0 when
        the yonk that ran predates the field.

        Each repo that ran also gets `human`, the top-level `human` object of
        its `yonk bench --json` (files Yonk resolved, compared with the human
        merge commit: `files_compared`, `matches_human`, `matches_human_ws`,
        `differs_from_human`, `false_clean_candidates`), or null when the yonk
        that ran predates it. `totals.human` sums the four counts over the
        repos that have one (`repos` says how many) and the markdown adds a
        "Human resolution" line under the table.

        `human.differences` classes every file that is not byte-identical to
        the human's (`whitespace_only`, `order_only`, `human_only_edit`,
        `content`; see crates/yonk/src/bench/human.rs), or is null when the
        yonk that ran predates it. `totals.human.differences` sums them over
        the repos that report them (`totals.human.differences_repos` says how
        many), and the "Human resolution" line breaks the differing files
        down by class when every repo with a `human` object reports them.

        `why` (only from a `yonk bench --why` run, `bench/run.sh --why`;
        null otherwise) gives every file Yonk left conflicted one reason (see
        crates/yonk/src/bench/why.rs): `files` and `counts` per reason over
        all files, and `code`, the same restricted to TS/JS, Python and Go
        files, with up to 3 `examples` per reason. `totals.why` sums them over
        the repos that report them (`repos` says how many) and splits the code
        files into `real` (a side deleted what the other changed:
        `delete_vs_edit`, `delete_vs_change`; a person's call) and `fixable`
        (the rest, apart from `caught_break` and `crossfile_kept`, wanted
        conflicts). The markdown
        adds a "Why code files stay conflicted" line under the table.

        --tools LIST (bench/run.sh --tools, bead yonk-slg.7.2): the merge
        tools that ran, comma-separated (git, yonk, weave, mergiraf). With
        yonk alone (the default) the output is exactly the single-tool one
        above. Otherwise the JSON gains `tools` and the markdown a per-tool
        table under the Yonk one: for each repo and in total, per tool,
        conflicts removed and conflicts added over git, clean results that
        differ from the human resolution (files, from `human`; merges from a
        yonk that predates it), confirmed false clean merges (removals that
        `yonk check` flags as a break, `summary.removed_flagged`) and driver
        errors (`summary.driver_errors`, 0 for Yonk's own engine). git is the
        baseline every run replays, so it is the "Git conflicts" column, not a
        row. Yonk reads WORKDIR/<slug>.bench.json as above; another tool reads
        WORKDIR/<slug>@<tool>.bench.json and <slug>@<tool>.meta.json.
        WORKDIR/tools.json (written by bench/run.sh: a list of `{name,
        status, driver, version, note}`) says which tools were skipped as
        not installed, and why; a skipped tool gets a note, never a row of
        zeros.

    Tests: `python3 -m unittest discover -s bench -p test_aggregate.py`
    (offline; the run.sh test uses the yonk binary from $YONK_BIN or the
    newest build under target/, and is skipped without one).
"""

import argparse
import datetime
import json
import os
import re
import sys
import tomllib

RESULTS_VERSION = 1

# Totals summed over the repos that ran; names match `yonk bench --json`.
SUM_KEYS = [
    "merges",
    "skipped",
    "git_conflicted_merges",
    "yonk_conflicted_merges",
    "git_conflicts",
    "yonk_conflicts",
    "conflicts_removed",
    "matches_human",
    "differs_from_human",
    "caught_breaks",
    "clean_merges_refused",
]


# Files Yonk merges entity by entity: the extensions `yonk setup` (and the
# replay in `yonk bench`) route to the Yonk driver. Other files (lockfiles,
# changelogs, docs) fall back to line merging, as plain git does.
CODE_EXTENSIONS = (".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".py", ".go")
CODE_KEYS = [
    "git_conflicts",
    "yonk_conflicts",
    "conflicts_removed",
    "conflicts_added",
    "caught_breaks",
    "clean_merges_refused",
]


# File counts of the top-level `human` object of `yonk bench --json`.
HUMAN_KEYS = ["files_compared", "matches_human", "matches_human_ws", "differs_from_human"]
# Its `differences` object: files per class (whitespace_only equals
# matches_human_ws; the other three sum to differs_from_human).
DIFF_CLASSES = ["whitespace_only", "order_only", "human_only_edit", "content"]

# `yonk bench --why` reasons for a file Yonk left conflicted, in report
# order (`Reason::ALL` in crates/yonk/src/bench/why.rs). A reason a newer
# yonk adds is kept too, after these.
WHY_REASONS = [
    "unsupported_file",
    "repo_attribute",
    "overridden_attribute",
    "parse_error",
    "same_entity_both_sides",
    "delete_vs_edit",
    "toplevel_region",
    "delete_vs_change",
    "structured_clash",
    "crossfile_kept",
    "caught_break",
    "other",
]
# Real conflicts: one side deleted what the other side changed. No merge
# rule should settle these; a person decides.
WHY_REAL = ("delete_vs_edit", "delete_vs_change")
# Not a leftover at all: git's clean result has a broken reference
# (`caught_break`), or the driver kept git's conflict because the file's new
# code uses an entity that conflicts in another file (`crossfile_kept`).
WHY_WANTED = ("crossfile_kept", "caught_break")
# Examples kept per reason for code files.
WHY_EXAMPLES = 3


def human_counts(bench):
    """The `human` object of a `yonk bench --json` document, or None when the
    yonk that ran predates it (or wrote something that is not an object)."""
    h = bench.get("human")
    if not isinstance(h, dict):
        return None
    out = {k: int(h.get(k, 0) or 0) for k in HUMAN_KEYS}
    d = h.get("differences")
    out["differences"] = (
        {k: int(d.get(k, 0) or 0) for k in DIFF_CLASSES} if isinstance(d, dict) else None
    )
    cands = h.get("false_clean_candidates")
    out["false_clean_candidates"] = cands if isinstance(cands, list) else []
    return out


def is_code(path):
    return path.endswith(CODE_EXTENSIONS)


def code_counts(merges):
    """Conflict counts restricted to files in Yonk's MVP languages."""
    c = {k: 0 for k in CODE_KEYS}
    for m in merges:
        git = {f for f in m.get("git_conflicted_files", []) if is_code(f)}
        yonk = {f for f in m.get("yonk_conflicted_files", []) if is_code(f)}
        c["git_conflicts"] += len(git)
        c["yonk_conflicts"] += len(yonk)
        c["conflicts_removed"] += len(git - yonk)
        # Files git merged cleanly but Yonk left conflicted: a regression,
        # unless git's clean result has a broken reference (a caught break,
        # a wanted conflict; `caught_break_files` in `yonk bench --json`).
        caught = {f for f in m.get("caught_break_files", []) if is_code(f)} & (yonk - git)
        added = yonk - git - caught
        c["conflicts_added"] += len(added)
        c["caught_breaks"] += len(caught)
        # Of those, the clean merges the driver refused on structure alone
        # (`refused_clean_files` in `yonk bench --json`).
        c["clean_merges_refused"] += len(
            {f for f in m.get("refused_clean_files", []) if is_code(f)} & added
        )
    return c


def why_reasons(*count_maps):
    """WHY_REASONS, then any other reason the given count maps name."""
    extra = sorted({k for m in count_maps for k in m} - set(WHY_REASONS))
    return WHY_REASONS + extra


def why_counts(bench):
    """The `why` of one repo's `yonk bench --why --json` document: counts over
    all files, and over code files with up to WHY_EXAMPLES examples per
    reason. None when the run had no `--why`."""
    w = bench.get("why")
    if not isinstance(w, dict):
        return None
    counts = w.get("counts") if isinstance(w.get("counts"), dict) else {}
    code = {}
    examples = {}
    for m in bench.get("merges", []):
        for f in m.get("why") or []:
            if not isinstance(f, dict):
                continue
            path, reason = f.get("path", ""), f.get("reason") or "other"
            if not is_code(path):
                continue
            code[reason] = code.get(reason, 0) + 1
            ex = examples.setdefault(reason, [])
            if len(ex) < WHY_EXAMPLES:
                ex.append({"commit": m.get("commit"), "path": path, "detail": f.get("detail")})
    reasons = why_reasons(counts, code)
    return {
        "files": int(w.get("files", 0) or 0),
        "counts": {r: int(counts.get(r, 0) or 0) for r in reasons},
        "code": {
            "files": sum(code.values()),
            "counts": {r: code.get(r, 0) for r in reasons},
            "examples": {r: examples.get(r, []) for r in reasons},
        },
    }


def why_totals(entries):
    """Sum the `why` of the repos that report one. Examples are taken
    round-robin over the repos, so a reason's examples come from different
    repos when it has several."""
    ws = [(e["name"], e["why"]) for e in entries if e.get("why")]
    reasons = why_reasons(*(w["counts"] for _, w in ws), *(w["code"]["counts"] for _, w in ws))
    t = {
        "repos": len(ws),
        "files": sum(w["files"] for _, w in ws),
        "counts": {r: sum(w["counts"].get(r, 0) for _, w in ws) for r in reasons},
    }
    code = {r: sum(w["code"]["counts"].get(r, 0) for _, w in ws) for r in reasons}
    examples = {}
    for r in reasons:
        pools = [
            [dict(repo=name, **x) for x in w["code"]["examples"].get(r, [])] for name, w in ws
        ]
        ex = []
        for i in range(WHY_EXAMPLES):
            for pool in pools:
                if i < len(pool) and len(ex) < WHY_EXAMPLES:
                    ex.append(pool[i])
        examples[r] = ex
    real = sum(code[r] for r in WHY_REAL if r in code)
    wanted = sum(code[r] for r in WHY_WANTED if r in code)
    t["code"] = {
        "files": sum(code.values()),
        "counts": code,
        "real": real,
        "fixable": sum(code.values()) - real - wanted,
        "examples": examples,
    }
    return t


def why_line(t):
    """The "Why code files stay conflicted" line under the table, or None
    when no repo ran with `--why`."""
    w = t.get("why")
    if not w or w["repos"] == 0:
        return None
    c = w["code"]
    ranked = sorted(((n, r) for r, n in c["counts"].items() if n), key=lambda x: (-x[0], x[1]))
    parts = ", ".join(f"{r} {n}" for n, r in ranked) or "none"
    line = (
        f"Why code files stay conflicted (`--why`): {c['files']} files, "
        f"{c['real']} real (a side deleted what the other changed), "
        f"{c['fixable']} fixable: {parts}"
    )
    if w["repos"] < t["repos_run"]:
        line += f"; {w['repos']} of {t['repos_run']} repos ran with `--why`"
    return line + "."


def slug(name):
    return re.sub(r"[^A-Za-z0-9._-]", "-", name)


HEX40 = re.compile(r"[0-9a-f]{40}")


def corpus_repos(config, merges):
    """The repos of an agent-PR corpus (`[[merge]]` entries), in order of
    first appearance, each with its entries under `merges`."""
    by_name = {}
    for i, m in enumerate(merges, 1):
        for key in ("repo", "lang", "kind", "merge", "parents"):
            if key not in m:
                raise SystemExit(f"{config}: merge #{i} has no `{key}`")
        parents = m["parents"]
        shas = [m["merge"], *parents] if isinstance(parents, list) else []
        if len(shas) != 3 or not all(isinstance(x, str) and HEX40.fullmatch(x) for x in shas):
            raise SystemExit(f"{config}: merge #{i}: `merge` and two `parents` must be full 40-hex hashes")
        if m["kind"] == "squash" and not isinstance(m.get("pr"), int):
            raise SystemExit(f"{config}: merge #{i}: a squash merge needs its `pr` number")
        r = by_name.get(m["repo"])
        if r is None:
            r = by_name[m["repo"]] = {
                "name": m["repo"],
                "url": m.get("url") or f"https://github.com/{m['repo']}",
                "commit": m["merge"],
                "language": m["lang"],
                "mode": "list",
                "merges": [],
            }
        r["merges"].append(m)
    repos = list(by_name.values())
    for r in repos:
        r["max_merges"] = len(r["merges"])
    return repos


def load_repos(config, limit=None, only=None):
    with open(config, "rb") as f:
        data = tomllib.load(f)
    if "repo" not in data and "merge" in data:
        repos = corpus_repos(config, data["merge"])
    else:
        repos = data.get("repo", [])
    for r in repos:
        for key in ("name", "url", "commit", "language", "max_merges"):
            if key not in r:
                raise SystemExit(f"{config}: repo {r.get('name', '?')} has no `{key}`")
        if not re.fullmatch(r"[0-9a-f]{40}", r["commit"]):
            raise SystemExit(f"{config}: {r['name']}: commit must be a full 40-hex hash")
        if not isinstance(r["max_merges"], int) or r["max_merges"] < 1:
            raise SystemExit(f"{config}: {r['name']}: max_merges must be a positive integer")
        r["slug"] = slug(r["name"])
        r.setdefault("mode", "history")
    if only:
        wanted = set(only.split(","))
        unknown = wanted - {r["name"] for r in repos}
        if unknown:
            raise SystemExit(f"unknown repo(s): {', '.join(sorted(unknown))}")
        repos = [r for r in repos if r["name"] in wanted]
    if limit is not None:
        repos = repos[:limit]
    return repos


def percent_tenths(part, total):
    """Percentage rounded *down* to a tenth (as `yonk bench` does), or None."""
    if total == 0:
        return None
    return part * 1000 // total / 10


def fmt_pct(p):
    if p is None:
        return "n/a"
    return f"{p:g}%"


def read_json(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except FileNotFoundError:
        return None


def public_fields(repo, s):
    """The flat per-repo fields of the public run format (`bench/latest.json`),
    copied from a `yonk bench --json` summary. `caught_breaks` and
    `clean_merges_refused` are 0 when the summary has none (a yonk from
    before the field existed)."""
    return {
        "repo": repo["name"],
        "head": repo["commit"][:10],
        "merges": int(s.get("merges", 0)),
        "git_conflicts": int(s.get("git_conflicts", 0)),
        "removed": int(s.get("conflicts_removed", 0)),
        # Of `removed`, those removed only by the version-bump rule
        # (yonk-slg.53); 0 from a yonk that predates the field.
        "removed_by_bump": int(s.get("removed_by_bump", 0)),
        "added": int(s.get("conflicts_added", 0)),
        "caught_breaks": int(s.get("caught_breaks", 0)),
        "clean_merges_refused": int(s.get("clean_merges_refused", 0)),
    }


def combine(repos, workdir):
    out_repos = []
    totals = {k: 0 for k in SUM_KEYS}
    totals["seconds"] = 0.0
    for k in CODE_KEYS:
        totals["code_" + k] = 0
    totals["human"] = {k: 0 for k in HUMAN_KEYS}
    totals["human"]["repos"] = 0
    totals["human"]["differences"] = {k: 0 for k in DIFF_CLASSES}
    totals["human"]["differences_repos"] = 0
    ran = 0
    yonk_version = None
    jobs = None
    for r in repos:
        entry = {k: r[k] for k in ("name", "url", "commit", "language", "max_merges")}
        meta = read_json(os.path.join(workdir, r["slug"] + ".meta.json"))
        if meta is None:
            entry.update(
                status="not_run",
                seconds=None,
                summary=None,
                caught_breaks=None,
                clean_merges_refused=None,
                human=None,
                why=None,
            )
            out_repos.append(entry)
            continue
        yonk_version = yonk_version or meta.get("yonk_version")
        jobs = jobs or meta.get("jobs")
        entry["seconds"] = meta.get("seconds")
        bench = None
        if meta.get("status") == "ok":
            try:
                bench = read_json(os.path.join(workdir, r["slug"] + ".bench.json"))
            except json.JSONDecodeError as e:
                meta = {"status": "error", "error": f"invalid yonk bench JSON: {e}"}
        if bench is None or "summary" not in bench:
            entry["status"] = "error"
            entry["error"] = meta.get("error") or "no yonk bench output"
            entry["summary"] = None
            entry["caught_breaks"] = None
            entry["clean_merges_refused"] = None
            entry["human"] = None
            entry["why"] = None
            out_repos.append(entry)
            continue
        s = bench["summary"]
        entry["status"] = "ok"
        entry["summary"] = s
        entry.update(public_fields(r, s))
        # Merges where Yonk merged cleanly but the result is not the
        # committed human resolution: candidate false clean merges to review.
        entry["differs_from_human_commits"] = [
            m["commit"] for m in bench.get("merges", []) if m.get("yonk_matches_human") is False
        ]
        entry["code"] = code_counts(bench.get("merges", []))
        entry["human"] = human_counts(bench)
        entry["why"] = why_counts(bench)
        out_repos.append(entry)
        ran += 1
        if entry["human"] is not None:
            totals["human"]["repos"] += 1
            for k in HUMAN_KEYS:
                totals["human"][k] += entry["human"][k]
            d = entry["human"]["differences"]
            if d is not None:
                totals["human"]["differences_repos"] += 1
                for k in DIFF_CLASSES:
                    totals["human"]["differences"][k] += d[k]
        for k in CODE_KEYS:
            totals["code_" + k] += entry["code"][k]
        for k in SUM_KEYS:
            totals[k] += int(s.get(k, 0))
        totals["seconds"] += float(entry["seconds"] or 0)
    totals["seconds"] = round(totals["seconds"], 1)
    totals["repos_run"] = ran
    totals["why"] = why_totals(out_repos)
    totals["repos_selected"] = len(repos)
    totals["conflicts_removed_percent"] = percent_tenths(
        totals["conflicts_removed"], totals["git_conflicts"]
    )
    totals["code_conflicts_removed_percent"] = percent_tenths(
        totals["code_conflicts_removed"], totals["code_git_conflicts"]
    )
    return {
        "version": RESULTS_VERSION,
        "generated_at": datetime.datetime.now(datetime.timezone.utc)
        .replace(microsecond=0)
        .isoformat(),
        "yonk_version": yonk_version,
        "jobs": jobs,
        "repos": out_repos,
        "totals": totals,
    }


# Per-tool columns (`tools` in the JSON), in table order.
TOOL_KEYS = [
    "merges",
    "git_conflicts",
    "conflicts_removed",
    "conflicts_added",
    "differs_from_human",
    "false_clean_merges",
    "driver_errors",
]
# The fields of each file kind in a run's `summary.by_kind` (bench/kinds.rs).
KIND_KEYS = ["git_conflicts", "removed", "added"]
# Tools that are not a row of the per-tool table: git is the baseline.
BASELINE = "git"


def parse_tools(spec):
    """The tool names of a --tools LIST, in order, without repeats."""
    out = []
    for t in (spec or "yonk").split(","):
        t = t.strip()
        if t and t not in out:
            out.append(t)
    return out


def tool_counts(bench):
    """The per-tool columns of one `yonk bench --json` document, and its
    `by_kind` split when it has one (runs from before `by_kind` do not)."""
    s = bench.get("summary") or {}
    h = human_counts(bench)
    differs = h["differs_from_human"] if h is not None else int(s.get("differs_from_human", 0) or 0)
    counts = {
        "merges": int(s.get("merges", 0) or 0),
        "git_conflicts": int(s.get("git_conflicts", 0) or 0),
        "conflicts_removed": int(s.get("conflicts_removed", 0) or 0),
        "conflicts_added": int(s.get("conflicts_added", 0) or 0),
        "differs_from_human": differs,
        "false_clean_merges": int(s.get("removed_flagged", 0) or 0),
        "driver_errors": int(s.get("driver_errors", 0) or 0),
    }
    by_kind = s.get("by_kind")
    if by_kind is not None:
        if not isinstance(by_kind, dict) or not all(isinstance(k, dict) for k in by_kind.values()):
            raise ValueError("summary.by_kind is not an object of objects")
        counts["by_kind"] = {
            kind: {f: int(c.get(f, 0) or 0) for f in KIND_KEYS} for kind, c in by_kind.items()
        }
    return counts


def sum_by_kind(runs):
    """The `by_kind` sum over the counts of one tool's runs, or None when
    there is no run or one lacks the split: a partial sum would read as the
    tool's whole count."""
    if not runs or any("by_kind" not in c for c in runs):
        return None
    total = {}
    for c in runs:
        for kind, n in c["by_kind"].items():
            t = total.setdefault(kind, {f: 0 for f in KIND_KEYS})
            for f in KIND_KEYS:
                t[f] += n[f]
    return total


def tool_files(tool):
    """The bench and meta file suffixes of TOOL in the work directory."""
    sfx = "" if tool == "yonk" else "@" + tool
    return sfx + ".bench.json", sfx + ".meta.json"


def tool_run(workdir, slug_, tool):
    """One repo's run of one tool: `{status, error, seconds, counts}`."""
    bench_sfx, meta_sfx = tool_files(tool)
    try:
        meta = read_json(os.path.join(workdir, slug_ + meta_sfx))
    except json.JSONDecodeError as e:
        meta = {"status": "error", "error": f"invalid meta JSON: {e}"}
    if meta is None:
        return {"status": "not_run", "error": None, "seconds": None, "counts": None}
    if not isinstance(meta, dict):
        meta = {"status": "error", "error": "invalid meta JSON: not an object"}
    run = {"status": "error", "error": meta.get("error"), "seconds": meta.get("seconds"), "counts": None}
    if meta.get("status") != "ok":
        run["error"] = run["error"] or "not run"
        return run
    try:
        bench = read_json(os.path.join(workdir, slug_ + bench_sfx))
    except json.JSONDecodeError as e:
        run["error"] = f"invalid yonk bench JSON: {e}"
        return run
    if not isinstance(bench, dict) or not isinstance(bench.get("summary"), dict):
        run["error"] = "no yonk bench output"
        return run
    try:
        counts = tool_counts(bench)
    except (TypeError, ValueError) as e:
        run["error"] = f"invalid yonk bench JSON: {e}"
        return run
    run.update(status="ok", error=None, counts=counts)
    return run


def tools_info(workdir, names):
    """Each tool's `{name, status, driver, version, note}`, from
    WORKDIR/tools.json when bench/run.sh wrote one, else assumed to have run."""
    known = {}
    doc = None
    try:
        doc = read_json(os.path.join(workdir, "tools.json"))
    except json.JSONDecodeError:
        doc = None
    for t in doc if isinstance(doc, list) else []:
        if isinstance(t, dict) and isinstance(t.get("name"), str):
            known[t["name"]] = t
    out = []
    for n in names:
        t = known.get(n, {})
        out.append(
            {
                "name": n,
                "status": t.get("status") or "ok",
                "driver": t.get("driver"),
                "version": t.get("version"),
                "note": t.get("note"),
            }
        )
    return out


def combine_tools(repos, workdir, names):
    """The `tools` object: tool info, every repo's run per tool, and per-tool
    totals over the repos where that tool ran. Each run's counts and each
    total also carry `by_kind`, shaped like `summary.by_kind`."""
    info = tools_info(workdir, names)
    rows = [t for t in info if t["name"] != BASELINE]
    out_repos = []
    counted = {}
    totals = {
        t["name"]: dict({k: 0 for k in TOOL_KEYS}, repos_run=0, seconds=0.0)
        for t in rows
        if t["status"] == "ok"
    }
    for r in repos:
        runs = {}
        for t in rows:
            if t["status"] != "ok":
                runs[t["name"]] = {"status": "skipped", "error": t["note"], "seconds": None, "counts": None}
                continue
            run = tool_run(workdir, r["slug"], t["name"])
            runs[t["name"]] = run
            if run["status"] == "ok":
                tot = totals[t["name"]]
                tot["repos_run"] += 1
                tot["seconds"] = round(tot["seconds"] + float(run["seconds"] or 0), 1)
                for k in TOOL_KEYS:
                    tot[k] += run["counts"][k]
                counted.setdefault(t["name"], []).append(run["counts"])
        out_repos.append({"name": r["name"], "url": r["url"], "runs": runs})
    for name, tot in totals.items():
        by_kind = sum_by_kind(counted.get(name, []))
        if by_kind is not None:
            tot["by_kind"] = by_kind
    return {"tools": info, "repos": out_repos, "totals": totals}


def cell(text):
    """TEXT made safe for one markdown table cell."""
    return " ".join(str(text).split()).replace("|", "\\|")


def tools_markdown(section, repos_selected):
    """The per-tool table under the Yonk one, with a note per skipped tool."""
    lines = [
        "Per tool (git is the baseline; a removed conflict is one git leaves and the tool merges):",
        "",
        "| Repo | Tool | Merges | Git conflicts | Removed | Added over git "
        "| Clean, differs from human | False clean merges (flagged) | Driver errors | Time (s) |",
        "|---|---|--:|--:|--:|--:|--:|--:|--:|--:|",
    ]
    order = [t["name"] for t in section["tools"] if t["name"] != BASELINE and t["status"] == "ok"]

    def cells(c):
        return " | ".join(str(c[k]) for k in TOOL_KEYS)

    for r in section["repos"]:
        name = f"[{r['name']}]({r['url']})"
        for tool in order:
            run = r["runs"][tool]
            if run["status"] != "ok":
                why = "not run" if run["status"] == "not_run" else "error: " + cell(run["error"] or "")
                lines.append(f"| {name} | {tool} | {why} | | | | | | | |")
                continue
            secs = "" if run["seconds"] is None else f"{run['seconds']:.0f}"
            lines.append(f"| {name} | {tool} | {cells(run['counts'])} | {secs} |")
    for tool in order:
        t = section["totals"][tool]
        lines.append(
            f"| **Total ({t['repos_run']} of {repos_selected} repos)** | **{tool}** "
            f"| {cells(t)} | {t['seconds']:.0f} |"
        )
    for t in section["tools"]:
        if t["status"] != "ok":
            lines += ["", f"{t['name']}: skipped ({t['note'] or 'not installed'})."]
    ran = [t for t in section["tools"] if t["status"] == "ok" and t["name"] != BASELINE]
    if ran:
        versions = ", ".join(
            t["version"] if (t["version"] or "").startswith(t["name"]) else f"{t['name']} {t['version'] or 'unknown'}"
            for t in ran
        )
        lines += ["", f"Versions: {versions}."]
    return "\n".join(lines) + "\n"


def headline(t):
    if t["repos_run"] == 0:
        return "No repository was benchmarked."
    scope = f"over {t['merges']} merges in {t['repos_run']} repos"
    if t["git_conflicts"] == 0:
        return f"Yonk would have removed 0 of 0 merge conflicts ({scope}, none conflicted with git)."
    line = (
        f"Yonk would have removed {t['conflicts_removed']} of {t['git_conflicts']} "
        f"conflicted files ({fmt_pct(t['conflicts_removed_percent'])}) {scope}"
    )
    if t["code_git_conflicts"]:
        line += (
            f"; {t['code_conflicts_removed']} of {t['code_git_conflicts']} "
            f"({fmt_pct(t['code_conflicts_removed_percent'])}) in TS/JS, Python and Go files"
        )
    return line + "."


def human_line(t):
    """The "Human resolution" line under the table (files Yonk resolved,
    compared with the human merge commit), or None when no repo reports it."""
    h = t["human"]
    if h["repos"] == 0:
        return None
    line = (
        f"Human resolution: {h['matches_human']} of {h['files_compared']} conflicts "
        f"Yonk removed match exactly, {h['matches_human_ws']} more ignoring whitespace, "
        f"{h['differs_from_human']} differ (false clean candidates)"
    )
    d = h.get("differences")
    if d is not None and h.get("differences_repos") == h["repos"] and h["differs_from_human"]:
        line += (
            f": {d['order_only']} order only, {d['human_only_edit']} human-only edits, "
            f"{d['content']} content"
        )
    if h["repos"] < t["repos_run"]:
        line += f"; {h['repos']} of {t['repos_run']} repos report it"
    return line + "."


def compared(s):
    return f"{s['differs_from_human']} of {s['matches_human'] + s['differs_from_human']}"


def markdown(doc):
    t = doc["totals"]
    lines = [
        headline(t),
        "",
        "| Repo | Language | Merges | Git conflicts | Yonk conflicts | Removed "
        "| Git conflicts (code) | Removed (code) | Removed % (code) "
        "| Added (code) | Clean merges refused | Caught breaks | Clean, differs from human "
        "| Skipped | Time (s) |",
        "|---|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|",
    ]
    for r in doc["repos"]:
        name = f"[{r['name']}]({r['url']})"
        if r["status"] != "ok":
            why = "not run" if r["status"] == "not_run" else "error: " + (r.get("error") or "")
            secs = "" if r["seconds"] is None else f"{r['seconds']:.0f}"
            lines.append(f"| {name} | {r['language']} | {why} | | | | | | | | | | | | {secs} |")
            continue
        s, c = r["summary"], r["code"]
        lines.append(
            f"| {name} | {r['language']} | {s['merges']} | {s['git_conflicts']} "
            f"| {s['yonk_conflicts']} | {s['conflicts_removed']} "
            f"| {c['git_conflicts']} | {c['conflicts_removed']} "
            f"| {fmt_pct(percent_tenths(c['conflicts_removed'], c['git_conflicts']))} "
            f"| {c['conflicts_added']} | {r['clean_merges_refused']} "
            f"| {r['caught_breaks']} | {compared(s)} "
            f"| {s['skipped']} | {r['seconds']:.0f} |"
        )
    lines.append(
        f"| **Total ({t['repos_run']} of {t['repos_selected']} repos)** | | {t['merges']} "
        f"| {t['git_conflicts']} | {t['yonk_conflicts']} | {t['conflicts_removed']} "
        f"| {t['code_git_conflicts']} | {t['code_conflicts_removed']} "
        f"| {fmt_pct(t['code_conflicts_removed_percent'])} "
        f"| {t['code_conflicts_added']} | {t['clean_merges_refused']} "
        f"| {t['caught_breaks']} | {compared(t)} "
        f"| {t['skipped']} | {t['seconds']:.0f} |"
    )
    h = human_line(t)
    if h is not None:
        lines += ["", h]
    w = why_line(t)
    if w is not None:
        lines += ["", w]
    return "\n".join(lines) + "\n"


def main(argv):
    p = argparse.ArgumentParser(prog="aggregate.py")
    sub = p.add_subparsers(dest="cmd", required=True)
    sp = sub.add_parser("merges")
    sp.add_argument("config")
    sp.add_argument("name")
    for name in ("list", "combine"):
        sp = sub.add_parser(name)
        sp.add_argument("config")
        if name == "combine":
            sp.add_argument("workdir")
            sp.add_argument("out_json")
            sp.add_argument("out_md")
        sp.add_argument("--repos", type=int)
        sp.add_argument("--only")
        if name == "combine":
            sp.add_argument("--tools", default="yonk")
    a = p.parse_args(argv)
    if a.cmd == "merges":
        (r,) = load_repos(a.config, only=a.name)
        for m in r.get("merges", []):
            print("\t".join([m["merge"], *m["parents"], m["kind"], str(m.get("pr", ""))]))
        return 0
    repos = load_repos(a.config, a.repos, a.only)
    if a.cmd == "list":
        for r in repos:
            print("\t".join(str(r[k]) for k in ("name", "slug", "url", "commit", "language", "max_merges", "mode")))
        return 0
    doc = combine(repos, a.workdir)
    tools = parse_tools(a.tools)
    per_tool = tools != ["yonk"]
    if per_tool:
        doc["tools"] = combine_tools(repos, a.workdir, tools)
    with open(a.out_json, "w", encoding="utf-8") as f:
        json.dump(doc, f, indent=2, sort_keys=True)
        f.write("\n")
    md = markdown(doc)
    if per_tool:
        md += "\n" + tools_markdown(doc["tools"], doc["totals"]["repos_selected"])
    with open(a.out_md, "w", encoding="utf-8") as f:
        f.write(md)
    sys.stdout.write(md)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
