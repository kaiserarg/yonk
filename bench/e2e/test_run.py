"""Tests for the end-to-end benchmark (bench/e2e/run.py, bead yonk-slg.68).

The pure parts (token model, records, summary, markdown) run everywhere. The
smoke run builds a small local repository with two conflicted merges and runs
the whole benchmark on it offline, with the yonk binary from `$YONK_BIN` (the
cargo test `crates/yonk/tests/bench_e2e_smoke.rs` sets it in CI) or the newest
build under `target/`; without one it is skipped, unless
YONK_E2E_REQUIRE_YONK=1.

    python3 -m unittest discover -s bench/e2e -q
"""

from __future__ import annotations

import errno
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest
import unittest.mock
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run as e2e  # noqa: E402


def count(s: str) -> int:
    return e2e.estimate_tokens(s)


class TokenModel(unittest.TestCase):
    def test_estimate_is_bytes_over_four(self):
        self.assertEqual(e2e.estimate_tokens(""), 0)
        self.assertEqual(e2e.estimate_tokens("abcd"), 1)
        self.assertEqual(e2e.estimate_tokens("abcde"), 2)

    def test_o200k_when_installed_else_bytes_over_4(self):
        # Never skipped (the CI smoke run requires zero skips): with
        # bench/tokens' node_modules and node, counts are o200k_base;
        # without them (CI, offline) the tokenizer falls back to bytes/4.
        installed = (
            e2e.ROOT / "bench" / "tokens" / "node_modules" / "js-tiktoken"
        ).is_dir() and e2e.shutil.which("node") is not None
        tok = e2e.Tokenizer()
        try:
            if installed:
                self.assertEqual(tok.name, "o200k_base")
                self.assertEqual(tok.count("hello world"), 2)
            else:
                self.assertEqual(tok.name, "bytes/4")
                self.assertEqual(tok.count("hello world"), e2e.estimate_tokens("hello world"))
            self.assertEqual(tok.count(""), 0)
        finally:
            tok.close()

    def test_forced_estimate_ignores_the_tokenizer(self):
        tok = e2e.Tokenizer(force_estimate=True)
        try:
            self.assertEqual(tok.name, "bytes/4")
            self.assertEqual(tok.count("abcde"), 2)
        finally:
            tok.close()

    def test_conflict_blocks(self):
        text = "a\n<<<<<<< ours\nx\n=======\ny\n>>>>>>> theirs\nb\n<<<<<<< o\n||||||| base\nz\n=======\n>>>>>>> t\n"
        lines, blocks = e2e.conflict_blocks(text)
        self.assertEqual([(b.start, b.end) for b in blocks], [(1, 5), (7, 11)])
        self.assertEqual(lines[0], "a")

    def test_unterminated_block_is_ignored(self):
        _, blocks = e2e.conflict_blocks("<<<<<<< ours\nx\n=======\ny\n")
        self.assertEqual(blocks, [])

    def test_resolution_tokens_reads_hunks_and_writes_answer(self):
        conflicted = "top\n<<<<<<< ours\nx = 1\n=======\nx = 2\n>>>>>>> theirs\nbottom\n"
        answer = "top\nx = 3\nbottom\n"
        cost = e2e.resolution_tokens("f.py", conflicted, answer, count)
        self.assertEqual(cost["hunks"], 1)
        # One hunk; its 3 lines of context reach both ends of the file.
        self.assertEqual(cost["read"], count(conflicted))
        call = json.dumps({"file_path": "f.py", "old_string": "\n".join(conflicted.split("\n")[1:6]), "new_string": "x = 3"})
        self.assertEqual(cost["write"], count(call))

    def test_answers_for_finds_the_hunk_by_context(self):
        lines = ["a", "<<<<<<< o", "1", "=======", "2", ">>>>>>> t", "c"]
        _, blocks = e2e.conflict_blocks("\n".join(lines))
        self.assertEqual(e2e.answers_for(lines, blocks, ["a", "1", "2", "3", "c"]), ["1\n2\n3"])
        # Context missing from the answer: the whole answer.
        self.assertEqual(e2e.answers_for(lines, blocks, ["q"]), ["q"])

    def test_answers_for_anchors_common_context_next_to_the_block(self):
        """A blank line or `}` around a block also appears earlier in the
        file: the answer is the text next to the block, not after the first
        blank line of the file."""
        conflicted = textwrap.dedent("""\
            package p

            import "fmt"

            func a() {
            \tfmt.Println(1)
            }

            <<<<<<< ours
            func b() int { return 1 }
            =======
            func b() int { return 2 }
            >>>>>>> theirs

            func c() {
            }
            """)
        answer = conflicted.split("<<<<<<<")[0] + "func b() int { return 3 }\n" + conflicted.split(">>>>>>> theirs\n")[1]
        lines, blocks = e2e.conflict_blocks(conflicted)
        self.assertEqual(e2e.answers_for(lines, blocks, answer.split("\n")), ["func b() int { return 3 }"])

    def test_answers_for_two_blocks_walk_forward(self):
        conflicted = "}\n<<<<<<< o\nx\n=======\ny\n>>>>>>> t\n}\n}\n<<<<<<< o\np\n=======\nq\n>>>>>>> t\n}\n"
        answer = "}\nX\n}\n}\nP\n}\n"
        lines, blocks = e2e.conflict_blocks(conflicted)
        self.assertEqual(e2e.answers_for(lines, blocks, answer.split("\n")), ["X", "P"])

    def test_no_markers_costs_one_command(self):
        cost = e2e.resolution_tokens("gone.py", "", "", count)
        self.assertEqual((cost["hunks"], cost["read"]), (0, 0))
        self.assertGreater(cost["write"], 0)

    def test_fix_tokens_reads_tail_and_diff(self):
        out = "\n".join(f"line {i}" for i in range(200))
        diff = "@@ -1 +1 @@\n-a\n+b\n@@ -9 +9 @@\n-c\n+d\n"
        cost = e2e.fix_tokens(out, diff, count)
        tail = "\n".join(f"line {i}" for i in range(140, 200))
        self.assertEqual(cost["read"], count(tail) + count(diff))
        self.assertEqual(cost["write"], count(diff))
        self.assertEqual(cost["hunks"], 2)


def mode(**kw) -> e2e.Mode:
    m = e2e.Mode()
    for k, v in kw.items():
        setattr(m, k, v)
    return m


class Summary(unittest.TestCase):
    def test_case_record_flags_caught_and_yonk_breaks(self):
        caught = e2e.case_record("r", "a" * 40, mode(first_build_green=False), mode(conflicted_files=1), 1.0)
        self.assertTrue(caught["caught_break"])
        self.assertFalse(caught["yonk_break"])
        self.assertEqual(caught["commit"], "a" * 12)
        broke = e2e.case_record("r", "b" * 40, mode(conflicted_files=1), mode(first_build_green=False), 1.0)
        self.assertTrue(broke["yonk_break"])
        self.assertFalse(broke["caught_break"])
        # Yonk green without a conflict of its own (a flaky build): not caught.
        flaky = e2e.case_record("r", "d" * 40, mode(first_build_green=False), mode(), 1.0)
        self.assertFalse(flaky["caught_break"])
        both = e2e.case_record("r", "c" * 40, mode(first_build_green=False), mode(first_build_green=False), 1.0)
        self.assertFalse(both["caught_break"] or both["yonk_break"])

    def test_time_to_green_and_tokens_add_up(self):
        m = mode(merge_s=0.5, build_s=2.0, fix_s=1.5, resolve_tokens=100, fix_tokens=40)
        self.assertEqual(m.time_to_green_s, 4.0)
        self.assertEqual(m.tokens, 140)
        j = m.to_json()
        self.assertEqual((j["time_to_green_s"], j["tokens"]), (4.0, 140))

    def test_summarize_medians_totals_and_savings(self):
        cases = [
            e2e.case_record("r", "1" * 40, mode(merge_s=1, build_s=1, resolve_tokens=100, conflicted_files=2, conflict_hunks=3),
                            mode(merge_s=1, build_s=1), 1),
            e2e.case_record("r", "2" * 40, mode(merge_s=1, build_s=3, resolve_tokens=300, conflicted_files=1, conflict_hunks=1),
                            mode(merge_s=1, build_s=3, resolve_tokens=100, conflicted_files=1, conflict_hunks=1), 1),
            e2e.case_record("r", "3" * 40, mode(merge_s=1, build_s=1, fix_s=1, first_build_green=False, fix_tokens=50, resolve_tokens=50),
                            mode(merge_s=1, build_s=1, conflicted_files=1, resolve_tokens=20), 1),
        ]
        s = e2e.summarize(cases)
        self.assertEqual(s["cases"], 3)
        self.assertEqual(s["git"]["median_time_to_green_s"], 3.0)
        self.assertEqual(s["git"]["total_time_to_green_s"], 9.0)
        self.assertEqual(s["yonk"]["total_time_to_green_s"], 8.0)
        self.assertEqual(s["git"]["total_tokens"], 500)
        self.assertEqual(s["yonk"]["total_tokens"], 120)
        self.assertEqual(s["git"]["median_tokens"], 100)
        self.assertEqual(s["tokens_saved_pct"], 76.0)
        self.assertEqual(s["caught_breaks"], 1)
        self.assertEqual(s["yonk_breaks"], 0)
        self.assertEqual(s["git"]["red_first_builds"], 1)
        self.assertEqual(s["git"]["merges_conflicted"], 2)
        self.assertEqual(s["yonk"]["merges_conflicted"], 2)

    def test_summarize_empty(self):
        s = e2e.summarize([])
        self.assertEqual(s["cases"], 0)
        self.assertIsNone(s["git"]["median_tokens"])
        self.assertIsNone(s["tokens_saved_pct"])

    def test_render_markdown(self):
        cases = [e2e.case_record("r", "1" * 40, mode(build_s=2, resolve_tokens=10, conflicted_files=1), mode(build_s=2), 1)]
        doc = {
            "tokenizer": "bytes/4",
            "summary": e2e.summarize(cases),
            "repos": [{"name": "r", "summary": e2e.summarize(cases), "skipped": {"human merge builds red": 2}}],
        }
        md = e2e.render_markdown(doc)
        self.assertIn("| all repos | 1 | 2 / 2 |", md)
        self.assertIn("| r | 1 |", md)
        self.assertIn("100.0%", md)
        self.assertIn("2 merges skipped (human merge builds red 2)", md)


