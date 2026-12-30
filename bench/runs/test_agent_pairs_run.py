"""The committed agent-PR pairs runs are what docs/BENCHMARK.md publishes
(beads yonk-9pd6z, yonk-rk03r, yonk-5yb3j and yonk-l9lm5). Offline: python3 -m unittest discover -s bench/runs"""

import glob
import json
import os
import re
import sys
import tempfile
import tomllib
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.dirname(HERE))
import agent_pairs_replay as pairs  # noqa: E402
import aggregate  # noqa: E402

# The repos the first run left out.
LEFT_OUT = {"BerriAI/litellm", "getsentry/sentry", "grafana/grafana", "home-assistant/core", "microsoft/vscode"}
# The repos the 2026-12-24 rerun (bead yonk-ccmsd.13) left out; the 5-repo run replays them.
FIVE = LEFT_OUT - {"getsentry/sentry"} | {"supabase/supabase"}
NAMES = {"yonk": "Yonk", "weave": "weave 0.7.1", "mergiraf": "Mergiraf 0.20.0"}


def run_dir(suffix):
    (d,) = glob.glob(os.path.join(HERE, "*" + suffix))
    return d


def read(*path):
    with open(os.path.join(*path), encoding="utf-8") as f:
        return f.read()


def section(text, title):
    """The `## ` section of a markdown file whose heading holds `title`."""
    (body,) = [s for s in re.split(r"(?m)^## ", text) if title in s.split("\n")[0]]
    return body


def left_out(corpus):
    """The repos the comment of a run's corpus.toml names as left out."""
    line = (re.findall(r"(?m)^#.*left out: (.*)\.$", corpus) or [""])[0]
    return {r.strip() for r in line.split(",") if r.strip()}


def as_recorded(got, want):
    """Compare what a run of the saved file's age recorded: aggregate.py began
    to keep each tool's `by_kind` later. A saved file that has any is compared
    whole."""
    if '"by_kind"' in json.dumps(want["tools"]):
        return
    for repo in got["tools"]["repos"]:
        for run in repo["runs"].values():
            (run.get("counts") or {}).pop("by_kind", None)
    for total in got["tools"]["totals"].values():
        total.pop("by_kind", None)


class RunChecks:
    """What holds for every committed run. A subclass sets the run directory,
    the bead in the heading of its BENCHMARK.md section, and the words in the
    heading of the AGENT_PRS.md section that has its loss table."""

    SUFFIX = BEAD = LOSSES = None

    @classmethod
    def setUpClass(cls):
        cls.run_dir = run_dir(cls.SUFFIX)
        cls.corpus = os.path.join(cls.run_dir, "corpus.toml")
        cls.files = pairs.load_run(cls.run_dir)
        cls.checks = json.loads(read(cls.run_dir, "checks.json"))
        cls.doc = section(read(ROOT, "docs", "BENCHMARK.md"), cls.BEAD)
        cls.losses = section(read(ROOT, "docs", "bench", "AGENT_PRS.md"), cls.LOSSES)
        cls.combined = json.loads(read(cls.run_dir + ".json"))

    def test_aggregate_reproduces_the_committed_json(self):
        with tempfile.TemporaryDirectory() as t:
            out = os.path.join(t, "out.json")
            stdout, sys.stdout = sys.stdout, open(os.devnull, "w")
            try:
                aggregate.main(["combine", self.corpus, self.run_dir, out, os.path.join(t, "out.md"),
                                "--tools", "git,yonk,weave,mergiraf"])
            finally:
                sys.stdout.close()
                sys.stdout = stdout
            got, want = json.loads(read(out)), json.loads(read(self.run_dir + ".json"))
        for d in (got, want):
            d.pop("generated_at")
            d.pop("notes", None)
        as_recorded(got, want)
        self.assertEqual(got, want)

    def test_published_total_is_the_run(self):
        run = self.combined
        # Every entry of the run's corpus was replayed or skipped; the section says how many, and which repos are left out.
        self.assertEqual(run["totals"]["merges"] + run["totals"]["skipped"], read(self.corpus).count("[[merge]]"))
        self.assertIn(f"{run['totals']['merges']} entries", " ".join(self.doc.split()))
        for repo in left_out(read(self.corpus)):
            self.assertIn(repo, self.doc)
        for tool, name in NAMES.items():
            t = run["tools"]["totals"][tool]
            rows = [re.sub(r"[*,]", "", r) for r in re.findall(rf"(?m)^\| {re.escape(name)} \|.*$", self.doc)]
            want = f"| {name} | {t['conflicts_removed']} | {t['conflicts_removed'] * 1000 // t['git_conflicts'] / 10:g}% | {t['conflicts_added']} |"
            self.assertTrue(any(r.startswith(want) for r in rows), want)

    def test_published_split_and_losses_are_the_report(self):
        published = {re.sub(r"[*,]", "", l) for l in (self.doc + self.losses).split("\n")}
        for line in pairs.report(self.run_dir).split("\n"):
            self.assertIn(line, published)

    def test_no_pair_is_compared_with_a_human(self):
        for f in glob.glob(os.path.join(self.run_dir, "*-pairs*.bench.json")):
            d = json.loads(read(f))
            self.assertNotIn("human", d, f)
            self.assertEqual([v for k, v in d["summary"].items() if k.endswith("_human") and v], [], f)

    def test_hand_checks_cover_the_sample_and_every_flagged_file(self):
        got = {}
        for c in self.checks:
            self.assertIn(c["verdict"], ("right", "false_clean", "unsure"))
            self.assertTrue(c["reason"])
            key = (c["merge"], c["path"])
            self.assertIn(key, pairs.removals(self.files, c["tool"]))
            got.setdefault(c["tool"], []).append(key)
        for t in pairs.TOOLS:
            self.assertEqual(len(got[t]), len(set(got[t])))
            self.assertEqual(set(pairs.sample(self.files, t)) - set(got[t]), set(), t)
            self.assertGreaterEqual(len(got[t]), min(30, len(pairs.removals(self.files, t))))


