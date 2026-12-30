"""One Yonk commit over the whole agent-PR corpus is what docs/BENCHMARK.md and
docs/COMPARISON.md publish, every file Yonk merges was read, and
bench/conflicts/status.json agrees (bead yonk-2f8rn). The run directory holds
two measurements of that commit: replay.json, every conflicted file of all 19
repos merged again with each tool, and the full bench of the repos in corpus.toml.
The full-bench tables join that with the later full benches of the same binaries
in agent-prs-19-full-{a,b,c,vscode,sentry,litellm}/, and the `yonk check` count adds the run in
agent-prs-19-check-rest/ (bead yonk-dx4j1.5).
Offline: python3 -m unittest discover -s bench/runs"""

import glob
import json
import os
import re
import shutil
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
from test_agent_pairs_run import read, run_dir, section  # noqa: E402
from test_agent_prs_all_run import NAMES, base_name, plain, slug  # noqa: E402

RUN = run_dir("-agent-prs-19-repos")
OLD_RUNS = [run_dir("-agent-prs-all"), run_dir("-agent-prs-pairs-5-repos")]
FIRST_RUN = run_dir("-agent-prs-pairs")
# Every directory with a full bench on the build of RUN.
NEWEST = ("vscode", "sentry", "litellm")  # one repo each
FULL = [RUN] + [os.path.join(HERE, "agent-prs-19-full-" + x) for x in ("a", "b", "c") + NEWEST]
CHECK_REST = os.path.join(HERE, "agent-prs-19-check-rest", "results.json")
# Verdicts on the clean diffs of the later full benches, FULL[1:]. vscode's has its
# own file: the first one is also what the launch posts' test counts.
LATER_CLEAN = [os.path.join(HERE, "agent-prs-19-later-clean-diffs.json"),
               os.path.join(HERE, "agent-prs-19-full-vscode", "clean-diffs.json")]
BEAD = "yonk-2f8rn"
VERDICTS = ("right", "false_clean", "unsure")


def corpus(d):
    with open(os.path.join(d, "corpus.toml"), "rb") as f:
        return tomllib.load(f)["merge"]


def repos_of(entries):
    return {base_name(m["repo"]) for m in entries}


def load_json(*path):
    return json.loads(read(*path))


def combine(run, out):
    """`bench/aggregate.py combine` of a run directory, as JSON in `out`."""
    stdout, sys.stdout = sys.stdout, open(os.devnull, "w")
    try:
        aggregate.main(["combine", os.path.join(run, "corpus.toml"), run, out, out + ".md",
                        "--tools", "git,yonk,weave,mergiraf"])
    finally:
        sys.stdout.close()
        sys.stdout = stdout
    return load_json(out)


def join(runs, into):
    """The full benches of `runs` as one run directory, with RUN's hand checks."""
    with open(os.path.join(into, "corpus.toml"), "w", encoding="utf-8") as f:
        f.write("".join(read(d, "corpus.toml") + "\n" for d in runs))
    for d in runs:
        for name in glob.glob(os.path.join(d, "*.bench.json")) + glob.glob(os.path.join(d, "*.meta.json")):
            to = os.path.join(into, os.path.basename(name))
            if os.path.exists(to):
                raise ValueError(f"{name}: in two runs")
            shutil.copy(name, to)
    for name in ("tools.json", "checks.json"):
        shutil.copy(os.path.join(RUN, name), into)


def replay_files(replay):
    """replay.json in the form of agent_pairs_replay.load_run()."""
    flagged = {tuple(f) for f in replay["yonk_check"]["flagged"]}
    return {(f["merge"], f["path"]): {
        "repo": f["repo"], "git": True, "left": set(f["left"]), "caught": set(), "why": None,
        "flagged": {"yonk"} if (f["merge"], f["path"]) in flagged else set()} for f in replay["files"]}


