#!/usr/bin/env python3
"""Merges that git called clean and yonk refused: replay them and count.

    cargo build --release -p yonk
    python3 -I bench/refused-clean/replay.py run [--only REPO] [--jobs N]
    python3 -I bench/refused-clean/replay.py show REPO MERGE FILE
    python3 -I bench/refused-clean/replay.py report [--write]

`run` replays, for each repository of repos.toml, the newest two-parent merges
with one merge base and a file both sides changed: once with plain git and once
with yonk as the merge driver, set up as `yonk setup` does it. It saves, per
file, whether each merged it without a conflict, whether the two texts are the
same and whether each equals the committed file, to results/<repo>.json.
Names, commits and counts only: no source of the repositories is saved.

`show` prints one refused file for the person who judges it. The verdicts go in
verdicts.toml. `report` counts the saved results and verdicts; with --write it
saves results/summary.json, from which README.md and docs/BENCHMARK.md quote.

Needs git 2.42 or newer and network (blob-less clones, kept in --cache).
"""

import argparse
import concurrent.futures
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
RESULTS = os.path.join(HERE, "results")
SUMMARY = os.path.join(RESULTS, "summary.json")
CONFIG = os.path.join(HERE, "repos.toml")
VERDICTS = os.path.join(HERE, "verdicts.toml")
KINDS = ("git_broke", "yonk_wrong", "unsure")
# One row per file: [path, git clean, yonk clean, same text, git as committed,
# yonk as committed]. The last three are null where there is no clean text.
PATH, GIT, YONK, SAME, GIT_COMMITTED, YONK_COMMITTED = range(6)
NEXT_COMMITS = 3
TIMEOUT = 900


def load_config(path=CONFIG):
    with open(path, "rb") as f:
        return tomllib.load(f)


def slug(name):
    return name.replace("/", "-")


def git(repo, *args, env=None, check=True, data=None):
    p = subprocess.run(["git", "-C", repo, *args], input=data, capture_output=True, timeout=TIMEOUT,
                       env={**os.environ, "GIT_TERMINAL_PROMPT": "0", **(env or {})})
    if check and p.returncode:
        raise RuntimeError(f"git {' '.join(args[:4])}: {p.stderr.decode(errors='replace').strip()[-400:]}")
    return p


def out(repo, *args, **kw):
    return git(repo, *args, **kw).stdout.decode(errors="surrogateescape").strip()


def changed(repo, base, side):
    """{path: "M" or "A"} for the regular files `side` changed or added since
    `base`. Without rename detection: a renamed file shows as removed and added."""
    raw = git(repo, "diff-tree", "-r", "-z", "--no-renames", "--no-commit-id", base, side).stdout
    parts = raw.decode(errors="surrogateescape").split("\0")
    found = {}
    for meta, path in zip(parts[::2], parts[1::2]):
        old, new, _, _, status = meta.lstrip(":").split(" ")
        regular = new.startswith("100") and (status == "A" or old.startswith("100"))
        if status in ("M", "A") and regular:
            found[path] = status
    return found


def both_changed(repo, base, ours, theirs):
    a, b = changed(repo, base, ours), changed(repo, base, theirs)
    return sorted(p for p in a if b.get(p) == a[p])


def candidates(repo, head, cap):
    """The newest `cap` merges to replay, and what was passed over."""
    counts = {"merges_seen": 0, "no_merge_base": 0, "several_merge_bases": 0, "no_file_in_common": 0}
    found = []
    for line in out(repo, "rev-list", "--min-parents=2", "--max-parents=2", "--parents", head).split("\n"):
        if len(found) == cap or not line:
            break
        merge, ours, theirs = line.split()
        counts["merges_seen"] += 1
        bases = out(repo, "merge-base", "--all", ours, theirs, check=False).split()
        if len(bases) != 1:
            counts["several_merge_bases" if bases else "no_merge_base"] += 1
            continue
        files = both_changed(repo, bases[0], ours, theirs)
        if not files:
            counts["no_file_in_common"] += 1
            continue
        found.append({"merge": merge, "ours": ours, "theirs": theirs, "base": bases[0], "files": files})
    return found, counts


