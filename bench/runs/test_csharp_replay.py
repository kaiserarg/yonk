"""Tests for the *-csharp-replay/ runs: the script's rules, and the saved
results against bench/csharp.toml and each other."""

import collections
import csv
import importlib.util
import os
import tomllib
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
RUN = os.path.join(HERE, "20261231T030000Z-csharp-replay")
AGAIN = os.path.join(HERE, "20270101T021500Z-csharp-replay")
THIRD = os.path.join(HERE, "20270101T095000Z-csharp-replay")
FOURTH = os.path.join(HERE, "20270102T013500Z-csharp-replay")
FIFTH = os.path.join(HERE, "20270102T073500Z-csharp-replay")
spec = importlib.util.spec_from_file_location("csharp_replay", os.path.join(RUN, "replay.py"))
replay = importlib.util.module_from_spec(spec)
spec.loader.exec_module(replay)


def table(name, run=RUN):
    with open(os.path.join(run, name), encoding="utf-8", newline="") as f:
        return list(csv.DictReader(f, delimiter="\t", quoting=csv.QUOTE_NONE))


class Rules(unittest.TestCase):
    def test_both_changed(self):
        z = replay.ZERO
        cases = [
            ("both edit", ("o", "a"), ("o", "b"), [("f", "o", "a", "b")]),
            ("add/add", (z, "a"), (z, "b"), [("f", z, "a", "b")]),
            ("same text", ("o", "a"), ("o", "a"), []),
            ("ours deletes", ("o", z), ("o", "b"), []),
            ("theirs deletes", ("o", "a"), ("o", z), []),
        ]
        for name, ours, theirs, want in cases:
            with self.subTest(name):
                self.assertEqual(replay.both_changed({"f": ours}, {"f": theirs}), want)
        self.assertEqual(replay.both_changed({"f": ("o", "a")}, {"g": ("o", "a")}), [])

    def test_kind(self):
        for args, want in [((True, False, False), "removed"), ((False, True, False), "added"),
                           ((True, True, False), "both"), ((False, False, True), "same"),
                           ((False, False, False), "clean-diff")]:
            self.assertEqual(replay.kind(*args), want)


class Saved(unittest.TestCase):
    run_dir = RUN
    verdicts = {"right", "wrong"}

    def setUp(self):
        with open(os.path.join(HERE, "..", "csharp.toml"), "rb") as f:
            self.merges = tomllib.load(f)["merge"]
        self.files = table("files.tsv", self.run_dir)

    def test_every_listed_merge_was_replayed(self):
        listed = {(m["repo"], m["merge"][:12]) for m in self.merges}
        self.assertEqual(len(listed), len(self.merges))
        self.assertEqual({(f["repo"], f["merge"]) for f in self.files}, listed)
        self.assertEqual(len({r for r, _ in listed}), 5)

    def test_kinds_follow_from_the_verdicts(self):
        for f in self.files:
            same = f["kind"] == "same"
            self.assertEqual(replay.kind(f["git"] == "1", f["yonk"] == "1", same), f["kind"], f)

    def test_every_file_to_read_was_read(self):
        key = lambda r: (r["repo"], r["merge"], r["path"], r["kind"])
        want = {key(f) for f in self.files if f["kind"] in ("removed", "clean-diff")}
        read = table("read.tsv", self.run_dir)
        self.assertEqual({key(r) for r in read}, want)
        self.assertEqual(len(read), len(want))
        self.assertEqual({r["verdict"] for r in read}, self.verdicts)
        for r in read:
            if r["verdict"] == "wrong":
                self.assertTrue(r["note"], r)

    def test_the_readme_has_the_counts(self):
        with open(os.path.join(RUN, "README.md"), encoding="utf-8") as f:
            text = f.read()
        kinds = collections.Counter(f["kind"] for f in self.files)
        verdicts = collections.Counter(r["verdict"] for r in table("read.tsv", self.run_dir))
        for label, n in [("Merges", len(self.merges)), ("Files both sides changed", len(self.files)),
                         ("Conflicts with git", kinds["removed"] + kinds["both"]),
                         ("of which Yonk merges clean", kinds["removed"]),
                         ("Clean with both, other text", kinds["clean-diff"]),
                         ("Yonk conflicts, git doesn't", kinds["added"]),
                         ("Read by hand", sum(verdicts.values())), ("of which wrong", verdicts["wrong"])]:
            self.assertIn(f"| {label} | {n} |", text)