class FirstRunTest(RunChecks, unittest.TestCase):
    SUFFIX, BEAD, LOSSES = "-agent-prs-pairs", "yonk-9pd6z", "The losses by reason"

    def test_nothing_was_skipped_and_the_left_out_repos_are_named(self):
        self.assertEqual(self.combined["totals"]["skipped"], 0)
        self.assertEqual(left_out(read(self.corpus)), LEFT_OUT)

    def test_at_most_five_follow_ups_each_with_a_fixture_and_a_known_merge(self):
        body = section(read(ROOT, "docs", "bench", "AGENT_PRS.md"), "Follow-ups")
        items = re.findall(r"(?ms)^\d+\. .*?(?=^\d+\. |\Z)", body)
        self.assertTrue(1 <= len(items) <= 5, len(items))
        for item in items:
            (fixture,) = re.findall(r"fixtures/([\w-]+)", item)
            names = {n.split(".")[0] for n in os.listdir(os.path.join(self.run_dir, "fixtures", fixture))}
            self.assertLessEqual({"base", "ours", "theirs", "expected"}, names, fixture)
            (merge,) = re.findall(r"merge `([0-9a-f]{12})`", item)
            self.assertTrue(any(m.startswith(merge) and "yonk" in x["left"] for (m, _), x in self.files.items()), merge)