class Renames(unittest.TestCase):
    def test_differs_from_lists_both_paths_of_a_rename(self):
        """A mode's tree that moves a file relative to M must list the old
        path too, or the build would keep M's copy of it."""
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            sh(d, "git", "init", "-q")
            (d / "a.py").write_text("x = 1\n" * 20)
            sh(d, "git", "add", ".")
            sh(d, "git", "commit", "-qm", "m")
            sh(d, "git", "mv", "a.py", "b.py")
            cfg = e2e.RepoCfg("r", None, str(d), "HEAD", ["true"], [], 1, 1, 10, {})
            r = e2e.Runner(cfg, d, d, "yonk", None, lambda _m: None)
            r.clones["git"] = d
            self.assertEqual(r.differs_from("git", "HEAD"), ["a.py", "b.py"])


class Combine(unittest.TestCase):
    def doc(self, name, caught):
        cases = [e2e.case_record(name, "1" * 40, mode(first_build_green=not caught, resolve_tokens=10), mode(conflicted_files=1), 1)]
        return {"schema": "yonk-e2e-bench/1", "yonk": "yonk 0.1", "tokenizer": "bytes/4",
                "summary": e2e.summarize(cases), "repos": [{"name": name, "cases": cases, "skipped": {}, "summary": e2e.summarize(cases)}]}

    def test_combine_joins_repos_and_recomputes_the_summary(self):
        doc = e2e.combine([self.doc("a", True), self.doc("b", False)])
        self.assertEqual([r["name"] for r in doc["repos"]], ["a", "b"])
        self.assertEqual(doc["summary"]["cases"], 2)
        self.assertEqual(doc["summary"]["caught_breaks"], 1)
        self.assertEqual(doc["yonk"], "yonk 0.1")

    def test_combine_refuses_mixed_tokenizers_and_other_documents(self):
        other = self.doc("b", False)
        other["tokenizer"] = "o200k_base"
        with self.assertRaises(e2e.BenchError):
            e2e.combine([self.doc("a", True), other])
        with self.assertRaises(e2e.BenchError):
            e2e.combine([{"schema": "bench"}])