def prefetch(clone, commits):
    """Fetch in one go the file contents of `commits` that the clone lacks."""
    p = git(clone, "rev-list", "--objects", "--no-object-names", "--missing=print", "--no-walk", "--stdin",
            data="\n".join(commits).encode())
    want = [line[1:] for line in p.stdout.split(b"\n") if line.startswith(b"?")]
    for i in range(0, len(want), 50_000):
        git(clone, "-c", "fetch.negotiationAlgorithm=noop", "fetch", "--quiet", "origin", "--no-tags",
            "--no-write-fetch-head", "--recurse-submodules=no", "--filter=blob:none", "--stdin",
            data=b"\n".join(want[i:i + 50_000]) + b"\n", check=False)


def ensure_clone(cache, repo, url=None):
    clone = os.path.join(cache, slug(repo["name"]))
    if not os.path.isdir(os.path.join(clone, ".git")):
        os.makedirs(cache, exist_ok=True)
        subprocess.run(["git", "clone", "--quiet", "--no-tags", "--no-checkout", "--filter=blob:none",
                        url or f"https://github.com/{repo['name']}", clone], check=True)
    if git(clone, "cat-file", "-e", repo["head"] + "^{commit}", check=False).returncode:
        git(clone, "fetch", "--quiet", "--no-tags", "origin", repo["head"])
    return clone


def attr_tree(clone, yonk, rev, tmp):
    """`rev`'s tree with the root .gitattributes as `yonk setup` leaves it."""
    scratch = tempfile.mkdtemp(dir=tmp)
    try:
        git(scratch, "init", "--quiet")
        path = os.path.join(scratch, ".gitattributes")
        with open(path, "wb") as f:
            f.write(git(clone, "show", f"{rev}:.gitattributes", check=False).stdout)
        # `yonk setup` refuses without a `yonk` on PATH: give it this one.
        shutil.copy2(yonk, os.path.join(tmp, "yonk"))
        subprocess.run([yonk, "setup"], cwd=scratch, check=True, capture_output=True,
                       env={**os.environ, "PATH": tmp + os.pathsep + os.environ.get("PATH", "")})
        with open(path, "rb") as f:
            text = f.read()
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    blob = out(clone, "hash-object", "-w", "--stdin", data=text)
    env = {"GIT_INDEX_FILE": os.path.join(tmp, "attr-index")}
    git(clone, "read-tree", rev, env=env)
    git(clone, "update-index", "--add", "--cacheinfo", f"100644,{blob},.gitattributes", env=env)
    return out(clone, "write-tree", "--missing-ok", env=env)


def merge(clone, ours, theirs, driver=None, attrs=None):
    """Merge `theirs` into `ours` in the work tree; the conflicted paths.
    Without `driver`, this is plain git."""
    git(clone, "reset", "--hard", "--quiet")
    git(clone, "clean", "-fdxq")
    git(clone, "checkout", "--quiet", "--force", "--detach", ours)
    config = ["core.hooksPath=/dev/null", "core.autocrlf=false", "rerere.enabled=false",
              "merge.conflictStyle=merge", "user.name=bench", "user.email=bench@localhost",
              f"merge.yonk.driver={driver or 'git merge-file --marker-size=%L %A %O %B'}"]
    args = [a for c in config for a in ("-c", c)]
    env = {"YONK_STATS": "0"}
    if attrs:
        env["GIT_ATTR_SOURCE"] = attrs
    p = git(clone, *args, "merge", "--no-commit", "--no-ff", "--no-verify", theirs, check=False, env=env)
    raw = git(clone, "ls-files", "--unmerged", "-z").stdout.decode(errors="surrogateescape")
    unmerged = {e.split("\t", 1)[1] for e in raw.split("\0") if e}
    if not os.path.exists(os.path.join(clone, ".git", "MERGE_HEAD")):
        raise RuntimeError("git did not merge: " + p.stderr.decode(errors="replace").strip()[-400:])
    return unmerged


def blob_of_file(clone, path):
    if not os.path.isfile(os.path.join(clone, path)):
        return None
    return out(clone, "hash-object", f"--path={path}", "--", path)


def blobs_at(clone, commit, paths):
    raw = git(clone, "ls-tree", "-z", "--full-tree", commit, "--", *paths).stdout.decode(errors="surrogateescape")
    found = {}
    for entry in raw.split("\0"):
        if entry:
            meta, path = entry.split("\t", 1)
            found[path] = meta.split()[2]
    return found


