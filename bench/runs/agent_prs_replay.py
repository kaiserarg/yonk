#!/usr/bin/env python3
"""Make the agent-PR corpus (bench/agent-prs/corpus.toml) replayable by
bench/run.sh, which only replays a repo's own merge history (bead yonk-slg.7.3).

    python3 -I bench/runs/agent_prs_replay.py --cache DIR [--corpus FILE] [--only REPO,REPO]
        [--exclude REPO#PR,...] [--url TEMPLATE]

For each repo of the corpus this fetches, at depth 1, the four commits every
entry names (merge, both parents, base) from https://github.com/<repo>.git
into DIR/src/<slug>, then writes a synthetic history in that repo, one link
per entry, with `git commit-tree`:

    B  = base tree,   parent: the previous link's S (none for the first)
    O  = ours tree,   parent: B
    T  = theirs tree, parent: B
    S  = merge tree,  parents: O, T     (the human/GitHub resolution)

so merge-base(O, T) is exactly the corpus `base`, and `git rev-list --merges`
from the last S lists every entry once. Author, committer and dates are fixed,
so the synthetic shas are the same on every machine. The branch `agent-prs`
points at the last S. A squash entry is replayed the same way: its parents are
the target branch and the PR head, its tree the squash result.

It then writes DIR/agent-prs.repos.toml, a bench/run.sh --config with one
[[repo]] per corpus repo whose `url` is the local synthetic repo, `commit` the
last S and `max_merges` its entry count. Run the benchmark with:

    bash bench/run.sh --config DIR/agent-prs.repos.toml --tools git,yonk,weave,mergiraf ...

With --restacked, also benchmark both bases with yonk bench and print a
Markdown comparison. Use --include REPO#PR,... to bound history downloads.
Only the fetch touches the network; a rerun with DIR in place is offline.
Entries whose commits cannot be fetched are dropped and listed in
DIR/agent-prs.dropped.json. Stop-gap until `yonk bench` replays a merge list
(bead yonk-m0fk).
"""

import argparse
import json
import os
import re
import subprocess
import sys
import tomllib
import tempfile

LANG = {"ts": "typescript", "js": "javascript", "python": "python", "go": "go"}
ENV = {
    "GIT_AUTHOR_NAME": "yonk-bench",
    "GIT_AUTHOR_EMAIL": "bench@yonk.invalid",
    "GIT_COMMITTER_NAME": "yonk-bench",
    "GIT_COMMITTER_EMAIL": "bench@yonk.invalid",
}
EPOCH = 1_700_000_000


def git(repo, *args, env=None, check=True):
    e = dict(os.environ)
    if env:
        e.update(env)
    p = subprocess.run(["git", "-C", repo, *args], capture_output=True, text=True, env=e)
    if check and p.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)}: {p.stderr.strip()}")
    return p


def has(repo, sha):
    return git(repo, "cat-file", "-e", sha + "^{commit}", check=False).returncode == 0


def fetch(repo, url, shas):
    missing = [s for s in shas if not has(repo, s)]
    if not missing:
        return
    # One batched fetch, then one by one for whatever it could not get.
    git(repo, "fetch", "--quiet", "--no-tags", "--depth=1", url, *missing, check=False)
    for s in missing:
        if not has(repo, s):
            git(repo, "fetch", "--quiet", "--no-tags", "--depth=1", url, s, check=False)


def commit_tree(repo, sha, parents, n, msg):
    env = dict(ENV)
    date = f"{EPOCH + n} +0000"
    env["GIT_AUTHOR_DATE"] = env["GIT_COMMITTER_DATE"] = date
    args = ["commit-tree", sha + "^{tree}", "-m", msg]
    for p in parents:
        args += ["-p", p]
    return git(repo, *args, env=env).stdout.strip()


def slug(name):
    return re.sub(r"[^A-Za-z0-9._-]", "-", name)


def absorbed_tip(repo, url, base, target, head):
    # Depth-one corpus snapshots hide the stack. Require a connected path
    # to the recorded base before treating any commit as a candidate.
    def connected():
        return git(repo, "merge-base", "--is-ancestor", base, head, check=False).returncode == 0

    if not connected():
        git(repo, "fetch", "--quiet", "--no-tags", "--depth=201", url, head)
        if not connected():
            raise RuntimeError(f"{head}: recorded base unreachable, deepen the cached history")
    commits = git(repo, "rev-list", "--topo-order", "--ancestry-path",
                  "--max-count=200", f"{base}..{head}").stdout.splitlines()
    target_tree = git(repo, "rev-parse", target + "^{tree}").stdout.strip()
    base_tree = git(repo, "rev-parse", base + "^{tree}").stdout.strip()
    for tip in commits:
        if git(repo, "rev-parse", tip + "^{tree}").stdout.strip() == base_tree:
            continue
        result = git(repo, "merge-tree", "--write-tree", "--no-messages",
                     "--merge-base=" + base, target, tip, check=False)
        if result.returncode not in (0, 1):
            raise RuntimeError(result.stderr)
        if result.returncode == 0 and result.stdout.strip() == target_tree:
            return tip
    return None