class SavedAgain(Saved):
    run_dir = AGAIN
    before = RUN
    row = r"(?m)^\| {} \| \d+ \| {} \|$"

    def test_the_readme_has_the_counts(self):
        with open(os.path.join(self.run_dir, "README.md"), encoding="utf-8") as f:
            text = f.read()
        kinds = collections.Counter(f["kind"] for f in self.files)
        verdicts = collections.Counter(r["verdict"] for r in table("read.tsv", self.run_dir))
        for label, n in [("Merges", len(self.merges)), ("Files both sides changed", len(self.files)),
                         ("Conflicts with git", kinds["removed"] + kinds["both"]),
                         ("of which Yonk merges clean", kinds["removed"]),
                         ("Clean with both, other text", kinds["clean-diff"]),
                         ("Yonk conflicts, git doesn't", kinds["added"]),
                         ("Clean merges with a verdict", sum(verdicts.values())), ("of which wrong", verdicts["wrong"])]:
            self.assertRegex(text, self.row.format(label, n))

    def test_every_changed_result_was_read(self):
        key = lambda r: (r["repo"], r["merge"], r["path"])
        result = lambda r: (r["kind"], r["yonk"], r["yonk_as_committed"])
        before = {key(r): r for r in table("files.tsv", self.before)}
        want = {(*key(r), before[key(r)]["kind"], r["kind"]) for r in self.files if result(r) != result(before[key(r)])}
        changed = table("changed.tsv", self.run_dir)
        self.assertEqual({(*key(r), r["was"], r["now"]) for r in changed}, want)
        self.assertEqual(len(changed), len(want))
        for r in changed:
            self.assertTrue(r["verdict"] and r["note"], r)


class SavedThird(SavedAgain):
    run_dir = THIRD
    before = AGAIN
    row = r"(?m)^\| {} \| \d+ \| \d+ \| {} \|$"


class SavedFourth(SavedAgain):
    run_dir = FOURTH
    before = THIRD
    row = r"(?m)^\| {} \| \d+ \| \d+ \| \d+ \| {} \|$"


class SavedFifth(SavedAgain):
    """The run that C# ships on: also real merges, with Yonk as git's driver."""

    run_dir = FIFTH
    before = FOURTH
    row = r"(?m)^\| {} \| \d+ \| \d+ \| \d+ \| \d+ \| {} \|$"

    def setUp(self):
        super().setUp()
        self.key = lambda r: (r["repo"], r["merge"], r["path"])
        self.driver = {self.key(r): r for r in table("driver.tsv", FIFTH)}

    def test_git_merged_every_file_with_yonk(self):
        self.assertEqual(self.driver.keys(), {self.key(f) for f in self.files})
        for r in self.driver.values():
            self.assertEqual(r["text_as_alone"], "1" if r["conflict"] == "0" else "", r)

    def test_no_clean_merge_of_git_with_yonk_is_wrong(self):
        for r in table("read.tsv", FIFTH):
            if r["verdict"] == "wrong":
                self.assertEqual(self.driver[self.key(r)]["conflict"], "1", r)

    def test_the_readme_has_the_counts_of_the_real_merges(self):
        count = collections.Counter((f["git"], self.driver[self.key(f)]["conflict"]) for f in self.files)
        with open(os.path.join(FIFTH, "README.md"), encoding="utf-8") as f:
            text = f.read()
        for label, n in [("Git conflicts, Yonk merges clean", count["1", "0"]), ("Both conflict", count["1", "1"]),
                         ("Git merges clean, Yonk conflicts", count["0", "1"]), ("Both merge clean", count["0", "0"])]:
            self.assertIn(f"| {label} | {n} |", text)


if __name__ == "__main__":
    unittest.main()