class Config(unittest.TestCase):
    def test_shipped_config_loads(self):
        repos = e2e.load_config(e2e.HERE / "repos.toml")
        self.assertTrue(repos)
        for r in repos:
            self.assertTrue(r.url and r.build and len(r.head) == 40, r.name)

    def test_shipped_config_has_the_bigger_go_repos(self):
        # yonk-5ml7: etcd, terraform and containerd, built like the other Go
        # repos and pinned to the commits of bench/repos.toml.
        repos = {r.name: r for r in e2e.load_config(e2e.HERE / "repos.toml")}
        for name in ("etcd-io/etcd", "hashicorp/terraform", "containerd/containerd"):
            self.assertIn(name, repos)
            self.assertEqual(repos[name].build, ["go build ./...", "go vet ./..."], name)

    def test_heads_match_the_pinned_corpus(self):
        with open(e2e.ROOT / "bench" / "repos.toml", "rb") as f:
            pinned = {r["name"]: r["commit"] for r in e2e.tomllib.load(f)["repo"]}
        # Repos outside the corpus (the nest packages of yonk-ivaw) pin
        # their own heads; every repo the corpus pins uses its commit.
        checked = 0
        for r in e2e.load_config(e2e.HERE / "repos.toml"):
            if r.name in pinned:
                self.assertEqual(r.head, pinned[r.name], r.name)
                checked += 1
        self.assertGreaterEqual(checked, 10)

    def test_bad_config_is_an_error(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "c.toml"
            p.write_text('[[repo]]\nname = "x"\npath = "."\n')
            with self.assertRaises(e2e.BenchError):
                e2e.load_config(p)

    def test_shipped_config_has_typescript_repos_with_cached_deps(self):
        repos = {r.name: r for r in e2e.load_config(e2e.HERE / "repos.toml")}
        for name in ("nestjs/nest", "typeorm/typeorm", "nestjs/swagger", "nestjs/typeorm", "nestjs/config"):
            r = repos[name]
            self.assertIsNotNone(r.deps, name)
            self.assertIn("package-lock.json", r.deps.key, name)
            self.assertIn("node_modules", r.deps.dirs, name)
            self.assertTrue(any("tsc" in c for c in r.build), name)
            # A conflicted lockfile whose package.json merged cleanly is
            # regenerated, with the install's own peer-deps rule.
            self.assertEqual(r.deps.relock.lockfile, "package-lock.json", name)
            self.assertIn("npm install --package-lock-only", r.deps.relock.command, name)
            self.assertEqual("--legacy-peer-deps" in r.deps.install, "--legacy-peer-deps" in r.deps.relock.command, name)
        self.assertIsNone(repos["helm/helm"].deps)
        self.assertEqual(repos["nestjs/swagger"].cases, 8)

    def test_shipped_typescript_results_cover_eight_cases_per_repo(self):
        for f in ("results-ts.json", "results-ts-release.json", "results-ts-nest.json", "results-ts-relock.json"):
            doc = json.loads((e2e.HERE / f).read_text())
            self.assertEqual(doc["schema"], "yonk-e2e-bench/1", f)
            # The summary is what the cases add up to, and the table renders.
            self.assertEqual(doc["summary"], e2e.summarize([c for r in doc["repos"] for c in r["cases"]]), f)
            self.assertIn("| all repos |", e2e.render_markdown(doc), f)
        doc = json.loads((e2e.HERE / "results-ts-release.json").read_text())
        self.assertEqual(
            {r["name"]: len(r["cases"]) for r in doc["repos"]},
            {"typeorm/typeorm": 8, "nestjs/swagger": 8, "nestjs/typeorm": 8, "nestjs/config": 8},
        )
        doc = json.loads((e2e.HERE / "results-ts-nest.json").read_text())
        self.assertEqual([(r["name"], len(r["cases"])) for r in doc["repos"]], [("nestjs/nest", 8)])
        nest = doc["repos"][0]
        self.assertNotIn("error", nest)
        heads = {r.name: r.head for r in e2e.load_config(e2e.HERE / "repos.toml")}
        self.assertEqual(nest["head"], heads["nestjs/nest"])
        self.assertTrue(doc["yonk_commit"])
        self.assertFalse(doc["yonk_commit"].endswith("-dirty"), doc["yonk_commit"])

    def test_shipped_relock_results_are_a_clean_rerun(self):
        # yonk-aeumu: the repos of results-ts-release.json, run again with
        # `deps.relock` and each repo's own attributes.
        old = json.loads((e2e.HERE / "results-ts-release.json").read_text())
        doc = json.loads((e2e.HERE / "results-ts-relock.json").read_text())
        self.assertEqual([r["name"] for r in doc["repos"]], [r["name"] for r in old["repos"]])
        self.assertTrue(doc["yonk_commit"])
        self.assertFalse(doc["yonk_commit"].endswith("-dirty"), doc["yonk_commit"])
        heads = {r.name: r.head for r in e2e.load_config(e2e.HERE / "repos.toml")}
        cases = {}
        for r in doc["repos"]:
            self.assertNotIn("error", r, r["name"])
            self.assertEqual(r["head"], heads[r["name"]], r["name"])
            self.assertEqual(len(r["cases"]), 8, r["name"])
            for c in r["cases"]:
                cases[c["commit"]] = c
                for m in e2e.MODES:
                    for k in ("relocked", "relock_failed", "relock_s"):
                        self.assertIn(k, c[m], f"{c['commit']} {m}")
        # nestjs/typeorm: Yonk merges package.json, so its lockfile is
        # regenerated; with the human's lockfile, `npm ci` failed.
        c = cases["6444bb995ac0"]
        self.assertEqual(c["yonk"]["relocked"], ["package-lock.json"])
        self.assertFalse(c["yonk_break"])

    def test_bad_deps_are_an_error(self):
        good = 'install = "npm ci", key = ["package-lock.json"], dirs = ["node_modules"]'
        bad = [
            "deps = 1",
            'deps = { key = ["a"], dirs = ["b"] }',
            'deps = { install = "x", key = [], dirs = ["b"] }',
            'deps = { install = "x", key = ["a"] }',
            'deps = { install = "x", key = ["../a"], dirs = ["b"] }',
            'deps = { install = "x", key = ["a"], dirs = ["/b"] }',
            f"deps = {{ {good}, keep = 0 }}",
            f"deps = {{ {good}, kep = 2 }}",
            f"deps = {{ {good}, relock = 1 }}",
            f'deps = {{ {good}, relock = {{ command = "npm i" }} }}',
            f'deps = {{ {good}, relock = {{ lockfile = "package-lock.json" }} }}',
            f'deps = {{ {good}, relock = {{ lockfile = "../package-lock.json", command = "x" }} }}',
            f'deps = {{ {good}, relock = {{ lockfile = "*.json", command = "x" }} }}',
            f'deps = {{ {good}, relock = {{ lockfile = "a", command = "  " }} }}',
            f'deps = {{ {good}, relock = {{ lockfile = "a", command = "x", cwd = "y" }} }}',
        ]
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "c.toml"
            for line in bad:
                p.write_text(f'[[repo]]\nname = "x"\npath = "."\nbuild = ["true"]\n{line}\n')
                with self.assertRaises(e2e.BenchError, msg=line):
                    e2e.load_config(p)
            p.write_text(f'[[repo]]\nname = "x"\npath = "."\nbuild = ["true"]\ndeps = {{ {good} }}\n')
            self.assertEqual(e2e.load_config(p)[0].deps.keep, 3)
            self.assertIsNone(e2e.load_config(p)[0].deps.relock)
            p.write_text(
                f'[[repo]]\nname = "x"\npath = "."\nbuild = ["true"]\n'
                f'deps = {{ {good}, relock = {{ lockfile = "web/package-lock.json", command = "npm i" }} }}\n'
            )
            self.assertEqual(e2e.load_config(p)[0].deps.relock, e2e.RelockCfg("web/package-lock.json", "npm i"))

    def test_glob_match_is_path_glob(self):
        for path, g, want in [
            ("package.json", "package.json", True),
            ("packages/a/package.json", "package.json", False),
            ("packages/a/package.json", "packages/*/package.json", True),
            ("packages/a/b/package.json", "packages/*/package.json", False),
            ("packages/a/b/package.json", "**/package.json", True),
            ("package.json", "**/package.json", True),
        ]:
            self.assertEqual(e2e.glob_match(path, g), want, (path, g))


# A stand-in for `npm ci`: fails on a lockfile saying "bad", else writes the
# lockfile into node_modules/marker (and a workspace's node_modules) and
# counts its runs in the file named by its argument.
FAKE_INSTALL = """\
import sys
from pathlib import Path
lock = Path("package-lock.json").read_text()
with open(sys.argv[1], "a") as f:
    f.write(lock.strip() + "\\n")
if "bad" in lock:
    print("npm error EUSAGE lock out of sync")
    sys.exit(1)
Path("node_modules").mkdir()
Path("node_modules/marker").write_text(lock)
if Path("packages/a").is_dir():
    Path("packages/a/node_modules").mkdir()
    Path("packages/a/node_modules/marker").write_text(lock)
"""


class Deps(unittest.TestCase):
    """The per-merge dependency cache, with a fake install and no network."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="yonk-e2e-deps-")
        d = Path(self.tmp.name)
        self.repo, self.runs = d / "repo", d / "runs.txt"
        script = d / "fake_install.py"
        script.write_text(FAKE_INSTALL)
        self.install = f"{sys.executable} -I {script} {self.runs}"
        self.cache_root = d / "cache"
        self.repo.mkdir()
        sh(self.repo, "git", "init", "-q", "-b", "main")
        (self.repo / ".gitignore").write_text("node_modules/\n*.js\n")
        (self.repo / "package.json").write_text("{}\n")
        (self.repo / "packages" / "a").mkdir(parents=True)
        (self.repo / "packages" / "a" / "package.json").write_text("{}\n")
        self.commits = {}
        for lock in ("A", "B", "C", "bad"):
            (self.repo / "package-lock.json").write_text(lock + "\n")
            sh(self.repo, "git", "add", ".")
            sh(self.repo, "git", "commit", "-qm", lock)
            self.commits[lock] = subprocess.run(
                ["git", "rev-parse", "HEAD"], cwd=self.repo, capture_output=True, text=True, check=True
            ).stdout.strip()

    def tearDown(self):
        self.tmp.cleanup()

    def cfg(self, keep=3):
        return e2e.DepsCfg(
            install=self.install, key=["package.json", "package-lock.json", "packages/*/package.json"],
            dirs=["node_modules", "packages/*/node_modules"], keep=keep,
        )

    def cache(self, keep=3):
        return e2e.DepsCache(self.cfg(keep), self.cache_root, self.repo, e2e.git_env(), 60, lambda _: None)

    def at(self, c, lock):
        c.park()
        sh(self.repo, "git", "checkout", "-qf", self.commits[lock])
        return c.restore()

    def installs(self):
        return self.runs.read_text().split() if self.runs.exists() else []

    def marker(self):
        return (self.repo / "node_modules" / "marker").read_text().strip()

    def test_one_install_per_lockfile_reused_across_merges(self):
        c = self.cache()
        for lock in ("A", "B", "A", "A", "B"):
            self.assertEqual(self.at(c, lock), (True, ""), lock)
            self.assertEqual(self.marker(), lock, "the install of this tree's lockfile")
            self.assertEqual((self.repo / "packages/a/node_modules/marker").read_text().strip(), lock)
        self.assertEqual(self.installs(), ["A", "B"])
        self.assertEqual(c.stats["installs"], 2)
        self.assertEqual(c.stats["cache_hits"], 3)
        self.assertEqual(c.stats["install_failures"], 0)

    def test_key_follows_the_key_files(self):
        c = self.cache()
        sh(self.repo, "git", "checkout", "-qf", self.commits["A"])
        a = c.key()
        (self.repo / "packages/a/package.json").write_text('{"dependencies": {"x": "1"}}\n')
        self.assertNotEqual(c.key(), a, "a workspace's package.json is part of the key")
        sh(self.repo, "git", "checkout", "-qf", self.commits["A"])
        self.assertEqual(c.key(), a)
        (self.repo / "unrelated.ts").write_text("x\n")
        self.assertEqual(c.key(), a, "other files are not")

    def test_keep_evicts_the_oldest_install(self):
        c = self.cache(keep=2)
        for lock in ("A", "B", "A", "C", "B"):
            self.assertTrue(self.at(c, lock)[0])
            self.assertEqual(self.marker(), lock)
        # Parking C left A, B and C cached: B, used least recently, went.
        self.assertEqual(self.installs(), ["A", "B", "C", "B"])
        c.park()
        parked = [e for e in self.cache_root.iterdir() if (e / "ok").is_file()]
        self.assertEqual(len(parked), 2)
        self.assertFalse((self.repo / "node_modules").exists(), "parked out of the clone")

    def test_failed_install_is_red_and_remembered(self):
        c = self.cache()
        self.assertTrue(self.at(c, "A")[0])
        for _ in range(2):
            ok, out = self.at(c, "bad")
            self.assertFalse(ok)
            self.assertTrue(out.startswith(e2e.DEPS_FAILED), out)
            self.assertIn("lock out of sync", out)
            self.assertFalse((self.repo / "node_modules").exists())
        self.assertEqual(self.installs(), ["A", "bad"], "a failed key does not install again")
        self.assertEqual(c.stats["install_failures"], 1)
        self.assertTrue(self.at(c, "A")[0])
        self.assertEqual(self.marker(), "A")
        self.assertEqual(self.installs(), ["A", "bad"])

    def test_install_removed_by_a_build_is_not_cached_empty(self):
        c = self.cache()
        self.assertTrue(self.at(c, "A")[0])
        shutil.rmtree(self.repo / "node_modules")
        shutil.rmtree(self.repo / "packages/a/node_modules")
        self.assertTrue(self.at(c, "B")[0])
        self.assertTrue(self.at(c, "A")[0])
        self.assertEqual(self.marker(), "A")
        self.assertEqual(self.installs(), ["A", "B", "A"])

    def test_installed_dirs_outermost_only(self):
        c = e2e.DepsCache(
            e2e.DepsCfg(install="true", key=["package.json"], dirs=["node_modules", "**/node_modules"]),
            self.cache_root, self.repo, e2e.git_env(), 60, lambda _: None,
        )
        (self.repo / "node_modules" / "x" / "node_modules").mkdir(parents=True)
        (self.repo / "packages" / "a" / "node_modules").mkdir()
        self.assertEqual(c.installed_dirs(), ["node_modules", "packages/a/node_modules"])

    def runner(self, build):
        cfg = e2e.RepoCfg(
            name="deps", url=None, path=str(self.repo), head="main", build=build, setup=[], scan=10,
            cases=10, timeout=60, env={}, deps=self.cfg(),
        )
        run = e2e.Runner(cfg, self.repo, Path(self.tmp.name) / "w", "yonk", None, lambda _: None)
        b = Path(self.tmp.name) / "w" / "build"
        b.parent.mkdir(parents=True)
        sh(b.parent, "git", "clone", "-q", "--shared", "--no-checkout", str(self.repo), str(b))
        run.clones["build"] = b
        run.deps = e2e.DepsCache(cfg.deps, Path(self.tmp.name) / "w" / "deps", b, run.env, 60, lambda _: None)
        return run, b

    def test_build_runs_on_the_merges_deps_without_stale_output(self):
        # The build fails if an ignored file emitted by an earlier build is
        # still there (stale tsc output), and checks the install's lockfile.
        check = "test ! -e out.js && test \"$(cat node_modules/marker)\" = \"$(cat package-lock.json)\" && echo x > out.js"
        run, b = self.runner([check])
        for lock in ("A", "B", "A"):
            ok, _, out = run.build(None, self.commits[lock])
            self.assertTrue(ok, f"{lock}: {out}")
        self.assertEqual(self.installs(), ["A", "B"])
        ok, dt, out = run.build(None, self.commits["bad"])
        self.assertFalse(ok)
        self.assertEqual(dt, 0.0)
        self.assertTrue(out.startswith(e2e.DEPS_FAILED))
        ok, _, out = run.build(None, self.commits["B"])
        self.assertTrue(ok, out)
        self.assertEqual(run.deps.stats["installs"], 2)
        self.assertEqual(run.deps.stats["cache_hits"], 2)

    def test_render_reports_installs(self):
        doc = {
            "tokenizer": "bytes/4", "summary": e2e.summarize([]),
            "repos": [{"name": "ts", "cases": [], "skipped": {"dependency install failed": 1}, "summary": e2e.summarize([]),
                       "deps": {"installs": 3, "cache_hits": 7, "install_failures": 1, "install_s": 92.5}}],
        }
        md = e2e.render_markdown(doc)
        self.assertIn("- ts: 1 merge skipped (dependency install failed 1).", md)
        self.assertIn("- ts: dependencies installed 3 times (92.5 s, not in time to green), reused from the cache 7 times, 1 install failed.", md)


# Stand-ins for npm with a line lockfile: the "lockfile" is package.json's
# non-blank lines. RELOCK writes it and counts its runs; CI_CHECK is a strict `npm ci`: red unless the lockfile
# is exactly what package.json locks.
FAKE_RELOCK = """\
import sys
from pathlib import Path
with open(sys.argv[1], "a") as f:
    f.write("run\\n")
want = [l for l in Path("package.json").read_text().split("\\n") if l.strip()]
Path("package-lock.json").write_text("\\n".join(want) + "\\n")
"""
FAKE_CI = """\
import sys
from pathlib import Path
want = [l for l in Path("package.json").read_text().split("\\n") if l.strip()]
got = Path("package-lock.json").read_text().split("\\n")[:-1]
if got != want:
    print("npm error `npm ci` can only install packages when your package.json and package-lock.json are in sync")
    sys.exit(1)
"""


class Relock(unittest.TestCase):
    """A conflicted lockfile whose package.json merged cleanly, but not to
    the human's: the agent regenerates it instead of taking the human's
    (nestjs/typeorm 6444bb995ac0). Plain git merges, fake npm, no network."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="yonk-e2e-relock-")
        d = Path(self.tmp.name)
        self.repo, self.runs_file = d / "repo", d / "relock-runs.txt"
        (d / "relock.py").write_text(FAKE_RELOCK)
        (d / "ci.py").write_text(FAKE_CI)
        self.relock_cmd = f"{sys.executable} -I {d / 'relock.py'} {self.runs_file}"
        self.ci = f"{sys.executable} -I {d / 'ci.py'}"
        self.repo.mkdir()
        r = self.repo

        def commit(pkg, lock, msg):
            (r / "package.json").write_text(pkg)
            (r / "package-lock.json").write_text(lock)
            sh(r, "git", "add", ".")
            sh(r, "git", "commit", "-qm", msg)
            return self.rev("HEAD")

        def pkg(a, b):
            # The two dependencies sit apart in package.json, so both bumps
            # merge cleanly there, but next to each other in the lockfile.
            return f"a {a}\n\nx\ny\nz\n\nb {b}\n"

        sh(r, "git", "init", "-q", "-b", "main")
        commit(pkg(1, 1), "a 1\nx\ny\nz\nb 1\n", "base")
        sh(r, "git", "checkout", "-qb", "side")
        commit(pkg(2, 1), "a 2\nb 1\nx\ny\nz\n", "bump a")  # the lockfile also re-sorted
        sh(r, "git", "checkout", "-q", "main")
        commit(pkg(1, 2), "a 1\nx\ny\nz\nb 2\nc 1\n", "bump b")
        self.p1, self.p2 = self.rev("main"), self.rev("side")
        # Two human answers to the same merge: one drops side's bump of `a`
        # (so git's clean package.json differs from it), one keeps it.
        self.drop = self.human(pkg(1, 2), "a 1\nx\ny\nz\nb 2\n")
        self.keep = self.human(pkg(2, 2), "a 2\nx\ny\nz\nb 2\n")

    def rev(self, ref):
        return subprocess.run(["git", "rev-parse", ref], cwd=self.repo, capture_output=True, text=True, check=True).stdout.strip()

    def human(self, pkg_text, lock_text):
        r = self.repo
        sh(r, "git", "checkout", "-qf", "--detach", self.p1)
        subprocess.run(["git", "merge", "-q", "--no-commit", self.p2], cwd=r, capture_output=True, env=e2e.git_env())
        (r / "package.json").write_text(pkg_text)
        (r / "package-lock.json").write_text(lock_text)
        sh(r, "git", "add", ".")
        sh(r, "git", "commit", "-qm", "merge")
        return self.rev("HEAD")

    def tearDown(self):
        self.tmp.cleanup()

    def runner(self, relock=True, offline=False):
        cmd = self.relock_cmd
        if offline:
            cmd = "echo npm error network ENOTFOUND registry.npmjs.org; exit 1"
        deps = e2e.DepsCfg(
            install="true", key=["package.json", "package-lock.json"], dirs=["node_modules"],
            relock=e2e.RelockCfg("package-lock.json", cmd) if relock else None,
        )
        cfg = e2e.RepoCfg(
            name="relock", url=None, path=str(self.repo), head="main", build=[self.ci], setup=[], scan=10,
            cases=10, timeout=60, env={}, deps=deps,
        )
        w = Path(self.tmp.name) / "w"
        if w.exists():
            shutil.rmtree(w)
        w.mkdir()
        logs = []
        run = e2e.Runner(cfg, self.repo, w, "yonk", e2e.Tokenizer(force_estimate=True), logs.append)
        for m in ("git", "build"):
            c = w / m
            sh(w, "git", "clone", "-q", "--shared", "--no-checkout", str(self.repo), str(c))
            run.clones[m] = c
        run.deps = e2e.DepsCache(deps, w / "deps", run.clones["build"], run.env, 60, lambda _: None)
        return run, logs

    def measure(self, run, commit):
        dt, unmerged, ok = run.merge("git", commit)
        self.assertTrue(ok)
        # The bench's precondition: package.json merged cleanly, the lockfile did not.
        self.assertEqual(unmerged, ["package-lock.json"])
        return run.measure_mode("git", commit, dt, unmerged)

    def runs(self):
        return self.runs_file.read_text().split() if self.runs_file.exists() else []

    def test_human_lockfile_against_clean_package_json_is_red_without_relock(self):
        run, _ = self.runner(relock=False)
        m = self.measure(run, self.drop)
        self.assertFalse(m.first_build_green, "the bench artifact the relock removes")
        self.assertEqual(m.relocked, [])

    def test_regenerates_the_lockfile_when_package_json_differs_from_the_human(self):
        run, _ = self.runner()
        m = self.measure(run, self.drop)
        self.assertEqual(self.runs(), ["run"])
        self.assertEqual(m.relocked, ["package-lock.json"])
        self.assertEqual(m.relock_failed, [])
        self.assertTrue(m.first_build_green)
        self.assertEqual(m.fix_tokens, 0)
        d = run.clones["git"]
        self.assertEqual((d / "package-lock.json").read_text(), "a 2\nx\ny\nz\nb 2\n")
        self.assertEqual(m.differs_from_human, ["package-lock.json", "package.json"])
        cmd = 'git checkout --ours -- package-lock.json && ' + run.cfg.deps.relock.command
        self.assertEqual(m.resolve_tokens, count(json.dumps({"command": cmd})))
        self.assertEqual(m.conflict_hunks, 1, "the conflict still counts as a hunk")
        self.assertGreater(m.relock_s, 0)
        self.assertAlmostEqual(m.time_to_green_s, m.merge_s + m.relock_s + m.build_s)
        self.assertEqual(m.to_json()["relocked"], ["package-lock.json"])

    def test_takes_the_human_lockfile_when_package_json_matches(self):
        run, _ = self.runner()
        dt, unmerged, _ = run.merge("git", self.keep)
        # package.json merged to exactly the human's: the human's lockfile is right.
        m = run.measure_mode("git", self.keep, dt, unmerged)
        self.assertEqual(self.runs(), [])
        self.assertEqual(m.relocked, [])
        self.assertTrue(m.first_build_green)
        self.assertEqual(m.differs_from_human, [])
        self.assertGreater(m.resolve_tokens, 0)

    def test_failed_regeneration_falls_back_to_the_human_lockfile(self):
        run, logs = self.runner(offline=True)
        m = self.measure(run, self.drop)
        self.assertEqual(m.relocked, [])
        self.assertEqual(m.relock_failed, ["package-lock.json"])
        d = run.clones["git"]
        self.assertEqual(
            (d / "package-lock.json").read_text(),
            subprocess.run(["git", "show", f"{self.drop}:package-lock.json"], cwd=d, capture_output=True, text=True).stdout,
        )
        self.assertTrue(any("relock of package-lock.json failed" in l and "ENOTFOUND" in l for l in logs), logs)
        self.assertFalse(m.first_build_green, "as without relock: the human's lockfile, red")
        self.assertTrue(m.green, "and the fix takes the human's package.json too")

    def test_render_counts_relocks(self):
        git_m, yonk_m = mode(), mode(relocked=["package-lock.json"])
        failed = mode(relock_failed=["package-lock.json"])
        cases = [e2e.case_record("ts", "a" * 40, git_m, yonk_m, 1.0), e2e.case_record("ts", "b" * 40, failed, mode(), 1.0)]
        doc = {"tokenizer": "bytes/4", "summary": e2e.summarize(cases),
               "repos": [{"name": "ts", "cases": cases, "skipped": {}, "summary": e2e.summarize(cases)}]}
        md = e2e.render_markdown(doc)
        self.assertIn(
            "- ts: conflicted lockfiles regenerated against the merged package.json, git 0 (1 failed, took the human's), yonk 1.", md
        )
        # Results from before relock existed render as before.
        for c in cases:
            for m in e2e.MODES:
                del c[m]["relocked"], c[m]["relock_failed"]
        self.assertNotIn("regenerated", e2e.render_markdown(doc))


class RepoError(unittest.TestCase):
    """A repo that errors part way (a full disk, a git failure) keeps the
    cases it finished (bead yonk-7nza). Offline: a stand-in Runner."""

    def fake_runner(self, fail_at: str, exc: Exception):
        class FakeRunner:
            def __init__(self, cfg, src, work, yonk, tok, log):
                self.deps = None

            def prepare(self):
                pass

            def candidates(self):
                return ["a" * 40, "b" * 40, "c" * 40, "d" * 40]

            def merge(self, mode, commit):
                if commit == fail_at:
                    raise exc
                return 0.1, ["f.py"], True

            def build(self, tree_of, commit):
                return True, 1.0, ""

            def measure_mode(self, which, commit, merge_s, unmerged):
                return mode(conflicted_files=len(unmerged), merge_s=merge_s, build_s=1.0)

        return FakeRunner

    def run_repo(self, fail_at: str, exc: Exception):
        cfg = e2e.RepoCfg(name="r", url=None, path=".", head="main", build=["true"], setup=[],
                          scan=10, cases=10, timeout=60, env={})
        logs = []
        with tempfile.TemporaryDirectory(prefix="yonk-e2e-test-") as d, \
                unittest.mock.patch.object(e2e, "Runner", self.fake_runner(fail_at, exc)):
            out = e2e.run_repo(cfg, Path(d), "yonk", None, logs.append, False)
        return out, logs

    def test_error_keeps_the_finished_cases(self):
        for exc in (OSError(28, "No space left on device"), e2e.BenchError("git checkout failed")):
            with self.subTest(exc=type(exc).__name__):
                out, logs = self.run_repo("c" * 40, exc)
                self.assertEqual([c["commit"] for c in out["cases"]], ["a" * 12, "b" * 12])
                self.assertEqual(out["summary"]["cases"], 2)
                self.assertIn(str(exc), out["error"])
                self.assertTrue(any("keeping 2 finished cases" in l for l in logs), logs)

    def test_no_error_no_error_key(self):
        out, _ = self.run_repo("none", OSError("unused"))
        self.assertEqual(len(out["cases"]), 4)
        self.assertNotIn("error", out)

    def test_render_and_combine_report_the_error_with_its_cases(self):
        out, _ = self.run_repo("c" * 40, OSError(28, "No space left on device"))
        doc = {"schema": "yonk-e2e-bench/1", "yonk": "yonk 0", "tokenizer": "bytes/4",
               "summary": e2e.summarize(out["cases"]), "repos": [out]}
        md = e2e.render_markdown(doc)
        self.assertIn("| r | 2 |", md)
        self.assertIn("- r: stopped by an error after 2 cases: [Errno 28] No space left on device", md)
        both = e2e.combine([doc, doc])
        self.assertEqual(both["summary"]["cases"], 4)
        self.assertNotIn("stopped by an error", e2e.render_markdown({**doc, "repos": [{**out, "error": None}]}))


class Checkpoint(unittest.TestCase):
    """A run keeps what it finished on disk while it goes, so a disk-full
    or killed run does not lose finished cases (bead yonk-01eo). Offline: a
    stand-in Runner and a stand-in yonk."""

    class Killed(Exception):
        """Stands for the run being killed: nothing in run.py catches it."""

    def fake_runner(self, fail: dict):
        killed = self.Killed

        class FakeRunner:
            def __init__(self, cfg, src, work, yonk, tok, log):
                self.name = cfg.name
                self.deps = None

            def prepare(self):
                pass

            def candidates(self):
                return [c * 40 for c in "abcd"]

            def merge(self, mode, commit):
                if fail.get(self.name) == commit:
                    raise killed("killed")
                return 0.1, ["f.py"], True

            def build(self, tree_of, commit):
                return True, 1.0, ""

            def measure_mode(self, which, commit, merge_s, unmerged):
                return mode(conflicted_files=len(unmerged), merge_s=merge_s, build_s=1.0)

        return FakeRunner

    def cfgs(self):
        return [e2e.RepoCfg(name=n, url=None, path=".", head="main", build=["true"], setup=[],
                            scan=10, cases=10, timeout=60, env={}) for n in ("one", "two")]

    def main(self, d: Path, fail: dict, *extra):
        argv = ["--work", str(d / "work"), "--estimate-tokens", "-q", *extra]
        with unittest.mock.patch.object(e2e, "Runner", self.fake_runner(fail)), \
                unittest.mock.patch.object(e2e, "load_config", lambda _: self.cfgs()), \
                unittest.mock.patch.object(e2e, "find_yonk", lambda _: shutil.which("true") or "/bin/true"):
            return e2e.main(argv)

    def test_on_case_reports_each_finished_case_in_progress(self):
        seen = []
        cfg = self.cfgs()[0]
        with tempfile.TemporaryDirectory(prefix="yonk-e2e-test-") as d, \
                unittest.mock.patch.object(e2e, "Runner", self.fake_runner({})):
            out = e2e.run_repo(cfg, Path(d), "yonk", None, lambda _: None, False, on_case=seen.append)
        self.assertEqual([len(r["cases"]) for r in seen], [1, 2, 3, 4])
        self.assertTrue(all(r["error"] == e2e.IN_PROGRESS for r in seen))
        self.assertEqual(seen[1]["summary"]["cases"], 2)
        self.assertNotIn("error", out)

    def test_killed_run_keeps_finished_repos_and_cases_in_out(self):
        with tempfile.TemporaryDirectory(prefix="yonk-e2e-test-") as d:
            d = Path(d)
            out = d / "res" / "results.json"
            with self.assertRaises(self.Killed):
                self.main(d, {"two": "c" * 40}, "--out", str(out))
            doc = json.loads(out.read_text())
            self.assertEqual([r["name"] for r in doc["repos"]], ["one", "two"])
            self.assertEqual(len(doc["repos"][0]["cases"]), 4)
            self.assertNotIn("error", doc["repos"][0])
            self.assertEqual(len(doc["repos"][1]["cases"]), 2)
            self.assertEqual(doc["repos"][1]["error"], e2e.IN_PROGRESS)
            self.assertEqual(doc["summary"]["cases"], 6)
            self.assertIn("- two: stopped by an error after 2 cases", e2e.render_markdown(doc))
            self.assertEqual(sorted(p.name for p in out.parent.iterdir()), ["results.json"])

    def test_finished_run_overwrites_the_checkpoint(self):
        with tempfile.TemporaryDirectory(prefix="yonk-e2e-test-") as d:
            d = Path(d)
            out = d / "results.json"
            self.assertEqual(self.main(d, {}, "--out", str(out)), 0)
            doc = json.loads(out.read_text())
            self.assertEqual(doc["summary"]["cases"], 8)
            self.assertFalse(any("error" in r for r in doc["repos"]))

    def test_full_disk_at_the_end_prints_the_results(self):
        def full(path, text):
            raise OSError(28, "No space left on device")

        with tempfile.TemporaryDirectory(prefix="yonk-e2e-test-") as d, \
                unittest.mock.patch.object(e2e, "write_atomic", full):
            d = Path(d)
            buf = io.StringIO()
            with unittest.mock.patch.object(sys, "stdout", buf), unittest.mock.patch.object(sys, "stderr", io.StringIO()):
                rc = self.main(d, {}, "--out", str(d / "results.json"))
            self.assertEqual(rc, 2)
            self.assertEqual(json.loads(buf.getvalue())["summary"]["cases"], 8)

    def test_write_atomic_keeps_the_old_file_when_the_write_fails(self):
        with tempfile.TemporaryDirectory(prefix="yonk-e2e-test-") as d:
            path = Path(d) / "results.json"
            e2e.write_atomic(path, "old\n")
            real = Path.write_text

            def half(self, text, *a, **k):
                real(self, text[:2], *a, **k)
                raise OSError(28, "No space left on device")

            with unittest.mock.patch.object(Path, "write_text", half), self.assertRaises(OSError):
                e2e.write_atomic(path, "new results\n")
            self.assertEqual(path.read_text(), "old\n")
            self.assertEqual([p.name for p in Path(d).iterdir()], ["results.json"])


class PrepareRetry(unittest.TestCase):
    """A repo whose preparation fails on a full disk (a clone, a fetch, a
    setup command) frees its scratch clones and is tried once more before
    the repo fails (bead yonk-4dkt). Offline: local repositories, a
    stand-in git and a stand-in Runner."""

    ENOSPC = OSError(errno.ENOSPC, "No space left on device")

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="yonk-e2e-retry-")
        self.d = Path(self.tmp.name)
        self.logs = []

    def tearDown(self):
        self.tmp.cleanup()

    # -- stand-ins ----------------------------------------------------------

    def local_repo(self, name="origin") -> Path:
        r = self.d / name
        r.mkdir()
        sh(r, "git", "init", "-q", "-b", "main")
        (r / "f.txt").write_text("base\n")
        sh(r, "git", "add", ".")
        sh(r, "git", "commit", "-qm", "m")
        return r

    def cfg(self, src: Path, name="r", url=False) -> e2e.RepoCfg:
        """A repo config: cloned from the URL `src`, or run on the local
        repository `src` (`url=False`)."""
        return e2e.RepoCfg(
            name=name, url=str(src) if url else None, path=None if url else str(src),
            head="main", build=["true"], setup=[], scan=10, cases=10, timeout=60, env={},
        )

    def runner_stand_in(self, failures: dict):
        """A Runner stand-in: a repo's prepare() raises the errors of
        failures[name] in order (across attempts; an empty or missing list
        prepares fine), then the repo runs one case. Every construction is
        recorded in the returned `made`."""
        made = []

        class FakeRunner:
            def __init__(self, cfg, src, work, yonk, tok, log):
                self.cfg, self.src, self.work = cfg, src, work
                self.deps = None
                made.append(self)

            def prepare(self):
                fails = failures.get(self.cfg.name)
                if fails:
                    raise fails.pop(0)

            def candidates(self):
                return ["a" * 40]

            def merge(self, which, commit):
                return 0.1, ["f.txt"], True

            def build(self, tree_of, commit):
                return True, 1.0, ""

            def measure_mode(self, which, commit, merge_s, unmerged):
                return mode(conflicted_files=len(unmerged), merge_s=merge_s, build_s=1.0)

        return FakeRunner, made

    def git_stand_in(self, clone_failures: list, partial=True):
        """A git() stand-in: the first len(clone_failures) `clone` calls
        raise a BenchError whose output says what the entry says, in the
        real git()'s format, after writing half a clone when `partial`;
        every other call runs the real git. All calls are recorded."""
        real = e2e.git
        calls = []

        def fake(cwd, *args, check=True, env=None):
            calls.append(args)
            if args[0] != "clone":
                return real(cwd, *args, check=check, env=env)
            n = sum(1 for a in calls if a[0] == "clone")
            if n <= len(clone_failures):
                if partial:
                    half = Path(args[-1]) / ".git"
                    half.mkdir(parents=True, exist_ok=True)
                    (half / "HEAD").write_text("ref: refs/heads/main\n")
                msg = clone_failures[n - 1]
                raise e2e.BenchError(f"git {' '.join(args)} in {cwd}: {msg}", output=msg)
            return real(cwd, *args, check=check, env=env)

        return fake, calls

    # -- what counts as a full disk ------------------------------------------

    def test_message_only_bench_error(self):
        error = e2e.BenchError("msg")
        self.assertEqual(str(error), "msg")
        self.assertEqual(error.output, "")

    def test_git_preserves_stderr(self):
        stderr = "fatal: No space left on device\n"
        result = subprocess.CompletedProcess(["git", "fetch"], 1, stderr=stderr)
        with unittest.mock.patch.object(subprocess, "run", return_value=result):
            with self.assertRaises(e2e.BenchError) as raised:
                e2e.git(self.d, "fetch")
        self.assertEqual(raised.exception.output, stderr)
        self.assertTrue(e2e._is_enospc(raised.exception))

    def test_yonk_setup_preserves_stderr(self):
        result = subprocess.CompletedProcess(["yonk", "setup"], 1, stderr="No space left on device")
        with unittest.mock.patch.object(e2e, "git"), unittest.mock.patch.object(subprocess, "run", return_value=result):
            with self.assertRaises(e2e.BenchError) as raised:
                e2e.yonk_attributes("yonk")
        self.assertTrue(e2e._is_enospc(raised.exception))

    def test_setup_checks_stderr_before_display_truncation(self):
        cfg = self.cfg(self.d)
        cfg.setup.append("npm ci")
        runner = e2e.Runner(cfg, self.d, self.d / "w", "yonk", None, self.logs.append)
        stderr = "ENOSPC" + "." * 501
        result = subprocess.CompletedProcess("npm ci", 1, stderr=stderr)
        with (unittest.mock.patch.object(e2e, "git"),
              unittest.mock.patch.object(e2e, "yonk_attributes", return_value=""),
              unittest.mock.patch.object(subprocess, "run", return_value=result)):
            with self.assertRaises(e2e.BenchError) as raised:
                runner.prepare()
        self.assertNotIn("ENOSPC", str(raised.exception))
        self.assertTrue(e2e._is_enospc(raised.exception))

    def test_interrupt_propagates_without_retry(self):
        with unittest.mock.patch.object(e2e, "_prepare_repo", side_effect=KeyboardInterrupt) as prepare:
            with self.assertRaises(KeyboardInterrupt):
                e2e.run_repo(self.cfg(self.d), self.d / "work", "yonk", None, self.logs.append, False)
        prepare.assert_called_once()

    def test_is_enospc_recognizes_only_a_full_disk(self):
        """The two shapes a full disk takes: an OSError with ENOSPC, and a
        git or setup output that says so. A command or a path that merely
        contains the word is not one."""
        self.assertTrue(e2e._is_enospc(self.ENOSPC))
        self.assertFalse(e2e._is_enospc(PermissionError(13, "Permission denied")))
        self.assertFalse(e2e._is_enospc(OSError("a closed pipe")))
        for output in ("fatal: No space left on device", "npm error enospc"):
            self.assertTrue(e2e._is_enospc(e2e.BenchError("failed", output=output)))
        for message in ("setup `echo a: ENOSPC` failed", "git clone in /w/a: enospc"):
            self.assertFalse(e2e._is_enospc(e2e.BenchError(message, output="permission denied")))
        self.assertFalse(e2e._is_enospc(e2e.BenchError("error: No space left on device")))
        with self.assertRaises(e2e.BenchError) as raised:
            raise e2e.BenchError("dependency cache: x") from self.ENOSPC
        self.assertTrue(e2e._is_enospc(raised.exception))
        self.assertFalse(e2e._is_enospc(ValueError("ENOSPC")))

    # -- clone recovery ------------------------------------------------------

    def test_clone_enospc_frees_the_partial_clone_and_retries_once(self):
        """The source clone dies on a full disk after writing half of
        work/src: the half clone and the scratches of the run before are
        freed, and the clone is tried exactly once more."""
        origin = self.local_repo()
        work = self.d / "work"
        work.mkdir()
        (work / "w" / "git" / "objects").mkdir(parents=True)
        (work / "w" / "deps" / "k1x" / "tree" / "node_modules").mkdir(parents=True)
        git, calls = self.git_stand_in([
            "fatal: unable to write '.git/objects/pack/tmp_abc.pack': No space left on device",
        ])
        runner, made = self.runner_stand_in({})
        seen = []
        with unittest.mock.patch.object(e2e, "git", git), unittest.mock.patch.object(e2e, "Runner", runner):
            out = e2e.run_repo(self.cfg(origin, url=True), work, "yonk", None, self.logs.append, False,
                               on_case=seen.append)
        # The retry clones only because the partial clone was freed first.
        self.assertEqual([a[0] for a in calls].count("clone"), 2)
        self.assertEqual(len(made), 1, "the failed attempt never built a Runner")
        self.assertNotIn("error", out)
        self.assertEqual(len(out["cases"]), 1)
        self.assertEqual([len(r["cases"]) for r in seen], [1], "the case, and its checkpoint, once")
        self.assertTrue((work / "src" / ".git").is_dir(), "a whole clone after the retry")
        self.assertFalse((work / "w" / "git").exists(), "the stale mode clones were freed")
        self.assertFalse((work / "w" / "deps").exists(), "the parked dependencies were freed")
        self.assertTrue(any("No space left on device" in l for l in self.logs), self.logs)
        self.assertTrue(any("retrying once" in l for l in self.logs), self.logs)

    def test_clone_enospc_before_anything_was_scratched(self):
        """The clone can fail before anything exists under `work`: freeing
        missing paths is nothing to do, and the retry still runs."""
        origin = self.local_repo()
        work = self.d / "work"  # does not exist yet
        git, calls = self.git_stand_in(
            ["fatal: unable to write '.git/config.lock': No space left on device"], partial=False
        )
        runner, made = self.runner_stand_in({})
        with unittest.mock.patch.object(e2e, "git", git), unittest.mock.patch.object(e2e, "Runner", runner):
            out = e2e.run_repo(self.cfg(origin, url=True), work, "yonk", None, self.logs.append, False)
        self.assertNotIn("error", out)
        self.assertEqual([a[0] for a in calls].count("clone"), 2)
        self.assertEqual(len(out["cases"]), 1)

    # -- prepare recovery ---------------------------------------------------

    def test_prepare_enospc_frees_stale_scratch_and_runs_the_cases_once(self):
        """prepare() dying on a full disk: the stale scratch of the run
        before disappears, a fresh Runner runs the cases, and each case and
        checkpoint says once, not once per attempt."""
        src = self.local_repo()
        (src / "sentinel.txt").write_text("mine\n")
        work = self.d / "work"
        (work / "w" / "git").mkdir(parents=True)
        (work / "w" / "git" / "stale.txt").write_text("interrupted\n")
        (work / "w" / "deps" / "k2x" / "tree" / "node_modules").mkdir(parents=True)
        runner, made = self.runner_stand_in({"r": [self.ENOSPC]})
        seen = []
        with unittest.mock.patch.object(e2e, "Runner", runner):
            out = e2e.run_repo(self.cfg(src), work, "yonk", None, self.logs.append, False, on_case=seen.append)
        self.assertNotIn("error", out)
        self.assertEqual(len(made), 2, "a fresh Runner for the retry")
        self.assertEqual(len(out["cases"]), 1)
        self.assertEqual([len(r["cases"]) for r in seen], [1], "the case, and its checkpoint, once")
        self.assertFalse((work / "w" / "git" / "stale.txt").exists())
        self.assertFalse((work / "w" / "deps" / "k2x").exists())
        self.assertEqual((src / "sentinel.txt").read_text(), "mine\n", "a local source is never touched")
        self.assertTrue(any("retrying once" in l for l in self.logs), self.logs)

    def test_setup_enospc_is_retried(self):
        """A setup command that dies on a full disk (node says 'ENOSPC') is
        a full disk too."""
        src = self.local_repo()
        runner, made = self.runner_stand_in(
            {"r": [e2e.BenchError("setup `npm ci` failed: npm error ENOSPC", output="npm error ENOSPC")]}
        )
        work = self.d / "work"
        with unittest.mock.patch.object(e2e, "Runner", runner):
            out = e2e.run_repo(self.cfg(src), work, "yonk", None, self.logs.append, False)
        self.assertNotIn("error", out)
        self.assertEqual(len(made), 2)
        self.assertEqual(len(out["cases"]), 1)

    # -- what the cleanup may never touch -----------------------------------

    def test_cleanup_leaves_sibling_repos_and_the_work_root_alone(self):
        """Only this repo's own scratch is freed: a sibling repo under the
        shared --work root survives the retry."""
        src = self.local_repo()
        root = self.d / "root"
        work, sib = root / "r", root / "other"
        sib.mkdir(parents=True)
        (sib / "keep.txt").write_text("another repo's\n")
        runner, made = self.runner_stand_in({"r": [self.ENOSPC]})
        with unittest.mock.patch.object(e2e, "Runner", runner):
            out = e2e.run_repo(self.cfg(src), work, "yonk", None, self.logs.append, False)
        self.assertNotIn("error", out)
        self.assertEqual((sib / "keep.txt").read_text(), "another repo's\n")
        self.assertEqual(len(made), 2)

    def test_cleanup_stops_if_source_cannot_be_resolved(self):
        work = self.d / "work"
        src = work / "w" / "source"
        src.mkdir(parents=True)
        with unittest.mock.patch.object(Path, "resolve", side_effect=PermissionError("denied")):
            with self.assertRaisesRegex(e2e.BenchError, "cannot verify local source"):
                e2e._free_repo_work(self.cfg(src), work)
        self.assertTrue(src.exists())

    def test_cleanup_unlinks_a_symlinked_scratch_without_following_it(self):
        """work/w can be a symlink to a real repository: freeing it unlinks
        the link, never the tree it points at."""
        src = self.local_repo()
        (src / "sentinel.txt").write_text("mine\n")
        work = self.d / "work"
        work.mkdir()
        (work / "w").symlink_to(src)
        runner, made = self.runner_stand_in({"r": [self.ENOSPC]})
        with unittest.mock.patch.object(e2e, "Runner", runner):
            out = e2e.run_repo(self.cfg(src), work, "yonk", None, self.logs.append, False)
        self.assertNotIn("error", out)
        self.assertFalse((work / "w").is_symlink(), "the symlink was unlinked, not followed")
        self.assertEqual((src / "sentinel.txt").read_text(), "mine\n")

    def test_cleanup_unlinks_a_symlinked_source_clone_without_following_it(self):
        """work/src can point somewhere a retry must not delete: the link
        goes, the tree it points at stays, and the retry clones from
        scratch."""
        origin = self.local_repo()
        precious = self.d / "precious"
        sh(self.d, "git", "clone", "-q", "--no-checkout", str(origin), str(precious))
        work = self.d / "work"
        work.mkdir()
        (work / "src").symlink_to(precious)
        git, calls = self.git_stand_in([])
        runner, made = self.runner_stand_in({"r": [self.ENOSPC]})
        with unittest.mock.patch.object(e2e, "git", git), unittest.mock.patch.object(e2e, "Runner", runner):
            out = e2e.run_repo(self.cfg(origin, url=True), work, "yonk", None, self.logs.append, False)
        self.assertNotIn("error", out)
        self.assertFalse((work / "src").is_symlink())
        self.assertTrue((precious / ".git").is_dir(), "the symlink's target was not deleted")
        self.assertEqual([a[0] for a in calls].count("clone"), 1, "the retry cloned from scratch")

    def test_refuses_to_free_scratch_that_holds_the_local_source(self):
        """A local source configured under the scratch (a --work inside
        the user's tree): the retry refuses to free it, the repo fails with
        both facts in the error, and the source is untouched."""
        work = self.d / "work"
        src = work / "w" / "source"
        src.mkdir(parents=True)
        (src / "sentinel.txt").write_text("mine\n")
        runner, made = self.runner_stand_in({"r": [self.ENOSPC]})
        with unittest.mock.patch.object(e2e, "Runner", runner):
            with self.assertRaises(e2e.BenchError) as raised:
                e2e.run_repo(self.cfg(src), work, "yonk", None, self.logs.append, False)
        self.assertIn(str(self.ENOSPC), str(raised.exception))
        self.assertIn("cannot free", str(raised.exception))
        self.assertIn("local source", str(raised.exception))
        self.assertEqual((src / "sentinel.txt").read_text(), "mine\n")
        self.assertEqual(len(made), 1, "no retry: nothing safe was left to free")

    # -- failure stays a failure ---------------------------------------------

    def test_persistent_enospc_stops_after_two_attempts_and_the_run_goes_on(self):
        """A disk that stays full: exactly two attempts, the repo recorded
        with an error and no cases (never an empty success), and the run
        continues with the next repo."""
        src = self.local_repo()
        cfgs = [self.cfg(src, "one"), self.cfg(src, "two")]
        runner, made = self.runner_stand_in({"one": [self.ENOSPC, self.ENOSPC]})
        out = self.d / "results.json"
        argv = ["--work", str(self.d / "root"), "--estimate-tokens", "-q", "--out", str(out)]
        with unittest.mock.patch.object(e2e, "Runner", runner), \
                unittest.mock.patch.object(e2e, "load_config", lambda _: cfgs), \
                unittest.mock.patch.object(e2e, "find_yonk", lambda _: shutil.which("true") or "/bin/true"):
            self.assertEqual(e2e.main(argv), 0)
        one, two = json.loads(out.read_text())["repos"]
        self.assertEqual([r.cfg.name for r in made], ["one", "one", "two"], "two attempts, then the next repo")
        self.assertEqual(one["cases"], [])
        self.assertIn("No space left on device", one["error"])
        self.assertEqual(one["summary"]["cases"], 0)
        self.assertNotIn("error", two)
        self.assertEqual(len(two["cases"]), 1)

    def test_other_errors_are_not_retried(self):
        """A permission error, an ordinary git failure, a red setup and a
        command that merely names a branch enospc: the repo fails at once,
        the very error propagating."""
        src = self.local_repo()
        work = self.d / "work"
        others = [
            PermissionError(13, "Permission denied"),
            e2e.BenchError("git fetch -q origin main in /w/src: fatal: repository not found"),
            e2e.BenchError("setup `go mod download` failed: exit status 1"),
            e2e.BenchError("git checkout -q --detach enospc in /w/build: fatal: invalid reference"),
        ]
        for exc in others:
            with self.subTest(exc=str(exc)[:50]):
                runner, made = self.runner_stand_in({"r": [exc]})
                with unittest.mock.patch.object(e2e, "Runner", runner):
                    with self.assertRaises(type(exc)) as raised:
                        e2e.run_repo(self.cfg(src), work, "yonk", None, self.logs.append, False)
                self.assertIs(raised.exception, exc)
                self.assertEqual(len(made), 1, "no retry")
                self.assertFalse(any("retrying" in l for l in self.logs), self.logs)
                self.logs.clear()

    def test_cleanup_failure_fails_the_repo_with_both_errors(self):
        """A cleanup that cannot free the scratch fails the repo with the
        full disk and the blocked cleanup both in the error, and no retry
        happens."""
        src = self.local_repo()
        work = self.d / "work"
        runner, made = self.runner_stand_in({"r": [self.ENOSPC]})

        def blocked(p):
            raise PermissionError(13, "Permission denied", str(p))

        with unittest.mock.patch.object(e2e, "Runner", runner), unittest.mock.patch.object(e2e, "_rm", blocked):
            with self.assertRaises(e2e.BenchError) as raised:
                e2e.run_repo(self.cfg(src), work, "yonk", None, self.logs.append, False)
        self.assertIn("No space left on device", str(raised.exception))
        self.assertIn("Permission denied", str(raised.exception))
        self.assertEqual(len(made), 1, "no retry after a failed cleanup")

    # -- what the retry must not change --------------------------------------

    def test_clone_reuse_and_fresh(self):
        """A retry changes nothing about source selection: an existing
        clone is reused, and --fresh re-clones it."""
        origin = self.local_repo()
        work = self.d / "work"
        work.mkdir()
        sh(work, "git", "clone", "-q", "--no-checkout", str(origin), str(work / "src"))
        git, calls = self.git_stand_in([])
        runner, made = self.runner_stand_in({})
        cfg = self.cfg(origin, url=True)
        with unittest.mock.patch.object(e2e, "git", git), unittest.mock.patch.object(e2e, "Runner", runner):
            out = e2e.run_repo(cfg, work, "yonk", None, self.logs.append, False)
        self.assertNotIn("error", out)
        self.assertEqual([a[0] for a in calls].count("clone"), 0, "the clone from the run before is reused")
        calls.clear()
        with unittest.mock.patch.object(e2e, "git", git), unittest.mock.patch.object(e2e, "Runner", runner):
            out = e2e.run_repo(cfg, work, "yonk", None, self.logs.append, True)
        self.assertNotIn("error", out)
        self.assertEqual([a[0] for a in calls].count("clone"), 1, "--fresh re-clones")