def compare(repo, url, entry, recorded, yonk):
    ours, theirs = entry["parents"]
    tip = absorbed_tip(repo, url, entry["base"], ours, theirs)
    revisions = [recorded]
    if tip:
        # Give both sides exactly one common ancestor, even if the fetched
        # history has other merge bases. Keep the human tree unchanged.
        o = commit_tree(repo, ours, [tip], 0, "restacked ours")
        t = commit_tree(repo, theirs, [tip], 1, "restacked theirs")
        revisions.append(commit_tree(repo, entry["merge"], [o, t], 2, "restacked merge"))
    with tempfile.NamedTemporaryFile(mode="w") as merges:
        print(*revisions, sep="\n", file=merges, flush=True)
        output = subprocess.check_output([yonk, "bench", "--merges", merges.name,
                                          "--json", "--jobs", "1"], cwd=repo)
    counts = {m["commit"]: len(m["yonk_conflicted_files"]) for m in json.loads(output)["merges"]}
    # A skipped replay must never count as a clean merge.
    return tip, counts[recorded], counts[revisions[-1]]


def main(argv):
    here = os.path.dirname(os.path.abspath(__file__))
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--cache", required=True)
    ap.add_argument("--corpus", default=os.path.join(here, "..", "agent-prs", "corpus.toml"))
    ap.add_argument("--only", default="")
    ap.add_argument(
        "--exclude",
        default="",
        help="REPO#PR,... entries to leave out (each one listed with the reason in DIR/agent-prs.dropped.json)",
    )
    ap.add_argument("--url", default="https://github.com/{repo}.git", help="clone URL template (tests use a local path)")
    ap.add_argument("--restacked", action="store_true", help="compare conflicted files with Yonk over both bases")
    ap.add_argument("--yonk", default="yonk", help="Yonk executable for --restacked")
    ap.add_argument("--include", help="only these REPO#PR,... entries")
    a = ap.parse_args(argv)
    if os.path.dirname(a.yonk):
        a.yonk = os.path.abspath(a.yonk)
    include = set(a.include.split(",")) if a.include else set()
    rows = []
    with open(a.corpus, "rb") as f:
        merges = tomllib.load(f)["merge"]
    only = {s for s in a.only.split(",") if s}
    exclude = {s for s in a.exclude.split(",") if s}
    cache = os.path.abspath(a.cache)
    os.makedirs(os.path.join(cache, "src"), exist_ok=True)
    repos = {}
    out, dropped = [], []
    for m in merges:
        if include and f"{m['repo']}#{m['pr']}" not in include:
            continue
        if f"{m['repo']}#{m['pr']}" in exclude:
            dropped.append({"repo": m["repo"], "pr": m["pr"], "merge": m["merge"], "excluded": True})
        elif not only or m["repo"] in only:
            repos.setdefault(m["repo"], []).append(m)
    for name, entries in repos.items():
        src = os.path.join(cache, "src", slug(name))
        url = a.url.format(repo=name)
        if not os.path.isdir(os.path.join(src, ".git")):
            subprocess.run(["git", "init", "--quiet", src], check=True)
        print(f"== {name}: fetching {len(entries)} entries", file=sys.stderr)
        shas = []
        for m in entries:
            for s in (m["merge"], *m["parents"], m["base"]):
                if s not in shas:
                    shas.append(s)
        fetch(src, url, shas)
        prev, n, kept = None, 0, 0
        for m in entries:
            need = (m["merge"], *m["parents"], m["base"])
            lost = [s for s in need if not has(src, s)]
            if lost:
                dropped.append({"repo": name, "pr": m["pr"], "merge": m["merge"], "missing": lost})
                continue
            tag = f"{name}#{m['pr']} {m['kind']} {m['agent']} {m['merge']}"
            b = commit_tree(src, m["base"], [prev] if prev else [], n, f"base of {tag}")
            o = commit_tree(src, m["parents"][0], [b], n + 1, f"ours of {tag}")
            t = commit_tree(src, m["parents"][1], [b], n + 1, f"theirs of {tag}")
            prev = commit_tree(src, m["merge"], [o, t], n + 2, f"Merge {tag}")
            if a.restacked:
                rows.append((f"{name}#{m['pr']}", *compare(src, url, m, prev, a.yonk)))
            n += 3
            kept += 1
        if prev is None:
            print(f"   {name}: no entry could be fetched", file=sys.stderr)
            continue
        git(src, "update-ref", "refs/heads/agent-prs", prev)
        git(src, "symbolic-ref", "HEAD", "refs/heads/agent-prs")
        print(f"   {kept} of {len(entries)} entries, head {prev}", file=sys.stderr)
        out.append((name, src, prev, LANG.get(entries[0]["lang"], entries[0]["lang"]), kept))
    toml = os.path.join(cache, "agent-prs.repos.toml")
    with open(toml, "w") as f:
        f.write("# Generated by bench/runs/agent_prs_replay.py from bench/agent-prs/corpus.toml.\n")
        for name, src, head, lang, kept in out:
            f.write(
                f'\n[[repo]]\nname = "{name}"\nurl = "{src}"\ncommit = "{head}"\n'
                f'language = "{lang}"\nmax_merges = {kept}\n'
            )
    with open(os.path.join(cache, "agent-prs.dropped.json"), "w") as f:
        json.dump(dropped, f, indent=1)
    print(f"wrote {toml} ({sum(r[4] for r in out)} entries, {len(dropped)} dropped)", file=sys.stderr)
    if a.restacked:
        print("| PR | Absorbed tip | Yonk recorded conflicts | Yonk restacked conflicts |")
        print("|---|---|---:|---:|")
        for pr, tip, recorded, restacked in rows:
            print(f"| {pr} | {tip or 'recorded base'} | {recorded} | {restacked} |")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
