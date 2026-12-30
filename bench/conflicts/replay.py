#!/usr/bin/env python3
"""Replay every real conflict a rival tool merges and Yonk left (bead yonk-cw5k9.1).

    cargo build --release -p yonk
    python3 -I bench/conflicts/replay.py [--yonk PATH] [--cache DIR] [--only REPO]
        [--shape REASON[/DETAIL]] [--jobs N] [--save]
    python3 -I bench/conflicts/replay.py --show [MERGE:]FILE

Says, file by file, what today's `yonk` does with each file of cases.json:

    right                the result was read by hand and is right
    right (same tokens)  only the layout differs from a result read as right
    conflict             Yonk still leaves it in conflict
    needs a check        clean, but nobody has read this result
    wrong                a result read by hand as a false clean merge
    failed               yonk or git stopped before the merge was done
    cannot rebuild       a commit is gone, or git no longer conflicts there

Each merge runs in both side orders; a file's state is the worse of the two.
Exit code: 1 when a file is wrong, else 2 when one failed or cannot be
rebuilt, else 0.

The first run clones the repos without file contents, copies what each merge
needs into a tiny git repo in the cache (default ~/.cache/yonk-conflicts, never
inside this repo) and deletes the clones. Later runs need no network. Only the
inputs are cached, never a result.

    python3 -I bench/conflicts/replay.py --make-cases --yonk P --weave P --mergiraf P
        [--run DIR ...]

writes cases.json again from the benchmark runs in RUNS (or each --run) and
their hand checks: it reruns the rivals to confirm the recorded hashes and to
add token hashes, and keeps the verdicts on Yonk's own results. A result that
cases.json already has stays as it is. It never makes up a verdict.

Tests: python3 -m unittest discover -s bench/conflicts
"""

import argparse
import collections
import concurrent.futures
import hashlib
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
# Newest first, so that a new run is added above the older cases.
RUNS = tuple(os.path.join(ROOT, "bench", "runs", name) for name in (
    "20261225T134119Z-agent-prs-pairs-5-repos", "20261224T133608Z-agent-prs-all"))
CASES = os.path.join(HERE, "cases.json")
STATUS = os.path.join(HERE, "status.json")
CACHE = os.path.join("~", ".cache", "yonk-conflicts")

RIGHT, TOKENS, CONFLICT, CHECK, WRONG, FAILED, GONE = STATES = (
    "right", "right (same tokens)", "conflict", "needs a check", "wrong", "failed", "cannot rebuild")
ORDERS = ("ours<-theirs", "theirs<-ours")
# A result's token_hash(). Secret scanners take a hash named `tokens`, its name
# until bead yonk-cw5k9.29, for a leaked secret; older results still have it.
SAME_CODE, OLD_SAME_CODE = "same_code_sha256", "tokens"
# The reason of a false clean file that Yonk did not leave in conflict.
MERGED = "merged"
MERGE_KEYS = ("repo", "url", "merge", "parents", "base", "pr", "prs")
# The extensions whose files can call each other's methods (`family` in
# crates/yonk-core/src/checks/crossfile_conflicts.rs).
FAMILIES = ((".ts", ".mts", ".cts", ".tsx", ".js", ".mjs", ".cjs", ".jsx"), (".py", ".pyi"), (".go",),
            (".rs",), (".java",))
# A method call, as `added_calls` there reads one, and a name that may be
# defined where it stands: no `.` before it, and what a definition has after it.
CALL = re.compile(r"\.([\w$]+)(?=\(|\?\.\(|<|::<)")
DEFINED = re.compile(r"(?<![\w$.])([\w$]+)(?=\s*[(<=:?!{])")


def _load(name, *path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(ROOT, *path))
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


bench = _load("conflicts_pairs_replay", "bench", "runs", "agent_pairs_replay.py")
git, out, slug = bench.git, bench.out, bench.slug


class Gone(Exception):
    """The merge cannot be rebuilt."""


class Failed(Exception):
    """A tool did not finish the merge."""


# ---------------------------------------------------------------- tokens