class NineteenRepos(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.bench = pairs.load_run(RUN)
        cls.entries = corpus(RUN)
        cls.repos = repos_of(cls.entries)
        cls.replay = load_json(RUN, "replay.json")
        cls.files = replay_files(cls.replay)
        cls.checks = load_json(RUN, "checks.json")
        cls.clean = load_json(RUN, "clean-diffs.json")
        cls.rules = load_json(RUN, "rules.json")
        cls.build = load_json(RUN, "build.json")
        t = tempfile.TemporaryDirectory()
        cls.addClassCleanup(t.cleanup)
        cls.joined = t.name
        join(FULL, cls.joined)
        cls.combined = combine(cls.joined, os.path.join(cls.joined, "out.json"))
        cls.full = pairs.load_run(cls.joined)
        cls.full_entries = [m for d in FULL for m in corpus(d)]
        cls.full_repos = repos_of(cls.full_entries)
        cls.doc = section(read(ROOT, "docs", "BENCHMARK.md"), BEAD)
        cls.rows = {plain(l) for l in cls.doc.split("\n") if l.startswith("|")}
        cls.comparison = read(ROOT, "docs", "COMPARISON.md")
        cls.old = {}
        for d in OLD_RUNS:
            cls.old.update(pairs.load_run(d))
        cls.old_repos = set().union(*(repos_of(corpus(d)) for d in OLD_RUNS))
        cls.anchor = "BENCHMARK.md#" + slug(cls.doc.split("\n")[0])

    def numbers(self, tool):
        """(git conflicts, removed, share, read, false clean, unsure) of the replay"""
        git, removed = len(self.files), len(pairs.removals(self.files, tool))
        v = [c["verdict"] for c in self.checks if c["tool"] == tool]
        return git, removed, f"{removed * 1000 // git / 10:g}%", len(v), v.count("false_clean"), v.count("unsure")

    def new_removals(self):
        """What Yonk merges now and left in the old runs, on the repos both have."""
        then = pairs.removals(self.old, "yonk")
        return {k for k, x in pairs.removals(self.files, "yonk").items()
                if base_name(x["repo"]) in self.old_repos and k not in then}

    # The new table is made from the saved JSON.

    def test_aggregate_reproduces_the_committed_json(self):
        with tempfile.TemporaryDirectory() as t:
            got, want = combine(RUN, os.path.join(t, "out.json")), load_json(RUN + ".json")
        for d in (got, want):
            d.pop("generated_at")
            d.pop("notes", None)
        self.assertEqual(got, want)

    def test_the_replay_has_every_conflicted_file_of_the_corpus(self):
        with tempfile.TemporaryDirectory() as t:
            whole = pairs.write_corpus(pairs.CORPUS, os.path.join(t, "corpus.toml"))
        self.assertEqual(len(repos_of(whole)), 19)
        repo = {m["merge"]: m["repo"] for m in whole}
        count = dict.fromkeys(repo, 0)
        for (merge, _), x in self.files.items():
            self.assertEqual(x["repo"], repo[merge])
            count[merge] += 1
        # The corpus records how many files git leaves conflicted in each pair.
        self.assertEqual({m["merge"]: count[m["merge"]] for m in whole if "git_conflicts" in m},
                         {m["merge"]: m["git_conflicts"] for m in whole if "git_conflicts" in m})
        # Both old runs, landed merges included, had the same conflicted files.
        self.assertEqual({k for k, x in self.old.items() if x["git"]},
                         {k for k, x in self.files.items() if base_name(x["repo"]) in self.old_repos})
        for f in self.replay["files"]:
            self.assertEqual(set(f["sha256"]) | set(f["left"]), set(pairs.TOOLS))
            self.assertEqual(set(f["sha256"]) & set(f["left"]), set())

    def test_the_repos_with_no_conflicted_file_are_named(self):
        with_files = {base_name(x["repo"]) for x in self.files.values()}
        with tempfile.TemporaryDirectory() as t:
            whole = repos_of(pairs.write_corpus(pairs.CORPUS, os.path.join(t, "corpus.toml")))
        (empty,) = whole - with_files
        self.assertIn(f"All {len(whole)} repos were replayed, with none left out; the {len(self.files)} files are in "
                      f"{len(with_files)} of them, because git leaves none conflicted in {empty}.",
                      " ".join(self.doc.split()))

    def test_the_replay_agrees_with_the_full_bench(self):
        """Same files left by every tool, on each repo the full bench finished.
        The exceptions are published: Mergiraf's 10-second limit stopped it on
        two big files in the bench, and it merges both when given longer."""
        git = {k: x for k, x in self.full.items() if x["git"]}
        self.assertTrue(git)
        differ = {k: x["left"] ^ self.files[k]["left"] for k, x in git.items() if x["left"] != self.files[k]["left"]}
        slow = {tuple(k) for k in self.replay["mergiraf_time_limit"]}
        # agent-prs-19-full-litellm/README.md: run alone, it merged in about 11 seconds.
        slow.add(("7e1f17b503188867968091a1a1d605a88b4f1b9a", "litellm/proxy/_lazy_openapi_snapshot.json"))
        self.assertEqual(differ, dict.fromkeys(slow, {"mergiraf"}))
        for merge, path in slow:
            self.assertIn(f"`{merge[:12]}`", self.doc)
            self.assertIn(f"`{path}`", self.doc)
        flat = " ".join(self.doc.split())
        self.assertIn("**Mergiraf's number in this table is two too low", flat)
        self.assertEqual(len(slow), 2)

    def test_every_repo_was_benched_whole(self):
        with tempfile.TemporaryDirectory() as t:
            whole = pairs.write_corpus(pairs.CORPUS, os.path.join(t, "corpus.toml"))
        self.assertEqual(self.full_repos, repos_of(whole))
        self.assertNotIn("Not in the full bench", self.doc)
        self.assertIn("Nothing is left out of the full bench", self.doc)
        key = lambda m: (m["repo"], m["merge"])
        self.assertEqual(sorted(self.full_entries, key=key),
                         sorted((m for m in whole if base_name(m["repo"]) in self.full_repos), key=key))
        for run in FULL:
            entries = corpus(run)
            for repo in {m["repo"] for m in entries}:
                want = {m["merge"] for m in entries if m["repo"] == repo}
                for sfx in ("", "@weave", "@mergiraf"):
                    name = os.path.join(run, pairs.slug(repo) + sfx)
                    self.assertEqual(load_json(name + ".meta.json")["status"], "ok", name)
                    d = load_json(name + ".bench.json")
                    self.assertEqual({m["commit"] for m in d["merges"]}, want, name)
                    self.assertEqual(d["summary"]["skipped"], 0, name)
                    if repo.endswith(pairs.SUFFIX):
                        self.assertNotIn("human", d, name)

    def test_one_build_made_the_whole_table(self):
        commit = self.build["yonk"]["commit"]
        self.assertRegex(commit, r"^[0-9a-f]{40}$")
        self.assertRegex(self.build["yonk"]["sha256"], r"^[0-9a-f]{64}$")
        self.assertIn(commit, self.doc)
        for run in FULL[1:]:
            self.assertEqual(load_json(run, "build.json")["yonk"]["sha256"], self.build["yonk"]["sha256"], run)
        self.assertIn("0.7.1", self.build["weave"])
        self.assertIn("0.20.0", self.build["mergiraf"])

    def test_the_totals_are_the_replay(self):
        for tool, name in NAMES.items():
            git, removed, share, n, bad, unsure = self.numbers(tool)
            self.assertIn(f"| Tool | Removed | Of {git} |", self.doc)
            self.assertIn(f"| {name} | {removed} | {share} | {n} | {bad} | {unsure} |", self.rows)

    def test_old_against_new_on_the_same_repos(self):
        now = {k: x for k, x in self.files.items() if base_name(x["repo"]) in self.old_repos}
        self.assertRegex(self.doc, rf"\b{len(self.old_repos)} repos\b[^.]*\b{len(now)} files")
        for tool, name in NAMES.items():
            self.assertIn(f"| {name} | {len(pairs.removals(self.old, tool))} | {len(pairs.removals(now, tool))} |", self.rows)

    def test_the_full_bench_table_is_the_run(self):
        flat = " ".join(self.doc.split())
        totals = self.combined["totals"]
        self.assertIn(f"It finished {len(self.full_repos)} repos ({totals['merges']:,} entries, "
                      f"{totals['skipped']} skipped)", flat)
        self.assertIn(f"The full bench ran on {len(self.full_repos)} repos", flat)
        for repo in self.full_repos:
            self.assertIn(repo, flat)
        rows = pairs.tool_rows(self.full)["all"]
        for tool, name in NAMES.items():
            t = self.combined["tools"]["totals"][tool]
            git, removed, added, caught, flagged = rows[tool]
            self.assertEqual((git, removed, added), (t["git_conflicts"], t["conflicts_removed"], t["conflicts_added"]))
            self.assertIn(f"| {name} | {git} | {removed} | {added} | {caught} | {flagged} | {t['driver_errors']} |", self.rows)

    def test_the_split_and_loss_tables_are_the_full_bench(self):
        split, _, losses = pairs.report(self.joined).split("\n\n")
        for table in (split, losses):
            self.assertIn(f"\n{table}\n\n", self.doc)

    def test_what_the_full_bench_adds_and_catches_is_counted(self):
        flat = " ".join(self.doc.split())
        new = {k: x for k, x in self.full.items() if k not in self.bench}
        added = sum(not x["git"] and "yonk" in x["left"] - x["caught"] for x in new.values())
        caught = sum("yonk" in x["caught"] for x in new.values())
        later = len(self.full_repos - repos_of(corpus(RUN)))
        self.assertIn(f"In the {later} repos run later, Yonk adds {added} conflicts over git and catches {caught} breaks",
                      flat)
        self.assertIn(f"Of the {added} added conflicts", flat)

    def test_the_newest_runs_added_conflicts_and_breaks_are_read(self):
        """vscode, sentry and litellm: every file a tool conflicts and git does
        not is in that run's README, and the counts published are the JSON's."""
        words = {1: "one", 2: "two", 3: "three", 6: "six"}
        flat = " ".join(self.doc.split())
        added = {t: {} for t in pairs.TOOLS}
        for name in NEWEST:
            run = os.path.join(HERE, "agent-prs-19-full-" + name)
            readme = read(run, "README.md")
            files = {k: x for k, x in self.full.items() if base_name(x["repo"]) in repos_of(corpus(run))}
            self.assertEqual(sum("yonk" in x["caught"] for x in files.values()), 0, name)
            for t in pairs.TOOLS:
                added[t][name] = [k for k, x in files.items() if not x["git"] and t in x["left"] - x["caught"]]
                for merge, path in added[t][name]:
                    (row,) = [l for l in readme.split("\n") if l.startswith("|") and merge[:12] in l
                              and os.path.basename(path) in l]
                    self.assertIn(NAMES[t].split()[0], row)
        total = {t: sum(map(len, added[t].values())) for t in pairs.TOOLS}
        self.assertEqual(added["yonk"]["sentry"], [])
        for merge, _ in added["yonk"]["vscode"] + added["yonk"]["litellm"]:
            self.assertIn(f"`{merge[:12]}`", flat)
        self.assertIn("Four are in litellm, all false conflicts", flat)
        self.assertEqual((len(added["yonk"]["vscode"]), len(added["yonk"]["litellm"])), (1, 4))
        w = added["weave"]
        self.assertIn(f"weave has {total['weave']}: {words[len(w['vscode'])]} in vscode, {words[len(w['sentry'])]} in "
                      f"sentry and {words[len(w['litellm'])]} in litellm. Mergiraf has {total['mergiraf']}, one in each.",
                      flat)
        self.assertEqual({n: len(v) for n, v in added["mergiraf"].items()}, dict.fromkeys(NEWEST, 1))

    def test_what_check_flags_in_the_full_bench_was_read(self):
        grafana = os.path.join(run_dir("-agent-prs-pairs-5-repos"), "grafana", "checks.json")
        seen = {(c["tool"], c["merge"], c["path"]) for c in self.checks + load_json(grafana)}
        verdict = {(c["tool"], c["merge"], c["path"]): c["verdict"]
                   for c in load_json(grafana) + self.checks}
        got = {t: [] for t in pairs.TOOLS}
        for key, x in self.full.items():
            for t in x["flagged"] - x["left"]:
                self.assertIn((t, *key), seen)
                got[t].append(verdict[t, key[0], key[1]])
        total = sum(map(len, got.values()))
        right = [t for t, v in got.items() for x in v if x == "right"]
        self.assertEqual(right, ["weave"])
        self.assertEqual({x for v in got.values() for x in v}, {"right", "false_clean"})
        self.assertIn(f"The {len(got['mergiraf'])} results of Mergiraf, {len(got['weave'])} of weave and "
                      f"{len(got['yonk'])} of Yonk that `yonk check` flags were all read: one of weave's is right, "
                      f"and the other {total - len(right)} are false clean merges.", " ".join(self.doc.split()))

    def test_the_later_runs_clean_diffs_were_read(self):
        have = set()
        for run in FULL[1:]:
            for f in glob.glob(os.path.join(run, "*.bench.json")):
                if "@" not in os.path.basename(f):
                    have |= {(m["commit"], d["path"]) for m in load_json(f)["merges"]
                             for d in m.get("clean_diffs") or []}
        read_ = [c for f in LATER_CLEAN for c in load_json(f)]
        self.assertEqual({(c["merge"], c["path"]) for c in read_}, have)
        flat = " ".join(self.doc.split())
        self.assertIn(f"git and Yonk merge {len(have)} files cleanly, to different bytes", flat)
        for c in read_:
            self.assertEqual(c["verdict"], "right", c)  # any other has to be published as a wrong merge
            self.assertTrue(c["reason"])
            self.assertRegex(c["result_sha256"], r"^[0-9a-f]{64}$")
            self.assertIn(f"`{os.path.basename(c['path'])}` in `{c['merge'][:12]}`", flat)

    def test_the_yonk_check_bullet_is_the_two_runs(self):
        rest = load_json(CHECK_REST)
        solved = {f["merge"] for f in self.replay["files"] if "yonk" not in f["left"]}
        ran = set(self.replay["yonk_check"]["ran"])
        done = [m for m in rest["merges"] if m["status"] == "checked"]
        self.assertEqual({m["merge"] for m in rest["merges"]}, solved - ran)
        found = [f for m in done for f in m["findings"]]
        real = [f for f in found if f["verdict"] == "real"]
        wrong = [f for f in real if f["wrong_merge"]]
        edited = [f for f in real if f["kind"] == "both-edited" and not f["wrong_merge"]]
        (bullet,) = [b for b in re.split(r"\n(?=- )|\n\s*\n", self.doc) if b.startswith("- **`yonk check`**")]
        flat = " ".join(bullet.split())
        for text in (f"ran on {len(ran) + len(done)} of the {len(solved)} merges",
                     f"The last {len(done)} were run later", f"`{rest['yonk_commit'][:8]}`",
                     f"{len(found)} findings", f"{len(real)} are true", f"{len(found) - len(real)} are false alarms",
                     f"{len(edited)} of the true ones", f"{len(wrong)} point at a wrong clean merge"):
            self.assertIn(text, flat)
        for m in rest["merges"]:
            if m["status"] != "checked" or any(f["wrong_merge"] for f in m["findings"]):
                self.assertIn(f"`{m['merge'][:12]}`", flat)

    # Every file Yonk merges was read.

    def test_every_newly_clean_file_was_checked(self):
        by_key = {(c["merge"], c["path"]): c for c in self.checks if c["tool"] == "yonk"}
        new = self.new_removals()
        self.assertTrue(new)
        self.assertEqual({k for k, c in by_key.items() if c.get("new")}, new)
        for k in new:
            self.assertIn(by_key[k]["verdict"], VERDICTS)
            self.assertNotIn("reused_from_sha256", by_key[k])
            self.assertIn("flagged", by_key[k], "yonk check has to run on it")

    def test_every_yonk_result_and_the_rivals_sample_were_read(self):
        got = {t: set() for t in pairs.TOOLS}
        checked = set(self.replay["yonk_check"]["ran"])
        sha = {(f["merge"], f["path"]): f["sha256"] for f in self.replay["files"]}
        for c in self.checks:
            key = c["merge"], c["path"]
            removed = pairs.removals(self.files, c["tool"])
            self.assertIn(key, removed)
            self.assertNotIn(key, got[c["tool"]])
            got[c["tool"]].add(key)
            self.assertEqual(c["result_sha256"], sha[key][c["tool"]], key)
            if c["tool"] == "yonk":  # a flag only where `yonk check` ran on this build
                self.assertEqual("flagged" in c, key[0] in checked, key)
                self.assertEqual(c.get("flagged", False), "yonk" in removed[key]["flagged"], key)
        self.assertEqual(got["yonk"], set(pairs.removals(self.files, "yonk")))
        for t in ("weave", "mergiraf"):
            self.assertLessEqual(set(pairs.sample(self.files, t)), got[t], t)
        # What `yonk check` flags in a rival's result, where the full bench ran.
        for (merge, path), x in self.bench.items():
            for t in x["flagged"] - x["left"]:
                self.assertIn((merge, path), got[t])
        want = set()
        for f in glob.glob(os.path.join(RUN, "*.bench.json")):
            if "@" not in os.path.basename(f):
                want |= {(m["commit"], d["path"]) for m in load_json(f)["merges"] for d in m.get("clean_diffs") or []}
        self.assertEqual({(c["merge"], c["path"]) for c in self.clean}, want)
        for c in self.checks + self.clean:
            self.assertIn(c["verdict"], VERDICTS)
            self.assertTrue(c["reason"])
            self.assertRegex(c["result_sha256"], r"^[0-9a-f]{64}$")

    def test_a_reused_verdict_is_an_old_one_on_the_same_bytes(self):
        old = {}
        for d in OLD_RUNS + [FIRST_RUN]:
            for c in load_json(d, "checks.json"):
                old.setdefault((c["tool"], c["merge"], c["path"], c.get("result_sha256")), c["verdict"])
        for c in self.checks:
            if "reused_from_sha256" in c:
                self.assertEqual(c["reused_from_sha256"], c["result_sha256"])
                self.assertEqual(c["verdict"], old[c["tool"], c["merge"], c["path"], c["result_sha256"]])

    def test_every_bad_or_unsure_result_is_published(self):
        for c in self.checks + self.clean:
            if c["verdict"] == "right":
                continue
            row = [l for l in self.doc.split("\n") if l.startswith("|") and c["merge"][:12] in l
                   and f"`{c['path']}`" in l and NAMES[c["tool"]] in l and c["verdict"].replace("_", " ") in l]
            self.assertEqual(len(row), 1, c)

    # Which rule each gain comes from.

    def test_each_gain_has_its_rule(self):
        gains = {(g["merge"], g["path"]): g for g in self.rules["gains"]}
        self.assertEqual(set(gains), self.new_removals())
        rules = self.rules["rules"]
        count = dict.fromkeys(rules, 0)
        for g in gains.values():
            count[g["rule"]] += 1
        for key, n in count.items():
            self.assertIn(plain(f"| {rules[key]['title']} | {rules[key]['commit'] or '-'} | {n} |"), self.rows)
        now = pairs.removals(self.files, "yonk")
        lost = {k for k, x in pairs.removals(self.old, "yonk").items() if k not in now}
        self.assertEqual({(g["merge"], g["path"]) for g in self.rules["lost"]}, lost)

    def test_the_317_set(self):
        """The pair files git left conflicted in the first run, on the repos of this one."""
        s = self.rules["pairs_317"]
        first = {k for k, x in pairs.load_run(FIRST_RUN).items() if x["git"] and x["repo"].endswith(pairs.SUFFIX)}
        self.assertEqual(len(first), 317)
        self.assertEqual(s["files"], len(first))
        self.assertEqual(s["builds"][-1]["commit"], self.build["yonk"]["commit"])
        self.assertEqual(s["builds"][-1]["removed"], len(first & set(pairs.removals(self.files, "yonk"))))
        for b in s["builds"]:
            self.assertIn(f"| `{b['commit'][:8]}` | {b['what']} | {b['removed']} |", self.rows)

    # The conflict list agrees with the run.

    def test_status_agrees_with_the_run(self):
        status = load_json(ROOT, "bench", "conflicts", "status.json")
        yonk = self.build["yonk"]
        # same_source: commits whose crates/ and Cargo files are those of the build.
        if status["yonk"]["commit"] not in [yonk["commit"], *yonk["same_source"]]:
            self.skipTest("status.json was saved by a newer yonk")
        verdict = {(c["merge"], c["path"]): c["verdict"] for c in self.checks if c["tool"] == "yonk"}
        for f in status["files"]:
            key = f["merge"], f["path"]
            state = f["orders"]["ours<-theirs"]
            if state == "conflict":
                self.assertIn("yonk", self.files[key]["left"], key)
            else:
                want = {"right": "right", "right (same tokens)": "right", "wrong": "false_clean"}[state]
                self.assertEqual(verdict.get(key), want, key)

    # The comparison page. Its replayed numbers are a newer run's:
    # test_agent_conflicts_19_run.py. The full bench it quotes is still this one.

    def test_comparison_full_bench_is_the_run(self):
        def bullet(title, start):
            (b,) = [b for b in re.split(r"\n(?=- )|\n\s*\n", section(self.comparison, title)) if b.startswith(start)]
            return re.sub(r"\s+", " ", b)

        added = {t: r[2] for t, r in pairs.tool_rows(self.old)["all"].items()}
        self.assertIn(f"The older runs of {len(self.old_repos)} repos had Yonk add {added['yonk']}, "
                      f"weave {added['weave']} and Mergiraf {added['mergiraf']}",
                      bullet("Benchmark", "- **Agent PRs, the full bench**"))
        # The full bench: all four sets of runs, not only the first one's corpus.
        gaps = bullet("Benchmark", "- **Agent PRs, the full bench**")
        with tempfile.TemporaryDirectory() as t:
            whole = repos_of(pairs.write_corpus(pairs.CORPUS, os.path.join(t, "corpus.toml")))
        self.assertIn(f"covers {len(self.full_repos)} of the corpus's {len(whole)} repos", gaps)
        self.assertNotIn("missing", gaps)
        t = self.combined["totals"]
        self.assertIn(f"({t['merges']:,} merges and pairs, {'none' if not t['skipped'] else t['skipped']} skipped)", gaps)
        self.assertIn(f"Yonk catches {t['caught_breaks']} breaks that git merges clean", gaps)
        full = {t: r[2] for t, r in pairs.tool_rows(self.full)["all"].items()}
        self.assertIn(f"On the {len(self.full_repos)}, Yonk adds {full['yonk']} conflicts over git, "
                      f"weave {full['weave']} and Mergiraf {full['mergiraf']}", gaps)
        for c in self.checks:
            if c["tool"] == "yonk" and c["verdict"] == "false_clean":
                for title in ("Benchmark", "Which one should I use?"):
                    self.assertIn(c["merge"][:12], section(self.comparison, title))


if __name__ == "__main__":
    unittest.main()