def find_yonk():
    try:
        return e2e.find_yonk(None)
    except e2e.BenchError:
        return None


YONK = find_yonk()
if os.environ.get("YONK_E2E_REQUIRE_YONK") == "1" and not YONK:
    raise SystemExit("YONK_E2E_REQUIRE_YONK=1 but no yonk binary: set YONK_BIN")


def sh(cwd, *args):
    subprocess.run(args, cwd=cwd, check=True, capture_output=True, env=e2e.git_env())


def build_fixture(root: Path) -> None:
    """Two merges, newest first in history order below:

    * `caught`: one side renames `helper` to `assist`, the other adds a new
      caller of `helper` further down the same file. Git merges it cleanly
      into a NameError; Yonk conflicts on it, and the human answer is green.
    * `adjacent`: both sides add a different function at the end of the same
      file. Git conflicts, Yonk merges it cleanly.
    """
    sh(root, "git", "init", "-q", "-b", "main")
    funcs = "".join(f"\n\ndef f{i}():\n    return {i}\n" for i in range(6))
    (root / "util.py").write_text("def helper():\n    return 1\n\n\ndef a():\n    return helper()\n" + funcs)
    (root / "main.py").write_text("import util\nprint(util.a())\n")
    (root / "extra.py").write_text("def base():\n    return 0\n")
    sh(root, "git", "add", ".")
    sh(root, "git", "commit", "-qm", "base")

    # adjacent: both sides append to extra.py
    sh(root, "git", "checkout", "-qb", "side1")
    with open(root / "extra.py", "a") as f:
        f.write("\n\ndef one():\n    return 1\n")
    sh(root, "git", "commit", "-qam", "one")
    sh(root, "git", "checkout", "-q", "main")
    with open(root / "extra.py", "a") as f:
        f.write("\n\ndef two():\n    return 2\n")
    sh(root, "git", "commit", "-qam", "two")
    subprocess.run(["git", "merge", "-q", "side1"], cwd=root, capture_output=True, env=e2e.git_env())
    (root / "extra.py").write_text("def base():\n    return 0\n\n\ndef two():\n    return 2\n\n\ndef one():\n    return 1\n")
    sh(root, "git", "add", ".")
    sh(root, "git", "commit", "-qm", "merge adjacent", "--no-edit")

    # caught: rename vs new caller
    sh(root, "git", "checkout", "-qb", "side2")
    with open(root / "util.py", "a") as f:
        f.write("\n\ndef b():\n    return helper() + 1\n")
    (root / "main.py").write_text("import util\nprint(util.a(), util.b())\n")
    sh(root, "git", "commit", "-qam", "new caller")
    sh(root, "git", "checkout", "-q", "main")
    (root / "util.py").write_text((root / "util.py").read_text().replace("helper", "assist"))
    sh(root, "git", "commit", "-qam", "rename")
    sh(root, "git", "merge", "-q", "--no-edit", "side2")
    (root / "util.py").write_text((root / "util.py").read_text().replace("helper", "assist"))
    sh(root, "git", "add", ".")
    sh(root, "git", "commit", "-q", "--amend", "--no-edit")