JSX = (".js", ".jsx", ".tsx")
TOKEN_TYPES = (".ts", ".go", ".json") + JSX
# In Go a blank line after these comments changes what they mean.
GO_LAYOUT = re.compile(r'^\s*(//go:|// ?\+build)|^\s*import\s+"C"', re.M)
SIMPLE = re.compile(
    r"(?P<nl>\n)|(?P<cr>\r)|(?P<space>[ \t\f\v]+)|(?P<comment>//[^\n]*|/\*[\s\S]*?\*/)"
    r"|(?P<string>'(?:\\[\s\S]|[^'\\\n])*'|\"(?:\\[\s\S]|[^\"\\\n])*\")"
    r"|(?P<word>[\w$]+)|(?P<op>[-+*%=<>!&|^~?:.]+)")


class Stray(Exception):
    pass


def _template(text, i):
    """The end of the JavaScript template literal that opens at `i`."""
    i += 1
    while i < len(text):
        if text[i] == "\\":
            i += 2
        elif text[i] == "`":
            return i + 1
        elif text.startswith("${", i):
            depth, i = 1, i + 2
            while depth:
                kind, end = _next(text, i, False)
                if kind == "rest":
                    raise Stray  # it may have swallowed the closing brace
                depth += {"{": 1, "}": -1}.get(text[i:end], 0) if kind == "other" else 0
                i = end
        else:
            i += 1
    raise Stray


def _next(text, i, go):
    """Kind and end of the token at `i`."""
    if i >= len(text):
        raise Stray
    m = SIMPLE.match(text, i)
    if m:
        return m.lastgroup, m.end()
    c = text[i]
    if c == "`":
        end = text.find("`", i + 1) + 1 if go else _template(text, i)
        if not end:
            raise Stray
        return "string", end
    if c in "'\"" or text.startswith("/*", i):
        raise Stray
    if c == "/" and not go and text[i - 1:i] != "<":
        # A division or a regular expression, where spaces count: keep the
        # rest of the line as it is, if nothing that opens there can go on.
        end = text.find("\n", i)
        end = len(text) if end < 0 else end
        if re.search(r"['\"`]|/\*", text[i:end]):
            raise Stray
        return "rest", end
    return "other", i + 1


def tokens(path, data):
    """The tokens of a file, for comparing two layouts of the same code. None
    where layout may carry meaning or the file cannot be read for sure."""
    ext = os.path.splitext(path)[1]
    if ext not in TOKEN_TYPES:
        return None
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        return None
    go, jsx = ext == ".go", ext in JSX
    if go and GO_LAYOUT.search(text):
        return None
    got, i = [], 0
    try:
        while i < len(text):
            kind, end = _next(text, i, go)
            tok, i = text[i:end], end
            if kind == "nl":
                if jsx and got and got[-1].isspace() and got[-1] not in "\r\n":
                    got.pop()  # spaces at the end of a line
                if not got or got[-1] == "\n" or not jsx and got[-1] in ("(", "[", "{", ",", ";"):
                    continue
            elif kind == "space":
                # JSX text keeps its spaces, but not a line's indentation.
                if not jsx or not got or got[-1] == "\n":
                    continue
            elif not jsx and tok in (")", "]", "}", ",") and got and got[-1] == "\n":
                got.pop()
            got.append(tok)
    except (Stray, RecursionError):
        return None
    while got and got[-1].isspace() and got[-1] != "\r":
        got.pop()
    return got


def token_hash(path, data):
    got = tokens(path, data)
    if got is None:
        return None
    return hashlib.sha256(json.dumps(["yonk-conflicts tokens 1", *got]).encode()).hexdigest()


# ----------------------------------------------------------------- judge

def same_code(result):
    """The token hash of a result in cases.json, under its new or old name."""
    return result[SAME_CODE if SAME_CODE in result else OLD_SAME_CODE]


def judge(case, data):
    """What the hand checks say about a clean result (None: no file)."""
    if data is None:
        return CHECK
    sha = hashlib.sha256(data).hexdigest()
    said = {r["verdict"] for r in case["results"] if r["sha256"] == sha}
    if said:
        return {("right",): RIGHT, ("false_clean",): WRONG}.get(tuple(said), CHECK)
    toks = token_hash(case["path"], data)
    said = {r["verdict"] for r in case["results"] if toks and same_code(r) == toks}
    return {("right",): TOKENS, ("false_clean",): WRONG}.get(tuple(said), CHECK)


def worst(states):
    return max(states, key=STATES.index)


# ----------------------------------------------------------------- cache