class AddedRunChecks(RunChecks):
    """What also holds for a run of the repos an earlier one left out: REPOS,
    each whole, with every removal of Yonk's read by hand."""

    REPOS = frozenset()

    def test_each_repo_has_every_entry_of_the_corpus(self):
        with tempfile.TemporaryDirectory() as t:
            whole = pairs.write_corpus(pairs.CORPUS, os.path.join(t, "c.toml"),
                                       sorted(self.REPOS))
        with open(self.corpus, "rb") as f:
            self.assertEqual(tomllib.load(f)["merge"], whole)

    def test_no_repo_is_partial(self):
        metas = glob.glob(os.path.join(self.run_dir, "*.meta.json"))
        with open(self.corpus, "rb") as f:
            slugs = {pairs.slug(m["repo"]) for m in tomllib.load(f)["merge"]}
        self.assertEqual({os.path.basename(m) for m in metas},
                         {s + t + ".meta.json" for s in slugs for t in ("", "@weave", "@mergiraf")})
        for m in metas:
            self.assertEqual(json.loads(read(m))["status"], "ok", m)

    def test_git_conflicts_match_the_corpus_for_every_pair(self):
        with open(self.corpus, "rb") as f:
            want = {m["merge"]: m["git_conflicts"] for m in tomllib.load(f)["merge"] if "git_conflicts" in m}
        got = dict.fromkeys(want, 0)
        for (merge, _), x in self.files.items():
            if x["git"] and merge in got:
                got[merge] += 1
        self.assertEqual(got, want)

    def test_the_section_states_the_skipped_count(self):
        self.assertIn(f"{self.combined['totals']['skipped']} skipped", " ".join(self.doc.split()))

    def test_every_yonk_removal_was_read_by_hand(self):
        read_ = {(c["merge"], c["path"]) for c in self.checks if c["tool"] == "yonk"}
        self.assertEqual(read_, set(pairs.removals(self.files, "yonk")))

    def test_every_other_clean_result_of_yonk_was_read(self):
        """The files git and Yonk both merge cleanly, to different bytes."""
        want = set()
        for f in glob.glob(os.path.join(self.run_dir, "*.bench.json")):
            if "@" not in os.path.basename(f):
                want |= {(m["commit"], d["path"]) for m in json.loads(read(f))["merges"] for d in m.get("clean_diffs") or []}
        clean = json.loads(read(self.run_dir, "clean-diffs.json"))
        self.assertEqual({(c["merge"], c["path"]) for c in clean}, want)
        self.assertEqual([c for c in clean if c["verdict"] != "right"], [])

    def test_every_check_names_the_bytes_it_read(self):
        for c in self.checks + json.loads(read(self.run_dir, "clean-diffs.json")):
            self.assertRegex(c["result_sha256"], r"^[0-9a-f]{64}$")

    def test_every_bad_or_unsure_result_is_published(self):
        for c in self.checks:
            if c["verdict"] == "right":
                continue
            rows = [l for l in self.doc.split("\n") if l.startswith("|") and c["merge"][:12] in l
                    and f"`{c['path']}`" in l and NAMES[c["tool"]] in l and c["verdict"].replace("_", " ") in l]
            self.assertEqual(len(rows), 1, c)


class LeftOutReposTest(AddedRunChecks, unittest.TestCase):
    SUFFIX, BEAD, LOSSES = "-agent-prs-pairs-5-repos", "yonk-rk03r", "yonk-rk03r"
    REPOS = {"home-assistant/core", "microsoft/vscode", "supabase/supabase"}

    def test_every_left_out_repo_is_run_or_named_as_missing(self):
        with open(self.corpus, "rb") as f:
            ran = {m["repo"].removesuffix(pairs.SUFFIX) for m in tomllib.load(f)["merge"]}
        missing = left_out(read(self.corpus))
        self.assertEqual(ran & missing, set())
        self.assertEqual(ran | missing, FIVE)

    def test_the_rerun_left_out_the_same_five(self):
        self.assertEqual(left_out(read(run_dir("-agent-prs-all"), "corpus.toml")), FIVE)

    def test_litellm_and_grafana_are_kept_out_of_these_totals(self):
        # Each has a run in a directory of its own, checked by the classes below.
        self.assertEqual(left_out(read(self.corpus)), {"BerriAI/litellm", "grafana/grafana"})
        for name in ("BerriAI-litellm*", "grafana-grafana*"):
            self.assertEqual(glob.glob(os.path.join(self.run_dir, name)), [])

    def test_the_repos_added_table_is_the_run(self):
        """Each row is a repo's landed merges and pairs added up, from the bench files."""
        entries, counts = {}, {}
        with open(self.corpus, "rb") as f:
            for m in tomllib.load(f)["merge"]:
                repo = m["repo"].removesuffix(pairs.SUFFIX)
                entries[repo] = entries.get(repo, 0) + 1
        for x in self.files.values():
            if x["git"]:
                row = counts.setdefault(x["repo"].removesuffix(pairs.SUFFIX), [0, 0, 0, 0])
                row[0] += 1
                for i, t in enumerate(pairs.TOOLS, 1):
                    row[i] += t not in x["left"]
        (table,) = re.findall(r"(?ms)^### The repos added\n+(.*?)\n\n", self.doc)
        want = {f"| {r} | {n} | {' | '.join(map(str, counts[r]))} |" for r, n in entries.items()}
        self.assertEqual(set(table.split("\n")[2:]), want)
        # aggregate.py makes the per-repo sums on its own.
        for repo in entries:
            halves = [r for r in self.combined["repos"] if r["name"].removesuffix(pairs.SUFFIX) == repo]
            self.assertEqual(sum(r["git_conflicts"] for r in halves), counts[repo][0], repo)
            self.assertEqual(sum(r["removed"] for r in halves), counts[repo][1], repo)

    def test_each_missing_repo_has_a_reason(self):
        for repo in left_out(read(self.corpus)):
            self.assertRegex(self.doc, rf"(?m)^- {re.escape(repo)}: \w+")

    def test_the_totals_without_and_with_these_repos_are_published(self):
        rerun = run_dir("-agent-prs-all")
        table = pairs.together([rerun, self.run_dir]).split("\n")
        published = {re.sub(r"[*,]", "", l) for l in self.doc.split("\n")}
        for line in table:
            self.assertIn(line, published)
        # The same sums from the combined JSON files, which aggregate.py makes on its own.
        totals = [json.loads(read(d + ".json"))["tools"]["totals"] for d in (rerun, self.run_dir)]
        for line in table[-3:]:
            _, _, tool, conflicts, removed, _, added, *_ = (c.strip() for c in line.split("|"))
            want = [sum(t[tool][k] for t in totals) for k in ("git_conflicts", "conflicts_removed", "conflicts_added")]
            self.assertEqual([int(conflicts), int(removed), int(added)], want, tool)

    def test_a_repo_in_both_runs_is_refused(self):
        with self.assertRaises(SystemExit):
            pairs.together([self.run_dir, self.run_dir])