@unittest.skipUnless(YONK, "no yonk binary (set YONK_BIN or cargo build)")
class Attributes(unittest.TestCase):
    """The repo's own `-merge` lines win in mode `yonk`, as `yonk setup`
    leaves them (beads yonk-9m6a, yonk-fpnu)."""

    def test_yonk_attributes_repeat_the_repos_own_merge_lines_last(self):
        plain = e2e.yonk_attributes(YONK).splitlines()
        self.assertTrue(any("merge=yonk" in l for l in plain))
        self.assertFalse(any("-merge" in l.split() for l in plain), plain)
        lines = e2e.yonk_attributes(YONK, "package-lock.json -diff -merge\n").splitlines()
        self.assertFalse(any(l.startswith("#") or not l.strip() for l in lines), lines)
        own = [i for i, l in enumerate(lines) if l.split()[0] == "package-lock.json" and "-merge" in l.split()]
        self.assertTrue(own, lines)
        self.assertGreater(own[-1], max(i for i, l in enumerate(lines) if "merge=yonk" in l))

    def test_markers_match_the_rust_source(self):
        src = (e2e.ROOT / "crates" / "yonk" / "src" / "setup.rs").read_text()
        self.assertIn(f'BLOCK_START: &str = "{e2e.ATTRS_START}"', src)
        self.assertIn(f'BLOCK_END: &str = "{e2e.ATTRS_END}"', src)

    def test_merge_follows_each_first_parents_gitattributes(self):
        with tempfile.TemporaryDirectory(prefix="yonk-e2e-attrs-") as d:
            root = Path(d) / "repo"
            root.mkdir()

            def lock(a, b):
                pk = {f"node_modules/{n}": {"version": v} for n, v in (("a", a), ("m", "1.0.0"), ("z", b))}
                doc = {"name": "x", "lockfileVersion": 3, "packages": pk}
                (root / "package-lock.json").write_text(json.dumps(doc, indent=2) + "\n")

            def rev(ref):
                r = subprocess.run(["git", "rev-parse", ref], cwd=root, check=True, capture_output=True, text=True)
                return r.stdout.strip()

            def merge_commit(name, attributes):
                """A merge whose sides change different lockfile keys."""
                sh(root, "git", "checkout", "-q", "--orphan", name)
                if attributes is None:
                    (root / ".gitattributes").unlink(missing_ok=True)
                else:
                    (root / ".gitattributes").write_text(attributes)
                lock("1.0.0", "1.0.0")
                sh(root, "git", "add", "-A")
                sh(root, "git", "commit", "-qm", "base")
                sh(root, "git", "checkout", "-qb", f"{name}-side")
                lock("1.0.0", "2.0.0")
                sh(root, "git", "commit", "-qam", "z")
                sh(root, "git", "checkout", "-q", name)
                lock("2.0.0", "1.0.0")
                sh(root, "git", "commit", "-qam", "a")
                subprocess.run(["git", "merge", "-q", "--no-commit", f"{name}-side"], cwd=root,
                               capture_output=True, env=e2e.git_env())
                lock("2.0.0", "2.0.0")
                sh(root, "git", "add", "-A")
                sh(root, "git", "commit", "-qm", "merge")
                return rev("HEAD")

            sh(root, "git", "init", "-q", "-b", "main")
            unset = merge_commit("unset", "package-lock.json -merge\n")
            absent = merge_commit("absent", None)
            work = Path(d) / "work"
            work.mkdir()
            cfg = e2e.RepoCfg(name="r", url=None, path=str(root), head=absent, build=["true"],
                              setup=[], scan=10, cases=10, timeout=60, env={})
            run = e2e.Runner(cfg, root, work, YONK, e2e.Tokenizer(force_estimate=True), lambda m: None)
            run.prepare()
            # Both orders on one Runner: no merge's lines leak into the next.
            for commit, want in ((unset, ["package-lock.json"]), (absent, []), (unset, ["package-lock.json"])):
                _, unmerged, ok = run.merge("yonk", commit)
                self.assertTrue(ok)
                self.assertEqual(unmerged, want)
            self.assertEqual(len(run.attributes), 1, "one `yonk setup` per distinct .gitattributes")