def cache_dir(path):
    """The cache folder, refused inside this repo: the sources of the
    replayed repos must never be committed here."""
    path = os.path.realpath(os.path.expanduser(path))
    near = path
    while not os.path.isdir(near):
        near = os.path.dirname(near)

    def common(d):
        p = git(d, "rev-parse", "--path-format=absolute", "--git-common-dir", check=False)
        return os.path.realpath(p.stdout.decode().strip()) if p.returncode == 0 else None

    inside = os.path.commonpath([path, os.path.realpath(ROOT)]) == os.path.realpath(ROOT)
    if inside or common(near) is not None and common(near) == common(ROOT):
        raise SystemExit(f"--cache {path} is inside this repo; pick a folder outside it")
    os.makedirs(path, exist_ok=True)
    return path


def entry_dir(cache, merge, paths):
    key = json.dumps(["2", {k: merge.get(k) for k in MERGE_KEYS}, sorted(paths)])
    digest = hashlib.sha256(key.encode()).hexdigest()[:12]
    return os.path.join(cache, "merges", slug(merge["repo"]), f"{merge['merge'][:12]}-{digest}")


def changed(clone, base, side):
    """[{names}] of each file `side` changed since `base`; a rename has two."""
    raw = git(clone, "diff", "--name-status", "-z", "-M", "-l7000", base, side).stdout.decode("utf-8", "surrogateescape")
    parts, got = iter(raw.split("\0")), []
    for status in parts:
        if status:
            got.append({next(parts) for _ in range(2 if status[0] in "RC" else 1)})
    return got


def tree(clone, rev):
    """{path: "mode sha"} of a commit."""
    raw = git(clone, "ls-tree", "-r", "-z", rev).stdout.decode("utf-8", "surrogateescape")
    got = {}
    for line in filter(None, raw.split("\0")):
        meta, path = line.split("\t", 1)
        mode, _, sha = meta.split(" ")
        got[path] = f"{mode} {sha}"
    return got


def blobs_text(clone, specs):
    """{spec: text} of the `rev:path` specs the clone has."""
    data = git(clone, "cat-file", "--batch", data="".join(s + "\n" for s in specs).encode("utf-8", "surrogateescape")).stdout
    got, i = {}, 0
    for spec in specs:
        end = data.index(b"\n", i)
        head, i = data[i:end].split(b" "), end + 1
        if head[-1] != b"missing":
            size = int(head[-1])
            got[spec] = data[i:i + size].decode("utf-8", "replace")
            i += size + 1
    return got


def crossfile_files(clone, revs, paths, changes):
    """The other files the merge driver's cross-file rule reads for `paths`
    (`find_deleted_call` in crates/yonk/src/merge_cmd.rs): every file of their
    language that a side changed, and each unchanged one that may still define
    a method one side calls and the other may have deleted. A file too many is
    harmless: yonk decides."""
    keep = set()
    for family in FAMILIES:
        mine = [p for p in paths if p.endswith(family)]
        if not mine:
            continue
        changed_too = {p for names in changes for p in names if p.endswith(family)}
        keep |= changed_too
        text = blobs_text(clone, [f"{rev}:{p}" for rev in revs.values() for p in sorted(changed_too | set(mine))])

        def read(side, path):
            return text.get(f"{revs[side]}:{path}", "")

        calls = {"ours": set(), "theirs": set()}
        for path in mine:
            old = {line.strip() for line in read("base", path).split("\n")}
            for side, names in calls.items():
                for line in read(side, path).split("\n"):
                    if line.strip() not in old:
                        names.update(CALL.findall(line.strip()))
        # Called by one side and defined less often by the other: may be deleted.
        lost = set()
        for path in changed_too:
            before = collections.Counter(DEFINED.findall(read("base", path)))
            for side, other in (("ours", "theirs"), ("theirs", "ours")):
                if calls[other]:
                    after = collections.Counter(DEFINED.findall(read(side, path)))
                    lost |= {n for n in calls[other] if after[n] < before[n]}
        if not lost:
            continue
        args = ["grep", "--no-color", "--no-recurse-submodules", "-l", "-z", "-I", "-w", "-F"]
        args += [x for name in sorted(lost) for x in ("-e", name)]
        args += [revs["base"], "--", *("*" + ext for ext in family)]
        hits = git(clone, *args, check=False)
        if hits.returncode > 1:
            raise Failed("git grep: " + hits.stderr.decode(errors="replace").strip())
        hits = [h for h in hits.stdout.decode("utf-8", "surrogateescape").split("\0") if h]
        found = blobs_text(clone, [h for h in hits if h.partition(":")[2] not in changed_too])
        keep |= {spec.partition(":")[2] for spec, body in found.items() if not lost.isdisjoint(DEFINED.findall(body))}
    return keep