def file_row(path, git_clean, yonk_clean, git_blob, yonk_blob, committed):
    return [path, git_clean, yonk_clean,
            git_blob == yonk_blob if git_clean and yonk_clean else None,
            git_blob == committed if git_clean else None,
            yonk_blob == committed if yonk_clean else None]


def replay(clone, yonk, m, tmp):
    committed = blobs_at(clone, m["merge"], m["files"])
    sides = []
    for driver, attrs in ((None, None),
                          (f"'{yonk}' merge --marker-size %L %O %A %B %P --theirs-label=%Y",
                           attr_tree(clone, yonk, m["ours"], tmp))):
        unmerged = merge(clone, m["ours"], m["theirs"], driver, attrs)
        sides.append({p: (p not in unmerged, blob_of_file(clone, p)) for p in m["files"]})
    plain, ours = sides
    # A file that neither merge left at its path (a renamed directory) is not a file to compare.
    return [file_row(p, plain[p][0], ours[p][0], plain[p][1], ours[p][1], committed.get(p))
            for p in m["files"]
            if not (plain[p][0] and plain[p][1] is None) and not (ours[p][0] and ours[p][1] is None)]


def refused(rows):
    return [r[PATH] for r in rows if r[GIT] and not r[YONK]]


def next_commits(clone, head, merge_sha, path):
    """The first commits after the merge, on the way to `head`, that touch `path`."""
    when = int(out(clone, "show", "-s", "--format=%ct", merge_sha))
    log = out(clone, "log", "--ancestry-path", "--topo-order", "--reverse", "--no-renames", "--no-merges",
              "--format=%H %ct", f"{merge_sha}..{head}", "--", path)
    return [[sha, int(t) - when] for sha, t in (line.split() for line in log.split("\n")[:NEXT_COMMITS] if line)]


def run_repo(repo, cap, yonk, cache, url=None, results=RESULTS):
    clone = ensure_clone(cache, repo, url)
    found, counts = candidates(clone, repo["head"], cap)
    prefetch(clone, sorted({m[k] for m in found for k in ("ours", "theirs", "base", "merge")}))
    merges, failed, refusals = [], [], []
    with tempfile.TemporaryDirectory() as tmp:
        for n, m in enumerate(found):
            try:
                rows = replay(clone, yonk, m, tmp)
            except (RuntimeError, subprocess.TimeoutExpired) as e:
                failed.append({"merge": m["merge"], "why": str(e)[:200]})
                continue
            merges.append({"merge": m["merge"], "ours": m["ours"], "theirs": m["theirs"], "files": rows})
            refusals += [{"merge": m["merge"], "file": p, "next": next_commits(clone, repo["head"], m["merge"], p)}
                         for p in refused(rows)]
            if n % 25 == 0:
                print(f"{repo['name']}: {n + 1}/{len(found)}, {len(refusals)} refused", file=sys.stderr, flush=True)
    doc = {"repo": repo["name"], "lang": repo["lang"], "head": repo["head"], "cap": cap,
           "yonk": out(ROOT, "rev-parse", "HEAD", check=False),
           "git": subprocess.run(["git", "--version"], capture_output=True, text=True).stdout.split()[-1],
           "counts": {**counts, "replayed": len(merges), "failed": len(failed)},
           "merges": merges, "refused": refusals, "failed": failed}
    os.makedirs(results, exist_ok=True)
    with open(os.path.join(results, slug(repo["name"]) + ".json"), "w") as f:
        write_result(f, doc)
    return doc["counts"]


def write_result(f, doc):
    """One line per merge and per refusal, so a rerun's diff can be read."""
    dump = lambda v: json.dumps(v, separators=(",", ":"))
    lists = ("merges", "refused", "failed")
    f.write("{\n")
    for k, v in doc.items():
        if k not in lists:
            f.write(f"{dump(k)}:{dump(v)},\n")
    f.write(",\n".join(f"{dump(k)}:[" + "".join(("\n" if i == 0 else ",\n") + dump(x) for i, x in enumerate(doc[k]))
                       + "]" for k in lists))
    f.write("\n}\n")