class GrafanaRunTest(AddedRunChecks, unittest.TestCase):
    """grafana/grafana, in a directory of its own inside the 5-repo run, whose totals stay as published."""

    SUFFIX, BEAD, LOSSES = "-agent-prs-pairs-5-repos/grafana", "yonk-5yb3j", "yonk-5yb3j"
    REPOS = {"grafana/grafana"}

    def test_the_totals_with_the_other_repos_are_published(self):
        published = {re.sub(r"[*,]", "", l) for l in self.doc.split("\n")}
        runs = [run_dir("-agent-prs-all"), run_dir("-agent-prs-pairs-5-repos"), self.run_dir]
        for line in pairs.together(runs).split("\n"):
            self.assertIn(line, published)

    def test_the_build_and_tools_are_those_of_the_5_repo_run(self):
        five = run_dir("-agent-prs-pairs-5-repos")
        self.assertEqual(read(self.run_dir, "tools.json"), read(five, "tools.json"))
        builds = [re.findall(r"\b[0-9a-f]{40}\b", json.loads(read(d + ".json"))["notes"][0]) for d in (five, self.run_dir)]
        self.assertEqual(len(builds[0]), 1)
        self.assertEqual(builds[0], builds[1])

    def test_the_newer_run_agrees_on_grafana(self):
        """The 19-repo run merged the same files on a newer Yonk build; the section compares the two."""
        replay = json.loads(read(run_dir("-agent-prs-19-repos"), "replay.json"))
        newer = {(x["merge"], x["path"]): x for x in replay["files"]
                 if x["repo"].removesuffix(pairs.SUFFIX) == "grafana/grafana"}
        self.assertEqual(set(newer), {k for k, x in self.files.items() if x["git"]})
        old = {t: set(pairs.removals(self.files, t)) for t in pairs.TOOLS}
        new = {t: {k for k, x in newer.items() if t not in x["left"]} for t in pairs.TOOLS}
        for tool in ("weave", "mergiraf"):
            self.assertEqual(new[tool], old[tool], tool)
        self.assertLessEqual(old["yonk"], new["yonk"])
        for c in self.checks:
            got = newer[c["merge"], c["path"]]["sha256"].get(c["tool"])
            self.assertEqual(got, c["result_sha256"], (c["tool"], c["merge"], c["path"]))
        doc = " ".join(self.doc.split())
        self.assertIn(f"Yonk removes {len(new['yonk'])} there, not {len(old['yonk'])}", doc)
        for merge, path in new["yonk"] - old["yonk"]:
            self.assertRegex(doc, rf"`[^`]*{re.escape(os.path.basename(path))}` in `{merge[:12]}`")