def init(repo):
    git(repo, "init", "--quiet")
    for k, v in (("merge.conflictStyle", "merge"), ("rerere.enabled", "false"),
                 ("core.autocrlf", "false"), ("core.checkStat", "default"), ("gc.auto", "0")):
        git(repo, "config", k, v)


def build(clone, merge, paths, dest):
    """Copy what the drivers read of one merge into a tiny repo: the files both
    sides changed, every .gitattributes and every package.json, and the files
    the cross-file rule reads (crossfile_files())."""
    ours, theirs = merge["parents"]
    here = bench.present(clone, merge["parents"])
    gone = [p for p in merge["parents"] if p not in here]
    if gone:
        raise Gone("the remote no longer has " + " ".join(gone))
    bases = out(clone, "merge-base", "--all", ours, theirs).split()
    if len(bases) != 1:
        raise Gone(f"{len(bases)} merge bases")
    revs = {"base": bases[0], "ours": ours, "theirs": theirs}
    a, b = changed(clone, bases[0], ours), changed(clone, bases[0], theirs)
    both = set().union(*a) & set().union(*b)
    keep = set(paths).union(*(names for names in a + b if names & both))
    keep |= crossfile_files(clone, revs, paths, a + b)
    trees = {side: tree(clone, rev) for side, rev in revs.items()}
    keep |= {p for t in trees.values() for p in t
             if os.path.basename(p) in (".gitattributes", "package.json") and "node_modules" not in p.split("/")}
    os.makedirs(os.path.dirname(dest), exist_ok=True)
    tmp = tempfile.mkdtemp(prefix=".new-", dir=os.path.dirname(dest))
    try:
        repo = os.path.join(tmp, "repo")
        os.mkdir(repo)
        init(repo)
        # A submodule's commit is in no tree of this repo; its entry is enough.
        blobs = {t[p].split(" ")[1] for t in trees.values() for p in keep
                 if p in t and not t[p].startswith("160000")}
        # A pack holds the blobs byte for byte, whatever .gitattributes says.
        pack = git(clone, "pack-objects", "--stdout", "--quiet", data="".join(s + "\n" for s in sorted(blobs)).encode())
        git(repo, "index-pack", "--stdin", data=pack.stdout)
        parent = []
        for side in ("base", "ours", "theirs"):
            env = {"GIT_INDEX_FILE": os.path.join(tmp, "index-" + side)}
            info = "".join(f"{trees[side][p]}\t{p}\0" for p in sorted(keep) if p in trees[side])
            git(repo, "update-index", "--add", "-z", "--index-info", env=env, data=info.encode("utf-8", "surrogateescape"))
            who = {f"GIT_{w}_{k}": v for w in ("AUTHOR", "COMMITTER")
                   for k, v in (("NAME", "yonk-bench"), ("EMAIL", "bench@yonk.invalid"), ("DATE", "1700000000 +0000"))}
            commit = out(repo, "commit-tree", "-m", side, *parent, out(repo, "write-tree", env=env), env=who)
            git(repo, "update-ref", "refs/tags/" + side, commit)
            parent = parent or ["-p", commit]
        # Plain git must still conflict on each file, or this is another merge.
        with checkout(repo, "ours", tmp) as (wt, hooks):
            left = bench.merge_again(wt, out(wt, "rev-parse", "theirs"), "false", "HEAD", hooks)
            finished(wt)
        for side in revs:
            os.unlink(os.path.join(tmp, "index-" + side))
        with open(os.path.join(tmp, "entry.json"), "w") as f:
            json.dump({"git_clean": sorted(set(paths) - left)}, f)
        try:
            os.rename(tmp, dest)
        except OSError:
            if not os.path.isdir(dest):  # else another run was first
                raise
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def fill(cache, merges, jobs, log):
    """Build the missing entries; {merge id: why it cannot be rebuilt}."""
    todo, errors = collections.defaultdict(list), {}
    for m in merges:
        if not os.path.isdir(entry_dir(cache, m, m["paths"])):
            todo[m["repo"]].append(m)

    def one(repo):
        entries = todo[repo]
        with tempfile.TemporaryDirectory(prefix="clone-", dir=cache) as work:
            try:
                bench.prepare(entries, work)
            except (RuntimeError, subprocess.CalledProcessError) as e:
                errors.update({m["merge"]: str(e) for m in entries})
                return
            clone = os.path.join(work, "repos", slug(repo))
            for m in entries:
                try:
                    build(clone, m, m["paths"], entry_dir(cache, m, m["paths"]))
                except (Gone, Failed, RuntimeError) as e:
                    errors[m["merge"]] = str(e)
        log(f"rebuilt {repo}: {sum(m['merge'] not in errors for m in entries)} of {len(entries)} merges")

    with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
        list(pool.map(one, todo))
    return errors