def load_results(config, results=RESULTS):
    docs = []
    for repo in config["repo"]:
        with open(os.path.join(results, slug(repo["name"]) + ".json")) as f:
            docs.append(json.load(f))
    return docs


def to_judge(docs, size, seed):
    """Every refused file, or `size` of them in the order of a seeded hash."""
    keys = [(d["repo"], r["merge"], r["file"]) for d in docs for r in d["refused"]]
    if len(keys) <= size:
        return keys
    order = lambda k: hashlib.sha256(":".join((seed, *k)).encode(errors="surrogateescape")).hexdigest()
    return sorted(keys, key=order)[:size]


def load_verdicts(path=VERDICTS):
    if not os.path.exists(path):
        return {}
    with open(path, "rb") as f:
        entries = tomllib.load(f).get("verdict", [])
    found = {}
    for v in entries:
        key = (v["repo"], v["merge"], v["file"])
        if key in found:
            raise ValueError(f"two verdicts for {key}")
        if v["kind"] not in KINDS:
            raise ValueError(f"unknown kind {v['kind']!r} for {key}")
        if not v.get("why", "").strip():
            raise ValueError(f"no reason for {key}")
        if v["kind"] == "git_broke" and not v.get("repair"):
            raise ValueError(f"git_broke without its repair commit for {key}")
        found[key] = v
    return found


def count_files(docs):
    c = dict.fromkeys(("files", "both_clean", "both_clean_same_text", "both_conflict", "only_yonk_clean",
                       "refused", "git_clean_as_committed", "yonk_clean_as_committed",
                       "only_yonk_clean_as_committed", "refused_git_as_committed"), 0)
    for doc in docs:
        for m in doc["merges"]:
            for r in m["files"]:
                c["files"] += 1
                c["both_clean"] += r[GIT] and r[YONK]
                c["both_clean_same_text"] += bool(r[SAME])
                c["both_conflict"] += not r[GIT] and not r[YONK]
                c["only_yonk_clean"] += r[YONK] and not r[GIT]
                c["refused"] += r[GIT] and not r[YONK]
                c["git_clean_as_committed"] += bool(r[GIT_COMMITTED])
                c["yonk_clean_as_committed"] += bool(r[YONK_COMMITTED])
                c["only_yonk_clean_as_committed"] += bool(not r[GIT] and r[YONK_COMMITTED])
                c["refused_git_as_committed"] += bool(not r[YONK] and r[GIT_COMMITTED])
    return c


def summarize(config, docs, verdicts):
    rules = config["rules"]
    judged = to_judge(docs, rules["sample"], rules["seed"])
    extra = set(verdicts) - set(judged)
    if extra:
        raise ValueError(f"verdicts for files that are not to be judged: {sorted(extra)[:3]}")
    repos = []
    for d in docs:
        kinds = dict.fromkeys(KINDS, 0)
        for key, v in verdicts.items():
            if key[0] == d["repo"]:
                kinds[v["kind"]] += 1
        # A repair other than the merge itself: the project committed git's broken text.
        later = sum(v["kind"] == "git_broke" and v["repair"] != v["merge"]
                    for k, v in verdicts.items() if k[0] == d["repo"])
        repos.append({"repo": d["repo"], "lang": d["lang"], "repaired_later": later,
                      "fixed_in_merge": kinds["git_broke"] - later, "replayed": d["counts"]["replayed"],
                      "failed": d["counts"]["failed"], **count_files([d]), **kinds,
                      "to_judge": sum(k[0] == d["repo"] for k in judged)})
    total = {k: sum(r[k] for r in repos) for k, v in repos[0].items() if isinstance(v, int)}
    total["to_judge_missing"] = len(set(judged) - set(verdicts))
    total["merges_with_git_broke"] = len({(k[0], k[1]) for k, v in verdicts.items() if v["kind"] == "git_broke"})
    return {"yonk": sorted({d["yonk"] for d in docs}), "git": sorted({d["git"] for d in docs}),
            "cap": rules["cap"], "total": total, "repos": repos}


