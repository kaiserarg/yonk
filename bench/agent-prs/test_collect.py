"""Offline tests for collect.py and corpus.toml.

Run: python3 -m unittest discover -s bench/agent-prs   (or: cd bench/agent-prs && python3 -m unittest)
"""

from __future__ import annotations

import collections
import contextlib
import hashlib
import io
import json
import os
import random
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest import mock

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


DAY = 86400


def pair_fixture_records(case: dict) -> list[dict]:
    """fixtures/pair_prs.json gives times in days, to stay readable."""
    out = []
    for r in case["records"]:
        states = [{"head": s["head"], "base": "0" * 40, "base_date": s["base_day"] * DAY,
                   "start": s["start_day"] * DAY, "files": s["files"]} for s in r["states"]]
        out.append({"pr": r["pr"], "agent": r["agent"], "signal": "x", "merge": f"{r['pr']:040x}",
                    "end": r["end_day"] * DAY, "states": states, "keys": r["keys"]})
    return out


def select(records: list[dict], seeds: list[dict] = ()) -> list[collect.Pair]:
    return collect.eligible_pairs("o/r", "go", records, collect.stack_ids("o/r", records, seeds))


def many_records(n: int) -> list[dict]:
    """n PRs, all open together, all touching one file, each its own stack."""
    return [{"pr": i, "agent": "codex", "signal": "x", "merge": f"{i:040x}", "end": (10 + i % 3) * DAY,
             "keys": [f"k{i}"], "states": [{"head": f"{i + 1000:040x}", "base": "0" * 40, "base_date": DAY,
                                            "start": 2 * DAY, "files": ["x.go"]}]} for i in range(1, n + 1)]


class PairSelection(unittest.TestCase):
    def test_table(self):
        for case in json.loads((HERE / "fixtures" / "pair_prs.json").read_text()):
            with self.subTest(case["name"]):
                got = select(pair_fixture_records(case), case.get("seeds", ()))
                self.assertEqual([[p.prs, p.parents] for p in got], case["expect"])

    def test_a_pr_is_used_at_most_twice(self):
        pairs = select(many_records(9))
        uses = collections.Counter(pr for p in pairs for pr in p.prs)
        self.assertEqual(max(uses.values()), collect.PAIRS_PER_PR)

    def test_agents_and_stacks_follow_the_pr_order(self):
        recs = many_records(2)
        recs[0].update(end=20 * DAY, agent="cursor")
        p = select(recs)[0]
        self.assertEqual((p.prs, p.agents, p.stacks), ([2, 1], ["codex", "cursor"], ["o/r#2", "o/r#1"]))

    def test_input_order_does_not_change_the_result(self):
        recs = many_records(20)
        recs[3]["keys"] += recs[7]["keys"]
        want = collect.dump_pairs(select(recs))
        self.assertIn("[[pair]]", want)
        for seed in range(5):
            random.Random(seed).shuffle(recs)
            self.assertEqual(collect.dump_pairs(select(recs)), want)

    def test_order_is_the_hash_not_the_pr_number(self):
        def digest(p):
            return hashlib.sha256("o/r#{}#{}".format(*sorted(p.prs)).encode()).hexdigest()
        pairs = select(many_records(20))
        self.assertEqual([digest(p) for p in pairs], sorted(map(digest, pairs)))