# ---------------------------------------------------------------- replay

class checkout:
    """A throwaway copy of a tiny repo with `side` checked out."""

    def __init__(self, repo, side, tmp=None):
        self.args = repo, side
        self.dir = tempfile.TemporaryDirectory(dir=tmp)

    def __enter__(self):
        repo, side = self.args
        wt, hooks = os.path.join(self.dir.name, "wt"), os.path.join(self.dir.name, "hooks")
        os.mkdir(hooks)
        shutil.copytree(repo, wt, symlinks=True)
        git(wt, "-c", f"core.hooksPath={hooks}", "checkout", "--quiet", "--force", "--detach", side)
        return wt, hooks

    def __exit__(self, *_):
        self.dir.cleanup()


def finished(wt):
    """merge_again() ignores git's exit code. A merge git gave up on leaves
    ours in the worktree, which must not be taken for a result."""
    if git(wt, "rev-parse", "--quiet", "--verify", "MERGE_HEAD", check=False).returncode:
        raise Failed("git stopped before the merge was done")


def content(wt, path):
    full = os.path.join(wt, path)
    if os.path.islink(full) or not os.path.isfile(full):
        return None
    with open(full, "rb") as f:
        return f.read()


def merge_tiny(repo, order, paths, driver, yonk):
    """{path: (conflicted, bytes)} of one merge with one tool."""
    ours, theirs = order.split("<-")
    with checkout(repo, ours) as (wt, hooks):
        tmp = os.path.dirname(wt)
        attrs = bench.attr_tree(wt, yonk, tmp)
        crashed = os.path.join(tmp, "crashed")
        # git takes a driver that crashes for one that left a conflict.
        line = f"{driver} || {{ s=$?; [ $s = 1 ] || echo $s >>'{crashed}'; exit $s; }}"
        left = bench.merge_again(wt, out(wt, "rev-parse", theirs), line, attrs, hooks)
        if os.path.exists(crashed):
            with open(crashed) as f:
                raise Failed("the merge driver exited with " + ", ".join(sorted(set(f.read().split()))))
        finished(wt)
        return {p: (p in left, content(wt, p)) for p in paths}


def replay(cache, merges, cases, yonk, errors, jobs):
    """[(case, {order: state}, {order: bytes}, note)] in the order of `cases`."""
    by_merge = collections.defaultdict(list)
    for c in cases:
        by_merge[c["merge"]].append(c)
    driver = bench.driver_line("yonk", argparse.Namespace(yonk=yonk))

    def one(job):
        m, order = job
        mine = by_merge[m["merge"]]
        if m["merge"] in errors:
            return {id(c): (GONE, None, errors[m["merge"]]) for c in mine}
        entry = entry_dir(cache, m, m["paths"])
        with open(os.path.join(entry, "entry.json")) as f:
            clean = json.load(f)["git_clean"]
        try:
            done = merge_tiny(os.path.join(entry, "repo"), order, [c["path"] for c in mine], driver, yonk)
        except (Failed, RuntimeError, subprocess.CalledProcessError) as e:
            return {id(c): (FAILED, None, str(e)) for c in mine}
        got = {}
        for c in mine:
            left, data = done[c["path"]]
            if c["path"] in clean:
                got[id(c)] = GONE, None, "plain git merges this file cleanly"
            else:
                got[id(c)] = CONFLICT if left else judge(c, data), data, None
        return got

    work = [(m, o) for m in merges for o in ORDERS]
    with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
        done = {(m["merge"], o): r for (m, o), r in zip(work, pool.map(one, work))}
    rows = []
    for c in cases:
        got = {o: done[c["merge"], o][id(c)] for o in ORDERS}
        rows.append((c, {o: g[0] for o, g in got.items()}, {o: g[1] for o, g in got.items()},
                     next((g[2] for g in got.values() if g[2]), None)))
    return rows


