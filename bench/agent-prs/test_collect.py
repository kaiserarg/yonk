"""Offline tests for collect.py and corpus.toml.

Run: python3 -m unittest discover -s bench/agent-prs   (or: cd bench/agent-prs && python3 -m unittest)
"""

from __future__ import annotations

import collections
import json
import os
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import collect  # noqa: E402


def api_fixture() -> list[dict]:
    return json.loads((HERE / "fixtures" / "api_pulls.json").read_text())


class ClassifyApiAuthors(unittest.TestCase):
    """Agent authors are classified from recorded API pull-request objects."""

    def test_classifies_agent_authors_from_api_fixtures(self):
        for pr in api_fixture():
            with self.subTest(pr=pr["number"]):
                got = collect.classify_pr(pr)
                self.assertEqual(got[0] if got else None, pr["_expect"])

    def test_fixture_covers_every_agent_and_human_cases(self):
        expects = {pr["_expect"] for pr in api_fixture()}
        self.assertTrue(set(collect.AGENTS) <= expects)
        self.assertIn(None, expects)

    def test_api_candidates_keep_only_merged_agent_prs(self):
        prs = api_fixture()
        calls = []

        def fetch(url):
            calls.append(url)
            return prs if len(calls) == 1 else []

        cands = collect.api_candidates("o/r", fetch, pages=3)
        want = sorted(pr["number"] for pr in prs if pr["_expect"] and pr["merged_at"])
        self.assertEqual(sorted(c["pr"] for c in cands), want)
        self.assertEqual(len(calls), 2)  # stops at the first empty page
        c101 = next(c for c in cands if c["pr"] == 101)
        self.assertEqual((c101["merge"], c101["head"]), (prs[0]["merge_commit_sha"], prs[0]["head"]["sha"]))


class ClassifyGit(unittest.TestCase):
    def test_branch_prefixes(self):
        table = [
            ("copilot/fix-123", "copilot"),
            ("codex/add-flag", "codex"),
            ("claude/issue-4-2026", "claude-code"),
            ("devin/1730-x", "devin"),
            ("cursor/fix-abc", "cursor"),
            ("copilot-chat-fix", None),
            ("joh/copilot/x", None),
            ("main", None),
            ("", None),
        ]
        for branch, want in table:
            with self.subTest(branch=branch):
                self.assertEqual(collect.classify_branch(branch), want)

    def test_commit_markers(self):
        table = [
            ("198982749+Copilot@users.noreply.github.com", "Fix x (#1)", "copilot"),
            ("me@x.org", "Fix (#2)\n\nCo-authored-by: Claude Opus 5.5 <noreply@anthropic.com>", "claude-code"),
            ("me@x.org", "Fix\n\nGenerated with [Claude Code](https://claude.com/claude-code)", "claude-code"),
            ("me@x.org", "Fix\n\nCo-authored-by: Codex <noreply@openai.com>", "codex"),
            ("me@x.org", "Fix\n\nCo-authored-by: Cursor Agent <cursoragent@cursor.com>", "cursor"),
            ("158243242+devin-ai-integration[bot]@users.noreply.github.com", "Fix", "devin"),
            ("209825114+claude[bot]@users.noreply.github.com", "Fix", "claude-code"),
            # Copilot code-review suggestions and Autofix are not the coding agent.
            ("me@x.org", "Fix\n\nCo-authored-by: Copilot <175728472+Copilot@users.noreply.github.com>", None),
            ("175728472+Copilot@users.noreply.github.com", "Potential fix for code scanning alert", None),
            ("me@x.org", "Support the gpt-5 codex model and Claude in the picker", None),
        ]
        for email, msg, want in table:
            with self.subTest(msg=msg[:40]):
                got = collect.classify_commit(email, msg)
                self.assertEqual(got[0] if got else None, want)


def _git(d, *args):
    env = {**os.environ, "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@x.org",
           "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@x.org"}
    return subprocess.run(["git", "-C", str(d), *args], check=True, capture_output=True,
                          text=True, env=env).stdout.strip()