class LitellmRunTest(AddedRunChecks, unittest.TestCase):
    """BerriAI/litellm, in a directory of its own inside the 5-repo run, as grafana is."""

    SUFFIX, BEAD, LOSSES = "-agent-prs-pairs-5-repos/litellm", "yonk-l9lm5", "yonk-l9lm5"
    REPOS = {"BerriAI/litellm"}

    def test_every_removal_of_every_tool_was_read_by_hand(self):
        for tool in pairs.TOOLS:
            read_ = {(c["merge"], c["path"]) for c in self.checks if c["tool"] == tool}
            self.assertEqual(read_, set(pairs.removals(self.files, tool)), tool)

    def test_the_bench_ran_alone_with_one_job(self):
        for m in glob.glob(os.path.join(self.run_dir, "*.meta.json")):
            self.assertEqual(json.loads(read(m))["jobs"], 1, m)
        self.assertIn("`--jobs 1`", self.doc)

    def test_the_totals_with_the_other_repos_are_published(self):
        published = {re.sub(r"[*,]", "", l) for l in self.doc.split("\n")}
        five = run_dir("-agent-prs-pairs-5-repos")
        table = pairs.together([run_dir("-agent-prs-all"), five, os.path.join(five, "grafana"), self.run_dir]).split("\n")
        for line in table:
            self.assertIn(line, published)
        # Every repo and every conflicted file of the corpus.
        for line in table[-3:]:
            self.assertEqual([c.strip() for c in line.split("|")][1::2][:2], ["19", "493"])

    def test_the_build_and_tools_are_those_of_the_5_repo_run(self):
        five = run_dir("-agent-prs-pairs-5-repos")
        self.assertEqual(read(self.run_dir, "tools.json"), read(five, "tools.json"))
        builds = [re.findall(r"\b[0-9a-f]{40}\b", json.loads(read(d + ".json"))["notes"][0]) for d in (five, self.run_dir)]
        self.assertEqual(len(builds[0]), 1)
        self.assertEqual(builds[0], builds[1])

    def test_no_section_says_litellm_is_missing(self):
        bench, losses = read(ROOT, "docs", "BENCHMARK.md"), read(ROOT, "docs", "bench", "AGENT_PRS.md")
        (heading,) = [l for l in bench.split("\n") if l.startswith("## ") and self.BEAD in l]
        anchor = "#" + re.sub(r"[^a-z0-9 -]", "", heading[3:].lower()).replace(" ", "-")
        for bead in ("yonk-2f8rn", "yonk-5yb3j", "yonk-rk03r", "yonk-ccmsd.13", "yonk-9pd6z"):
            self.assertIn(anchor, section(bench, f"(bead {bead})"), bead)
        self.assertIn(anchor, losses)
        for text in (bench, losses):
            flat = " ".join(text.split())
            for old in ("litellm is still missing", "its full bench is still missing", "yonk-l9lm5 adds it"):
                self.assertNotIn(old, flat)

    def test_the_newer_run_agrees_on_litellm(self):
        """The 19-repo run merged the same files on a newer Yonk build; the section compares the two."""
        replay = json.loads(read(run_dir("-agent-prs-19-repos"), "replay.json"))
        newer = {(x["merge"], x["path"]): x for x in replay["files"]
                 if x["repo"].removesuffix(pairs.SUFFIX) == "BerriAI/litellm"}
        self.assertEqual(len(newer), 32)
        self.assertEqual(set(newer), {k for k, x in self.files.items() if x["git"]})
        more = {t: {k for k, x in newer.items() if t not in x["left"]} - set(pairs.removals(self.files, t)) for t in pairs.TOOLS}
        self.assertEqual((more["yonk"], more["weave"]), (set(), set()))
        # Mergiraf's 10-second limit stopped it on one large file here.
        ((merge, path),) = more["mergiraf"]
        self.assertIn(f"`{os.path.basename(path)}` in `{merge[:12]}`", " ".join(self.doc.split()))
        for c in self.checks:
            got = newer[c["merge"], c["path"]]["sha256"].get(c["tool"])
            self.assertEqual(got, c["result_sha256"], (c["tool"], c["merge"], c["path"]))


if __name__ == "__main__":
    unittest.main()