# ---------------------------------------------------------------- output

def shape(case):
    return case["reason"] + (f"/{case['detail']}" if case["detail"] else "")


def table(rows):
    """Counts per shape, biggest first, as a markdown table."""
    seen = [s for s in STATES if any(worst(r[1].values()) == s for r in rows)]
    groups = collections.defaultdict(collections.Counter)
    for c, states, _, _ in rows:
        for name in (shape(c), "all"):
            groups[name][worst(states.values())] += 1
    lines = ["| Why Yonk left it | Files | " + " | ".join(seen) + " |", "|---|--:|" + "--:|" * len(seen)]
    for name, n in sorted(groups.items(), key=lambda g: (g[0] == "all", -g[1].total(), g[0])):
        lines.append(f"| {name} | {n.total()} | " + " | ".join(str(n[s]) for s in seen) + " |")
    return "\n".join(lines)


def report(rows):
    lines = []
    for c, states, _, note in rows:
        line = f"{worst(states.values()):<20} {c['repo']} {c['merge'][:12]} {c['path']} [{shape(c)}]"
        if len(set(states.values())) > 1:
            line += " (" + ", ".join(f"{o}: {s}" for o, s in states.items()) + ")"
        lines.append(line + (f": {note}" if note else ""))
    return "\n".join(lines) + "\n\n" + table(rows)


def show(cache, merge, row, write):
    """The three versions and Yonk's result. To the terminal only: some of
    these repos are not under an open-source license."""
    c, states, data, note = row
    repo = os.path.join(entry_dir(cache, merge, merge["paths"]), "repo")

    def part(title, text):
        write(f"===== {title}\n".encode())
        write(text if not text or text.endswith(b"\n") else text + b"\n")

    if os.path.isdir(repo):
        for side in ("base", "ours", "theirs"):
            got = git(repo, "show", f"{side}:{c['path']}", check=False)
            part(side if got.returncode == 0 else side + ": no such file", got.stdout)
    for order in ORDERS:
        if order != ORDERS[0] and data[order] == data[ORDERS[0]]:
            continue
        part(f"yonk, {order}: {states[order]}" + (f" ({note})" if note else ""), data[order] or b"")
        if states[order] == CHECK and data[order] is not None:
            part("to record a verdict, add to this file's results in cases.json", json.dumps({
                "tool": "yonk", "verdict": "right | false_clean | unsure",
                "sha256": hashlib.sha256(data[order]).hexdigest(),
                SAME_CODE: token_hash(c["path"], data[order])}).encode())


def status(rows, version):
    commit = out(ROOT, "rev-parse", "HEAD")
    if out(ROOT, "status", "--porcelain", "--", "crates", "Cargo.toml", "Cargo.lock"):
        commit += "+changes"
    counts = collections.Counter(worst(r[1].values()) for r in rows)
    return {"yonk": {"version": version, "commit": commit},
            "counts": {s: counts[s] for s in STATES if counts[s]},
            "files": [{"repo": c["repo"], "merge": c["merge"], "path": c["path"],
                       "state": worst(states.values()), "orders": states} for c, states, _, _ in rows]}


def dump(path, doc):
    with open(path, "w", encoding="utf-8") as f:
        json.dump(doc, f, indent=1, ensure_ascii=False)
        f.write("\n")


# ------------------------------------------------------------ make cases