class PairGitLayer(unittest.TestCase):
    """Records and conflict counts from a real repo with fixed dates."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.d = Path(tmp.name)
        self.day = 0
        lines = [f"line {i}\n" for i in range(30)]
        self.text = lambda **kw: "".join(kw.get(f"l{i}", x) for i, x in enumerate(lines))
        _git(self.d, "init", "-q", "-b", "main")
        self.commit(1, "root", {"a.py": self.text(), "notes.md": "n\n"})

    def commit(self, day, msg, files, *git_args):
        date = f"2026-03-{day:02d}T00:00:00+00:00"
        with mock.patch.dict(os.environ, GIT_AUTHOR_DATE=date, GIT_COMMITTER_DATE=date):
            if git_args:
                _git(self.d, *git_args)
                return _git(self.d, "rev-parse", "HEAD")
            return _commit_files(self.d, msg, files)

    def branch(self, name, start="main"):
        _git(self.d, "checkout", "-q", "-B", name, start)

    def squash(self, day, pr, files):
        _git(self.d, "checkout", "-q", "main")
        return self.commit(day, f"PR (#{pr})\n\nCo-authored-by: Cursor <cursoragent@cursor.com>", files)

    def build(self):
        heads = {}
        self.branch("p1")
        heads[1] = self.commit(2, "one \u2028 odd\x85subject", {"a.py": self.text(l3="one\n"), "notes.md": "one\n"})
        self.branch("p2")
        old2 = self.commit(3, "two", {"a.py": self.text(l3="two\n"), "notes.md": "two\n"})
        self.branch("p3")
        heads[3] = self.commit(3, "three", {"a.py": self.text(l25="three\n")})
        self.squash(5, 1, {"a.py": self.text(l3="one\n"), "notes.md": "one\n"})
        # PR 2 is updated from main after PR 1 landed, and its author resolves the conflict.
        _git(self.d, "checkout", "-q", "p2")
        self.commit(6, "", {}, "merge", "-q", "-s", "ours", "main", "-m", "Merge branch 'main' into p2")
        heads[2] = _git(self.d, "rev-parse", "HEAD")
        self.squash(7, 2, {"a.py": self.text(l3="two\n"), "notes.md": "two\n"})
        self.squash(8, 3, {"a.py": self.text(l3="two\n", l25="three\n")})
        return heads, old2

    def records(self, heads, until="2026-04-01", exclude=frozenset()):
        return collect.pr_records("o/r", self.d, "2026-01-01", until, exclude, heads)

    def test_conflicting_and_clean_pairs(self):
        heads, old2 = self.build()
        recs = self.records(heads)
        self.assertEqual([r["pr"] for r in recs], [1, 2, 3])
        self.assertEqual([s["head"] for s in recs[1]["states"]], [heads[2], old2])
        self.assertTrue(any("\u2028" in k for k in recs[0]["keys"]))
        merged = {r["pr"]: r["merge"] for r in recs}
        got = {tuple(p.prs): collect.count_conflicts(self.d, p, merged[p.prs[0]]) for p in select(recs)}
        self.assertEqual({k: (p.git_conflicts, p.code_conflicts, p.shared_conflicts) for k, p in got.items()},
                         {(1, 2): (2, 1, 2), (1, 3): (0, 0, 0), (2, 3): (0, 0, 0)})
        self.assertEqual(got[1, 2].parents, [heads[1], old2])
        self.assertEqual(got[1, 2].base, _git(self.d, "merge-base", heads[1], old2))
        self.assertEqual(collect.validate_pair(tomllib.loads(collect.dump_pairs([got[1, 2]]))["pair"][0]), [])

    def test_until_and_exclude(self):
        heads, _ = self.build()
        self.assertEqual([r["pr"] for r in self.records(heads, until="2026-03-07")], [1])
        self.assertEqual([r["pr"] for r in self.records(heads, exclude={("o/r", 1)})], [2, 3])

    def test_integration_branches_are_left_out(self):
        heads, _ = self.build()
        with mock.patch.object(collect, "PAIR_MAX_COMMITS", 1):  # PR 2 has two commits
            self.assertEqual([r["pr"] for r in self.records(heads)], [1, 3])

    def test_unusable_merges_are_dropped(self):
        heads, old2 = self.build()
        merge1 = next(r["merge"] for r in self.records(heads) if r["pr"] == 1)
        root = _git(self.d, "merge-base", heads[1], old2)
        table = [("later head contains the earlier merge", [heads[1], heads[2]], root, merge1),
                 ("base is a parent", [root, old2], root, None),
                 ("missing commit", [heads[1], "f" * 40], root, None),
                 ("diverged targets: merge-base is neither PR's base", [heads[1], old2], merge1, None)]
        for name, parents, base, merged in table:
            with self.subTest(name):
                p = collect.Pair("o/r", "go", [1, 2], ["codex"] * 2, parents, base, [base] * 2, ["x"] * 2, ["o/r#1", "o/r#2"])
                self.assertIsNone(collect.count_conflicts(self.d, p, merged))

    def test_user_git_config_does_not_change_the_count(self):
        heads, old2 = self.build()
        cfg = self.d / "user.gitconfig"
        cfg.write_text(f"[merge]\n\tdefault = ours\n[core]\n\tattributesFile = {self.d}/attrs\n")
        (self.d / "attrs").write_text("* merge=union\n")
        with mock.patch.dict(os.environ, GIT_CONFIG_GLOBAL=str(cfg)):
            self.assertEqual(collect.conflicted_files(self.d, heads[1], old2), ["a.py", "notes.md"])


class PairCaps(unittest.TestCase):
    TARGET = 100  # repo cap 15, stack cap 5

    def pair(self, n, a, b):
        return collect.Pair("o/r", "go", [a, b], ["codex"] * 2, ["a" * 40, "b" * 40], "c" * 40, ["c" * 40] * 2, ["x"] * 2,
                            [f"o/r#{a}", f"o/r#{b}"], n, 0)

    def kept(self, pairs, seeds=()):
        return [p.prs for p in collect.cap_pairs(iter(pairs), seeds, self.TARGET)]

    def test_repo_cap(self):
        pairs = [self.pair(4, 2 * i, 2 * i + 1) for i in range(1, 6)] + [self.pair(3, 20, 21), self.pair(0, 22, 23)]
        # 4+4+4 fit, two more 4s would pass 15, the 3 fits exactly, then the repo stops.
        self.assertEqual(self.kept(pairs), [[2, 3], [4, 5], [6, 7], [20, 21]])

    def test_stack_cap_through_either_pr(self):
        pairs = [self.pair(3, 1, 2), self.pair(3, 1, 3), self.pair(3, 4, 2), self.pair(2, 5, 1), self.pair(3, 6, 7)]
        self.assertEqual(self.kept(pairs), [[1, 2], [5, 1], [6, 7]])

    def test_seeds_count_towards_both_caps(self):
        seeds = [dict(repo="o/r", pr=1, stack="o/r#1", git_conflicts=5), dict(repo="o/r", pr=9, stack="o/r#9", git_conflicts=5)]
        pairs = [self.pair(1, 1, 2), self.pair(0, 1, 3), self.pair(5, 4, 5), self.pair(1, 6, 7)]
        self.assertEqual(self.kept(pairs, seeds), [[1, 3], [4, 5]])

    def test_oversized_pair_is_skipped_and_the_walk_goes_on(self):
        self.assertEqual(self.kept([self.pair(6, 1, 2), self.pair(5, 3, 4)]), [[3, 4]])

    def test_clean_pairs_stay_up_to_the_pair_limit(self):
        pairs = [self.pair(0, 2 * i, 2 * i + 1) for i in range(1, collect.PAIRS_PER_REPO + 9)]
        self.assertEqual(len(self.kept(pairs)), collect.PAIRS_PER_REPO)

    def test_shortfall_writes_nothing(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "corpus.toml"
            out.write_text("# untouched\n")
            seeds = [dict(repo="o/r", pr=1, stack="o/r#1", git_conflicts=4)]
            with contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(collect.write_pairs(out, [self.pair(5, 1, 2)], seeds, 10), 1)
                self.assertEqual(out.read_text(), "# untouched\n")
                self.assertEqual(collect.write_pairs(out, [self.pair(5, 1, 2)], seeds, 9), 0)
            self.assertEqual(len(collect.load_pairs(out)), 1)


class PairFormat(unittest.TestCase):
    def good(self, **kw):
        p = {"repo": "o/r", "lang": "go", "kind": "pair", "prs": [3, 2], "agents": ["codex", "cursor"],
             "parents": ["a" * 40, "b" * 40], "base": "c" * 40, "bases": ["c" * 40, "e" * 40], "signals": ["x", "y"], "stacks": ["o/r#3", "o/r#2"],
             "git_conflicts": 2, "code_conflicts": 1, "shared_conflicts": 2}
        p.update(kw)
        return p

    def test_validate_pair(self):
        self.assertEqual(collect.validate_pair(self.good()), [])
        for kw in ({"merge": "d" * 40}, {"kind": "merge"}, {"repo": "x"}, {"lang": "rust"}, {"prs": [3, 3]},
                   {"prs": [3]}, {"agents": ["codex", "human"]}, {"parents": ["a" * 40, "b"]}, {"base": "a" * 40},
                   {"base": None}, {"signals": ["x", ""]}, {"stacks": ["o/r#3", "o/r#3"]}, {"stacks": ["p/q#3", "o/r#2"]},
                   {"git_conflicts": -1}, {"code_conflicts": 3},
                   {"shared_conflicts": 3}, {"bases": ["e" * 40, "e" * 40]}):
            with self.subTest(kw=kw):
                self.assertNotEqual(collect.validate_pair(self.good(**kw)), [])

    def test_round_trip(self):
        with tempfile.TemporaryDirectory() as tmp:
            raw = {k: v for k, v in self.good(signals=['text:quote " and \\', "y"]).items() if k != "kind"}
            pair = collect.Pair(**raw)
            out = Path(tmp) / "corpus.toml"
            collect.write_corpus(out, [], [pair])
            self.assertEqual(collect.load_pairs(out), [pair])
            self.assertEqual(collect.load_corpus(out), [])

    def test_default_and_append_modes_keep_the_pairs(self):
        merge = collect.Entry("o/r", "go", "codex", "squash", 1, "1" * 40, ["a" * 40, "b" * 40], "c" * 40, "x")
        pair = collect.Pair(**{k: v for k, v in self.good().items() if k != "kind"})
        with tempfile.TemporaryDirectory() as tmp:
            out, repos = Path(tmp) / "corpus.toml", Path(tmp) / "repos.toml"
            repos.write_text("repo = []\n")
            for mode, merges in ((["--append"], 1), ([], 0)):
                with self.subTest(mode=mode), contextlib.redirect_stderr(io.StringIO()):
                    collect.write_corpus(out, [merge], [pair])
                    self.assertEqual(collect.main([*mode, "--out", str(out), "--repos", str(repos)]), 0)
                    self.assertEqual(collect.load_pairs(out), [pair])
                    self.assertEqual(len(collect.load_corpus(out)), merges)


class CommittedPairs(unittest.TestCase):
    """The pairs in the committed corpus.toml, old conflicted entries included."""

    MERGES_SHA256 = "35ca2af829ab1f187f2715982b5202cb71fceccfebc131e7d2609115097f4dd1"

    @classmethod
    def setUpClass(cls):
        cls.text = (HERE / "corpus.toml").read_text()
        cls.raw = tomllib.loads(cls.text)
        cls.pairs = collect.load_pairs(HERE / "corpus.toml")
        cls.seeds = collect.load_seeds(HERE / "git_conflicts.toml")
        cls.total = sum(x["git_conflicts"] for x in cls.raw["pair"] + cls.seeds)

    def test_first_305_entries_are_unchanged(self):
        self.assertEqual(len(self.raw["merge"]), 305)
        old = self.text.partition("\n# Pairs: ")[0]
        self.assertEqual(old.count("[[merge]]\n"), 305)
        self.assertEqual(hashlib.sha256(old.encode()).hexdigest(), self.MERGES_SHA256)

    def test_every_pair_is_valid_and_unique(self):
        for p in self.raw["pair"]:
            self.assertEqual(collect.validate_pair(p), [], p)
        keys = [(p.repo, *sorted(p.prs)) for p in self.pairs]
        self.assertEqual(len(keys), len(set(keys)))

    def test_enough_conflicted_files(self):
        self.assertGreaterEqual(self.total, 200)  # the bead's bar
        self.assertGreaterEqual(self.total, collect.PAIR_TARGET)  # what makes the caps percentages

    def test_repo_and_stack_caps_hold(self):
        repos, stacks = collections.Counter(), collections.Counter()
        for s in self.seeds:
            repos[s["repo"]] += s["git_conflicts"]
            stacks[s["stack"]] += s["git_conflicts"]
        for p in self.pairs:
            repos[p.repo] += p.git_conflicts
            for s in p.stacks:
                stacks[s] += p.git_conflicts
        self.assertLessEqual(max(repos.values()) / self.total, 0.15)
        self.assertLessEqual(max(stacks.values()) / self.total, 0.05)

    def test_seeds_are_corpus_entries(self):
        merges = {(m["repo"], m["pr"]) for m in self.raw["merge"]}
        self.assertTrue({(s["repo"], s["pr"]) for s in self.seeds} <= merges)
        self.assertEqual(sum(s["git_conflicts"] for s in self.seeds), 26)

    def test_no_excluded_pr(self):
        excl = collect.load_excludes(HERE / "exclude.toml")
        self.assertFalse({(p.repo, pr) for p in self.pairs for pr in p.prs} & excl)

    def test_readme_tables_are_the_stats_output(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(collect.main(["--stats"]), 0)
        self.assertIn(out.getvalue(), (HERE / "README.md").read_text())


if __name__ == "__main__":
    unittest.main()