class FindCandidatesInGitHistory(unittest.TestCase):
    def test_finds_agent_merges_and_squashes_offline(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            _git(d, "init", "-q", "-b", "main")
            _git(d, "commit", "-q", "--allow-empty", "-m", "root")
            _git(d, "checkout", "-q", "-b", "side")
            _git(d, "commit", "-q", "--allow-empty", "-m", "agent work")
            _git(d, "checkout", "-q", "main")
            _git(d, "commit", "-q", "--allow-empty", "-m", "main work")
            _git(d, "merge", "-q", "--no-ff", "side", "-m", "Merge pull request #7 from org/copilot/fix-7")
            _git(d, "commit", "-q", "--allow-empty", "-m",
                 "Add cache (#8)\n\nCo-authored-by: Claude <noreply@anthropic.com>")
            _git(d, "commit", "-q", "--allow-empty", "-m", "Human change (#9)")
            _git(d, "commit", "-q", "--allow-empty", "-m",
                 "Merge pull request #10 from org/feature-x")
            cands = collect.find_candidates(d, collect.read_log(d))
            got = sorted((c["pr"], c["kind"], c["agent"]) for c in cands)
            self.assertEqual(got, [(7, "merge", "copilot"), (8, "squash", "claude-code")])
            merge = next(c for c in cands if c["pr"] == 7)
            self.assertEqual(len(merge["parents"]), 2)
            self.assertEqual(merge["parents"][1], _git(d, "rev-parse", "side"))

    def test_prioritize_puts_real_merges_first_and_mixes_agents(self):
        cands = [{"kind": "squash", "agent": "claude-code", "pr": i} for i in range(5)]
        cands += [{"kind": "squash", "agent": "devin", "pr": 50}, {"kind": "merge", "agent": "cursor", "pr": 60}]
        order = [c["pr"] for c in collect.prioritize(cands)]
        self.assertEqual(order[0], 60)
        self.assertIn(50, order[:3])
        self.assertEqual(sorted(order), sorted(c["pr"] for c in cands))


def _commit_files(d, msg, files):
    for name, text in files.items():
        path = Path(d) / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    _git(d, "add", "-A")
    _git(d, "commit", "-q", "--allow-empty", "-m", msg)
    return _git(d, "rev-parse", "HEAD")


class Backports(unittest.TestCase):
    def audit_fixture(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        d = Path(tmp.name)
        _git(d, "init", "-q", "-b", "main")
        base = _commit_files(d, "root", {"a": "a"})
        real = _commit_files(d, "work", {"b": "b"})
        near = _commit_files(d, "more", {f"f{i}": "x" for i in range(49)})
        dev = _commit_files(d, "dev", {f"g{i}": "x" for i in range(50)})
        _git(d, "checkout", "-q", "-b", "target", base)
        merge = _commit_files(d, "squash", {"b": "b"})
        entries = [dict(repo="o/r", pr=i, kind="squash", parents=[base, head],
                        base=base, merge=merge) for i, head in enumerate((dev, real, near), 1)]
        return d, entries

    def test_backport_stats_counts_both_sides(self):
        d, entries = self.audit_fixture()
        for e, commits, files in zip(entries, (3, 1, 2), (100, 1, 50)):
            stats = collect.backport_stats(d, *e["parents"], e["base"], e["merge"])
            self.assertEqual(stats, dict(side_commits=commits, side_files=files, squash_files=1))
            self.assertFalse(collect.looks_like_backport(d, *e["parents"], e["base"], e["merge"]))

    def test_audit_rows_flag_backport_and_keep_real_squash(self):
        d, entries = self.audit_fixture()
        entries.append(dict(entries[0], kind="merge"))
        rows = collect.audit_backports(entries, d, "", set(), clone=lambda *_: d)
        self.assertEqual([r["verdict"] for r in rows], ["backport", "ok", "near"])

    def test_audit_missing_object_is_unknown(self):
        d, entries = self.audit_fixture()
        entries[0]["parents"][1] = "f" * 40
        rows = collect.audit_backports(entries[:1], d, "", set(), clone=lambda *_: d)
        self.assertEqual(rows[0]["verdict"], "unknown")
        self.assertIsNone(rows[0]["side_files"])
        self.assertEqual(collect.audit_exit_code(rows, {("o/r", 1)}), 1)

    def test_audit_exit_code_table(self):
        for verdict, exclude, expected in [
            ("backport", {("o/r", 1)}, 0), ("backport", set(), 1),
            ("near", set(), 0), ("ok", set(), 0),
        ]:
            with self.subTest(verdict=verdict, exclude=exclude):
                row = dict(repo="o/r", pr=1, verdict=verdict)
                self.assertEqual(collect.audit_exit_code([row], exclude), expected)

    def test_is_backport_table(self):
        table = [
            # (squash files, PR-side files since base, backport?)
            (3, 5016, True),      # home-assistant/core#191783
            (0, 100, True),
            (10, 100, True),
            (11, 100, False),     # ratio below 10
            (3, 99, False),       # PR side too small to call it a far-ahead branch
            (39, 39, False),      # ordinary squash: applies the whole PR side
            (500, 520, False),    # a big but genuine PR
            (1817, 10, False),    # target moved far under a stacked PR: not a backport
        ]
        for squash, side, want in table:
            with self.subTest(squash=squash, side=side):
                self.assertEqual(collect.is_backport(squash, side), want)

    def test_resolve_drops_backport_squash_and_keeps_real_squash(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            _git(d, "init", "-q", "-b", "main")
            base = _commit_files(d, "root", {"a.py": "a\n"})
            # theirs of the backport: a dev branch far ahead (many commits and files)
            _git(d, "checkout", "-q", "-b", "dev")
            for i in range(collect.BACKPORT_MIN_SIDE_COMMITS + 5):
                _commit_files(d, f"dev {i}", {f"dev/f{i}_{j}.py": f"{i}\n" for j in range(3)})
            dev_head = _commit_files(d, "fix on dev", {"fix.py": "fix\n"})
            # theirs of a genuine agent PR
            _git(d, "checkout", "-q", "-b", "pr", base)
            pr_head = _commit_files(d, "agent work", {"b.py": "b\n"})
            _git(d, "checkout", "-q", "main")
            ours = _commit_files(d, "main work", {"a.py": "a2\n"})
            backport = _commit_files(d, "Backport fix (#20)\n\nCo-authored-by: Cursor Agent <cursoragent@cursor.com>",
                                     {"fix.py": "fix\n"})
            real = _commit_files(d, "Add b (#21)\n\nCo-authored-by: Cursor Agent <cursoragent@cursor.com>",
                                 {"b.py": "b\n"})
            cands = collect.find_candidates(d, collect.read_log(d))
            self.assertEqual(sorted(c["pr"] for c in cands), [20, 21])
            heads = {20: dev_head, 21: pr_head}
            got = collect.resolve("o/r", "python", d, cands, 10, heads=heads)
            self.assertEqual([(e.pr, e.merge) for e in got], [(21, real)])
            self.assertEqual(got[0].parents, [backport, pr_head])
            self.assertTrue(collect.looks_like_backport(d, ours, dev_head, base, backport))
            # the exclude list drops a PR the heuristic keeps
            self.assertEqual(collect.resolve("o/r", "python", d, cands, 10, {("o/r", 21)}, heads), [])
            self.assertEqual(len(collect.resolve("x/y", "python", d, cands, 10, {("o/r", 21)}, heads)), 1)

    def test_backport_check_keeps_entry_when_objects_are_missing(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            _git(d, "init", "-q", "-b", "main")
            sha = _commit_files(d, "root", {"a": "a"})
            self.assertIsNone(collect.changed_files(d, sha, "f" * 40))
            self.assertFalse(collect.looks_like_backport(d, sha, "f" * 40, sha, sha))


class SearchAgentPrs(unittest.TestCase):
    def fake(self):
        fx = json.loads((HERE / "fixtures" / "api_search.json").read_text())
        pulls = {pr["number"]: pr for pr in api_fixture() + fx["extra_pulls"]}
        urls = []

        def fetch(url):
            urls.append(url)
            if "/search/issues" in url:
                return {"items": fx["items"]}
            return pulls[int(url.rsplit("/", 1)[1])]

        return fetch, urls

    def test_keeps_agent_prs_drops_human_unmerged_and_dedups(self):
        fetch, urls = self.fake()
        got = collect.search_agent_prs("o/r", fetch, ["codex", "devin"], pages=2)
        self.assertEqual(sorted((c["pr"], c["agent"]) for c in got), [(103, "devin"), (104, "codex"), (105, "codex")])
        pulls = [u for u in urls if "/pulls/" in u]
        self.assertEqual(len(pulls), len(set(pulls)))  # each PR read once across the 6 queries
        self.assertEqual(sum("/search/issues" in u for u in urls), 6)
        self.assertTrue(any("author:app/devin-ai-integration" in u for u in urls))
        self.assertTrue(any("head:codex" in u for u in urls))

    def test_agent_filter(self):
        fetch, _ = self.fake()
        got = collect.search_agent_prs("o/r", fetch, ["devin"])
        self.assertEqual([c["pr"] for c in got], [103])


class RebaseGuard(unittest.TestCase):
    def test_only_matching_pr_number_counts_as_squash(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            _git(d, "init", "-q", "-b", "main")
            _commit_files(d, "root", {"a": "a"})
            ok = _commit_files(d, "Add b (#30)", {"b": "b"})
            rebased = _commit_files(d, "Add c", {"c": "c"})
            other = _commit_files(d, "Add d (#99)", {"d": "d"})
            _git(d, "checkout", "-q", "-b", "side", "HEAD~3")
            _commit_files(d, "side", {"s": "s"})
            _git(d, "checkout", "-q", "main")
            _git(d, "merge", "-q", "--no-ff", "side", "-m", "Merge pull request #33 from o/codex/x")
            merge_ok = _git(d, "rev-parse", "HEAD")
            _git(d, "checkout", "-q", "-b", "side2", "HEAD~1")
            _commit_files(d, "side2", {"t": "t"})
            _git(d, "checkout", "-q", "main")
            _git(d, "merge", "-q", "--no-ff", "side2", "-m", "Merge pull request #35 from o/codex/y")
            merge_bad = _git(d, "rev-parse", "HEAD")
            head = "f" * 40
            mk = lambda pr, sha: {"kind": "api", "pr": pr, "merge": sha, "head": head, "agent": "codex", "signal": "x"}
            cands = [mk(30, ok), mk(31, rebased), mk(30, other), mk(33, merge_ok), mk(34, merge_bad)]
            got = collect.api_to_git_candidates(d, cands)
            self.assertEqual([(c["pr"], c["kind"], c["merge"]) for c in got], [(30, "squash", ok), (33, "merge", merge_ok)])
            self.assertEqual(got[0]["parents"][1], head)


class AppendMode(unittest.TestCase):
    def entry(self, pr, merge, repo="o/r"):
        return collect.Entry(repo, "go", "codex", "squash", pr, merge * 40, ["a" * 40, "b" * 40], "c" * 40, "x")

    def test_existing_kept_in_order_and_new_deduped(self):
        x = self.entry(1, "1")
        existing = [x.__dict__]
        new = [self.entry(1, "2"), self.entry(5, "1"), self.entry(2, "3"), self.entry(3, "4"),
               self.entry(4, "5"), self.entry(9, "6", "p/q")]
        got = collect.append_entries(existing, new, add_limit=2, exclude={("p/q", 9)})
        self.assertEqual([(e.repo, e.pr) for e in got], [("o/r", 2), ("o/r", 3)])

    def test_main_append_round_trips_existing_entries(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "corpus.toml"
            x = self.entry(1, "1")
            out.write_text(collect.dump_corpus([x], collect.HEADER))
            before = out.read_text()
            kept = [collect.Entry(**{k: e[k] for k in ("repo", "lang", "agent", "kind", "pr", "merge", "parents", "base", "signal")})
                    for e in collect.load_corpus(out)]
            self.assertEqual(collect.dump_corpus(kept, collect.HEADER), before)
            collect.write_atomic(out, "x = 1\n")
            self.assertEqual(out.read_text(), "x = 1\n")
            self.assertFalse((Path(tmp) / "corpus.toml.tmp").exists())


class Excludes(unittest.TestCase):
    def test_load_excludes(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "exclude.toml"
            self.assertEqual(collect.load_excludes(p), set())  # missing file
            p.write_text('[[exclude]]\nrepo = "o/r"\npr = 5\nreason = "backport"\n')
            self.assertEqual(collect.load_excludes(p), {("o/r", 5)})
            for bad in ('repo = "o/r"\npr = 5', 'repo = "o/r"\npr = "5"\nreason = "x"', 'pr = 5\nreason = "x"'):
                with self.subTest(bad=bad):
                    p.write_text("[[exclude]]\n" + bad + "\n")
                    with self.assertRaises(ValueError):
                        collect.load_excludes(p)

    def test_committed_exclude_list_names_the_home_assistant_backport(self):
        excl = collect.load_excludes(HERE / "exclude.toml")
        self.assertIn(("home-assistant/core", 191783), excl)


class CorpusFormat(unittest.TestCase):
    SHA = "0123456789abcdef0123456789abcdef01234567"

    def good(self, **kw):
        e = {"repo": "o/r", "lang": "go", "agent": "codex", "kind": "squash", "pr": 3,
             "merge": "a" * 40, "parents": ["b" * 40, "c" * 40], "base": "d" * 40, "signal": "x"}
        e.update(kw)
        return e

    def test_validate_entry_rejects_bad_entries(self):
        self.assertEqual(collect.validate_entry(self.good()), [])
        bad = [
            {"repo": "noslash"},
            {"merge": "abc"},
            {"parents": ["b" * 40]},
            {"parents": ["b" * 40, "b" * 40]},
            {"parents": ["a" * 40, "c" * 40]},
            {"base": "b" * 40},
            {"agent": "human"},
            {"agent": None},
            {"lang": "rust"},
            {"pr": 0},
        ]
        for kw in bad:
            with self.subTest(kw=kw):
                self.assertNotEqual(collect.validate_entry(self.good(**kw)), [])

    def test_dump_round_trips_through_tomllib(self):
        e = collect.Entry("o/r", "ts", "cursor", "merge", 4, "a" * 40, ["b" * 40, "c" * 40], "d" * 40,
                          'text:quote " and \\ backslash')
        data = tomllib.loads(collect.dump_corpus([e, e], "hdr\n\nline"))
        self.assertEqual(len(data["merge"]), 2)
        self.assertEqual(data["merge"][0]["signal"], e.signal)
        self.assertEqual(data["merge"][0]["parents"], e.parents)


class Corpus(unittest.TestCase):
    """The committed corpus.toml."""

    @classmethod
    def setUpClass(cls):
        cls.entries = collect.load_corpus(HERE / "corpus.toml")

    def test_corpus_toml_is_valid(self):
        self.assertTrue(self.entries)
        for i, e in enumerate(self.entries):
            for key in ("repo", "merge", "parents", "agent"):
                self.assertIn(key, e, f"entry {i}")
            self.assertEqual(len(e["parents"]), 2, f"entry {i}")
            self.assertTrue(e["agent"], f"entry {i}")
            self.assertEqual(collect.validate_entry(e), [], f"entry {i}: {e}")

    def test_corpus_size_and_coverage(self):
        self.assertGreaterEqual(len(self.entries), 200)
        self.assertGreaterEqual(len({e["repo"] for e in self.entries}), 10)
        langs = collections.Counter("ts/js" if e["lang"] in ("ts", "js") else e["lang"] for e in self.entries)
        for lang in ("ts/js", "python", "go"):
            self.assertGreaterEqual(langs[lang], 40, lang)
        self.assertGreaterEqual(len({e["agent"] for e in self.entries}), 4)

    def test_no_duplicate_merges(self):
        keys = [(e["repo"], e["merge"]) for e in self.entries]
        self.assertEqual(len(keys), len(set(keys)))

    def test_no_excluded_entries(self):
        excl = collect.load_excludes(HERE / "exclude.toml")
        for e in self.entries:
            self.assertNotIn((e["repo"], e["pr"]), excl, e["merge"])

    def test_repos_toml_lists_every_corpus_repo(self):
        with open(HERE / "repos.toml", "rb") as f:
            repos = {r["name"]: r["lang"] for r in tomllib.load(f)["repo"]}
        for e in self.entries:
            self.assertEqual(repos.get(e["repo"]), e["lang"], e["repo"])


if __name__ == "__main__":
    unittest.main()