def list_cases(runs, kept=()):
    """merges and cases of the run directories, in that order, without token
    hashes. `kept`: old cases. Their results stay as they are, and so do their
    verdicts on Yonk's own results. A file that two runs have is one case, with
    the reason of the first run and the results of both."""
    old = {(c["merge"], c["path"]): c["results"] for c in kept}
    merges, cases = {}, {}
    for run in runs:
        for merge, case in run_cases(run):
            key = merge["merge"], case["path"]
            merges.setdefault(merge["merge"], merge)
            have = cases.setdefault(key, {**case, "results": []})["results"]
            have += [r for r in case["results"] if not any(same_result(r, h) for h in have)]
    for key, case in cases.items():
        before = old.get(key, [])
        case["results"] = [next((dict(o) for o in before if same_result(r, o)), r) for r in case["results"]]
        case["results"] += [o for o in before if o["tool"] == "yonk"
                            and not any(same_result(o, r) for r in case["results"])]
    return {"runs": [os.path.basename(run) for run in runs], "merges": list(merges.values()),
            "cases": list(cases.values())}


def same_result(a, b):
    return all(a[k] == b[k] for k in ("tool", "verdict", "sha256"))


def run_cases(run):
    """[(merge, case)] of one run directory."""
    files = bench.load_run(run)
    with open(os.path.join(run, "checks.json")) as f:
        checks = json.load(f)
    why = {(m, p): key for key, g in bench.losses(files, checks) for _, m, p in g["files"]}
    for c in checks:
        key = c["merge"], c["path"]
        if c["verdict"] == "false_clean":
            why.setdefault(key, ((files[key]["why"] or (MERGED,))[0], None))
    with open(os.path.join(run, "corpus.toml"), "rb") as f:
        corpus = {m["merge"]: m for m in tomllib.load(f)["merge"]}
    got = []
    for merge, path in sorted(why, key=lambda k: (corpus[k[0]]["repo"], k)):
        reason, detail = why[merge, path]
        results = [{"tool": c["tool"], "verdict": c["verdict"], "sha256": c["result_sha256"], SAME_CODE: None}
                   for c in checks if (c["merge"], c["path"]) == (merge, path)]
        m = {k: corpus[merge][k] for k in MERGE_KEYS if k in corpus[merge]}
        got.append((m, {"repo": m["repo"], "merge": merge, "path": path, "reason": reason,
                        "detail": detail, "results": results}))
    return got


def add_tokens(doc, cache, a, errors, log):
    """Run the rivals again; add the token hash where the bytes are the ones
    that were read. Returns how many results could not be confirmed."""
    drivers = {t: bench.driver_line(t, a) for t in bench.TOOLS[1:]}
    # Mergiraf gives up after 10 seconds, which big JSON files can reach on a
    # slower machine. The bytes must still be the recorded ones.
    drivers["mergiraf"] += " -t 0"
    results = collections.defaultdict(list)
    for c in doc["cases"]:
        for r in c["results"]:
            if r["tool"] in drivers:
                results[c["merge"], r["tool"]].append((c["path"], r))

    def one(m):
        lines = []
        for tool, driver in drivers.items():
            mine = results[m["merge"], tool]
            if not mine:
                continue
            try:
                if m["merge"] in errors:
                    raise Gone(errors[m["merge"]])
                repo = os.path.join(entry_dir(cache, m, m["paths"]), "repo")
                got = merge_tiny(repo, ORDERS[0], [p for p, _ in mine], driver, a.yonk)
            except (Gone, Failed, RuntimeError, subprocess.CalledProcessError) as e:
                lines += [f"not confirmed: {tool} {m['merge'][:12]} {p}: {e}" for p, _ in mine]
                continue
            for p, r in mine:
                left, data = got[p]
                if left or data is None or hashlib.sha256(data).hexdigest() != r["sha256"]:
                    lines.append(f"not confirmed: {tool} {m['merge'][:12]} {p}: "
                                 + ("a conflict" if left else "another result"))
                else:
                    r[OLD_SAME_CODE if OLD_SAME_CODE in r else SAME_CODE] = token_hash(p, data)
        return lines

    with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        lines = [x for got in pool.map(one, doc["merges"]) for x in got]
    for x in lines:
        log(x)
    return len(lines)


# ------------------------------------------------------------------ main

def with_paths(doc):
    """The merges with the paths of all their cases, whatever is selected:
    the cache entry of a merge is the same for every selection."""
    paths = collections.defaultdict(list)
    for c in doc["cases"]:
        paths[c["merge"]].append(c["path"])
    return [{**m, "paths": paths[m["merge"]]} for m in doc["merges"]]