def table(summary):
    rows = ["| Repo | Merges | Files | Refused | git broke it | yonk is wrong | Unsure |",
            "|---|--:|--:|--:|--:|--:|--:|"]
    line = "| {} | {replayed} | {files} | {refused} | {git_broke} | {yonk_wrong} | {unsure} |"
    rows += [line.format(r["repo"], **r) for r in summary["repos"]]
    rows.append(line.format("**All**", **summary["total"]))
    return "\n".join(rows)


def show(clone, yonk, doc, merge_sha, path):
    m = next(m for m in doc["merges"] if m["merge"].startswith(merge_sha))
    entry = next(r for r in doc["refused"] if r["merge"] == m["merge"] and r["file"] == path)
    with tempfile.TemporaryDirectory() as tmp:
        merge(clone, m["ours"], m["theirs"])
        with open(os.path.join(clone, path), "rb") as f:
            plain = f.read()
        merge(clone, m["ours"], m["theirs"], f"'{yonk}' merge --marker-size %L %O %A %B %P --theirs-label=%Y",
              attr_tree(clone, yonk, m["ours"], tmp))
        plain_file = os.path.join(tmp, "git-result")
        with open(plain_file, "wb") as f:
            f.write(plain)
        print(f"== {doc['repo']} {m['merge']} {path}\n== git's clean text -> yonk's conflict")
        sys.stdout.flush()
        subprocess.run(["git", "diff", "--no-index", "--", plain_file, os.path.join(clone, path)])
        base = out(clone, "merge-base", m["ours"], m["theirs"])
        for name, side in (("ours", m["ours"]), ("theirs", m["theirs"])):
            print(f"== base -> {name}", flush=True)
            subprocess.run(["git", "-C", clone, "diff", base, side, "--", path])
        print("== git's clean text -> committed", flush=True)
        committed = os.path.join(tmp, "committed")
        with open(committed, "wb") as f:
            f.write(git(clone, "show", f"{m['merge']}:{path}", check=False).stdout)
        subprocess.run(["git", "diff", "--no-index", "--", plain_file, committed])
        for sha, after in entry["next"]:
            print(f"== next: {sha} (+{after // 60} min)", flush=True)
            subprocess.run(["git", "-C", clone, "show", "--format=%s%n%b", sha, "--", path])
    git(clone, "reset", "--hard", "--quiet")


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("command", choices=("run", "show", "report"))
    ap.add_argument("what", nargs="*", help="show: REPO MERGE FILE")
    ap.add_argument("--yonk", default=os.path.join(ROOT, "target", "release", "yonk"))
    ap.add_argument("--cache", default=os.path.expanduser("~/.cache/yonk-refused-clean"))
    ap.add_argument("--only", action="append")
    ap.add_argument("--jobs", type=int, default=2)
    ap.add_argument("--write", action="store_true")
    a = ap.parse_args(argv)
    config = load_config()
    yonk, cache = os.path.abspath(a.yonk), os.path.abspath(a.cache)
    if a.command == "report":
        summary = summarize(config, load_results(config), load_verdicts())
        print(table(summary))
        print(json.dumps(summary["total"], indent=1))
        if a.write:
            with open(SUMMARY, "w") as f:
                json.dump(summary, f, indent=1)
                f.write("\n")
        return 0
    if not os.path.isfile(yonk):
        ap.error(f"no yonk at {yonk}: build it, or give --yonk")
    if a.command == "show":
        if len(a.what) != 3:
            ap.error("show needs REPO MERGE FILE")
        name, merge_sha, path = a.what
        repo = next(r for r in config["repo"] if r["name"] == name)
        with open(os.path.join(RESULTS, slug(name) + ".json")) as f:
            show(ensure_clone(cache, repo), yonk, json.load(f), merge_sha, path)
        return 0
    repos = [r for r in config["repo"] if not a.only or r["name"] in a.only]
    status = 0
    with concurrent.futures.ThreadPoolExecutor(max_workers=a.jobs) as pool:
        futures = {pool.submit(run_repo, r, config["rules"]["cap"], yonk, cache): r["name"] for r in repos}
        for f in concurrent.futures.as_completed(futures):
            try:
                print(futures[f], json.dumps(f.result()), flush=True)
            except Exception as e:  # one repository's failure must not lose the others
                print(f"{futures[f]}: FAILED: {e}", file=sys.stderr, flush=True)
                status = 1
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