@unittest.skipUnless(YONK, "no yonk binary (set YONK_BIN or cargo build)")
class Smoke(unittest.TestCase):
    def test_offline_run_on_a_local_repo(self):
        with tempfile.TemporaryDirectory(prefix="yonk-e2e-test-") as d:
            d = Path(d)
            repo = d / "repo"
            repo.mkdir()
            build_fixture(repo)
            cfg = d / "repos.toml"
            build = f"{sys.executable} -B main.py"
            cfg.write_text(
                textwrap.dedent(
                    f"""\
                    [[repo]]
                    name = "fixture"
                    path = "{repo}"
                    head = "main"
                    build = ["{build}"]
                    scan = 10
                    cases = 10
                    """
                )
            )
            out = d / "out.json"
            md = d / "out.md"
            code = e2e.main(
                ["--config", str(cfg), "--work", str(d / "work"), "--yonk", YONK, "--out", str(out),
                 "--markdown", str(md), "--estimate-tokens", "-q"]
            )
            self.assertEqual(code, 0)
            doc = json.loads(out.read_text())
            self.assertEqual(doc["schema"], "yonk-e2e-bench/1")
            self.assertEqual(doc["tokenizer"], "bytes/4")
            s = doc["summary"]
            self.assertEqual(s["cases"], 2, json.dumps(doc, indent=1))
            self.assertEqual(s["caught_breaks"], 1)
            self.assertEqual(s["yonk_breaks"], 0)
            by = {c["commit"]: c for c in doc["repos"][0]["cases"]}
            caught = [c for c in by.values() if c["caught_break"]][0]
            self.assertEqual(caught["git"]["conflicted_files"], 0)
            self.assertFalse(caught["git"]["first_build_green"])
            self.assertTrue(caught["git"]["green"], "git's result goes green after the fix")
            self.assertGreater(caught["git"]["fix_tokens"], 0)
            self.assertGreater(caught["git"]["fix_s"], 0)
            self.assertEqual(caught["git"]["differs_from_human"], ["util.py"])
            self.assertEqual(caught["yonk"]["conflicted_files"], 1)
            self.assertTrue(caught["yonk"]["first_build_green"])
            self.assertEqual(caught["yonk"]["fix_tokens"], 0)
            adjacent = [c for c in by.values() if not c["caught_break"]][0]
            self.assertEqual(adjacent["git"]["conflicted_files"], 1)
            self.assertGreater(adjacent["git"]["resolve_tokens"], 0)
            self.assertEqual(adjacent["yonk"]["conflicted_files"], 0)
            self.assertEqual(adjacent["yonk"]["tokens"], 0)
            self.assertTrue(adjacent["yonk"]["first_build_green"])
            for c in by.values():
                for m in e2e.MODES:
                    self.assertGreater(c[m]["time_to_green_s"], 0)
            self.assertIn("| fixture | 2 |", md.read_text())
            # --render reproduces the markdown from the JSON.
            self.assertEqual(e2e.render_markdown(doc), md.read_text())
            self.assertGreater(s["git"]["total_tokens"], s["yonk"]["total_tokens"])


if __name__ == "__main__":
    unittest.main()