def select(doc, a):
    def wanted(c):
        reason, _, detail = (a.shape or "").partition("/")
        return ((not a.only or a.only in (c["repo"], c["repo"].removesuffix(bench.SUFFIX)))
                and (not a.shape or reason == c["reason"] and detail in ("", c["detail"])))

    cases = [c for c in doc["cases"] if wanted(c)]
    if a.show:
        prefix, colon, path = a.show.partition(":")
        found = [c for c in cases if c["path"] == a.show]
        if not found and colon:
            found = [c for c in cases if c["path"] == path and c["merge"].startswith(prefix)]
        if len(found) > 1:
            raise SystemExit("several merges have this file; use one of\n" + "\n".join(
                f"  --show '{c['merge'][:12]}:{c['path']}'  ({c['repo']})" for c in found))
        cases = found
    if not cases:
        raise SystemExit("no such case in cases.json")
    return cases


def tool_version(yonk):
    try:
        p = subprocess.run([yonk, "--version"], capture_output=True, text=True)
    except OSError as e:
        raise SystemExit(f"{yonk}: {e.strerror}; build it with `cargo build --release -p yonk`") from None
    if p.returncode:
        raise SystemExit(f"{yonk} --version failed: {p.stderr.strip()}")
    return p.stdout.strip()


def main(argv, cases=CASES, status_file=STATUS):
    try:
        return run(argv, cases, status_file)
    except SystemExit as e:
        if not isinstance(e.code, str):
            raise
        print(e.code, file=sys.stderr)
        return 2  # 1 means that a file is wrong


def run(argv, cases, status_file):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--yonk", default=os.path.join(ROOT, "target", "release", "yonk"))
    ap.add_argument("--cache", default=CACHE, help=f"folder outside this repo (default {CACHE})")
    ap.add_argument("--only", metavar="REPO", help="owner/name, with or without +pairs")
    ap.add_argument("--shape", metavar="REASON[/DETAIL]", help="why Yonk left it, e.g. toplevel_region")
    ap.add_argument("--show", metavar="[MERGE:]FILE", help="print the versions and Yonk's result of one file")
    ap.add_argument("--save", action="store_true", help="write status.json")
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--make-cases", action="store_true", help="write cases.json from the benchmark runs")
    ap.add_argument("--run", action="append", metavar="DIR", help="for --make-cases: a run directory "
                    "instead of the two of RUNS; give it once per run")
    ap.add_argument("--weave")
    ap.add_argument("--mergiraf")
    a = ap.parse_args(argv)
    if a.save and (a.only or a.shape or a.show):
        ap.error("--save needs the whole list: drop --only, --shape and --show")
    if a.make_cases and not (a.weave and a.mergiraf):
        ap.error("--make-cases needs --weave and --mergiraf")
    if a.run and not a.make_cases:
        ap.error("--run needs --make-cases")
    a.yonk = os.path.abspath(a.yonk)
    version = tool_version(a.yonk)
    cache = cache_dir(a.cache)

    def log(text):
        print(text, file=sys.stderr, flush=True)

    old = {"cases": []}
    if not a.make_cases or os.path.exists(cases):
        with open(cases, encoding="utf-8") as f:
            old = json.load(f)
    doc = list_cases([os.path.abspath(r) for r in a.run or RUNS], old["cases"]) if a.make_cases else old
    chosen = doc["cases"] if a.make_cases else select(doc, a)
    ids = {c["merge"] for c in chosen}
    merges = [m for m in with_paths(doc) if m["merge"] in ids]
    errors = fill(cache, merges, a.jobs, log)

    # From here on nothing needs the user's git settings, which could change a merge.
    os.environ.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    if a.make_cases:
        doc_merges = {**doc, "merges": merges}
        bad = add_tokens(doc_merges, cache, a, errors, log)
        dump(cases, doc)
        print(f"wrote {len(doc['cases'])} files in {len(merges)} merges; {bad} results not confirmed")
        return 2 if errors else 0
    rows = replay(cache, merges, chosen, a.yonk, errors, a.jobs)
    if a.show:
        sys.stdout.flush()
        show(cache, merges[0], rows[0], sys.stdout.buffer.write)
        sys.stdout.buffer.flush()
    else:
        print(report(rows))
    if a.save:
        dump(status_file, status(rows, version))
    seen = {s for r in rows for s in r[1].values()}
    return 1 if WRONG in seen else 2 if seen & {FAILED, GONE} else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
