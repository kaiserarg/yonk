//! `yonk resolve <path>` with no fix (bead yonk-cw5k9.17): when one branch's
//! own commits once held the other side's exact file and then changed it, that
//! branch's file is kept. Each merge here is a real `git merge` with the Yonk
//! driver, and every case that must stay a conflict has a test: the file, the
//! index and the packets are then exactly as the merge left them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn show(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

impl Repo {
    /// A repository with the Yonk driver on, and `files` in its first commit.
    fn new(name: &str, files: &[(&str, &str)]) -> Repo {
        let dir = std::env::temp_dir().join(format!("yonk-later-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        let bin = env!("CARGO_BIN_EXE_yonk");
        r.git(&[
            "config",
            "merge.yonk.driver",
            &format!("'{bin}' merge --marker-size %L %O %A %B %P"),
        ]);
        r.write(
            ".gitattributes",
            "*.py merge=yonk\n*.ts merge=yonk\n*.tsx merge=yonk\n*.go merge=yonk\n*.md merge=yonk\n",
        );
        r.commit(files);
        r
    }

    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.0)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG_COUNT")
            .env("GIT_CONFIG_GLOBAL", self.0.join(".no-global-config"))
            .env("GIT_CEILING_DIRECTORIES", self.0.parent().unwrap())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid");
        c
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.cmd("git").args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", show(&out));
        String::from_utf8(out.stdout).unwrap()
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .output()
            .unwrap()
    }

    fn write(&self, name: &str, text: &str) {
        let p = self.0.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap()
    }

    /// Commits `files` on the current branch; its id. The message names the
    /// branch: the same work on two branches is then never one commit.
    fn commit(&self, files: &[(&str, &str)]) -> String {
        for (name, text) in files {
            self.write(name, text);
        }
        self.git(&["add", "-A"]);
        let msg = format!("work on {}", self.git(&["branch", "--show-current"]));
        self.git(&["commit", "-q", "--allow-empty", "-m", &msg]);
        self.git(&["rev-parse", "HEAD"]).trim().to_owned()
    }

    /// Starts `branch` at main's first commit and checks it out.
    fn branch(&self, branch: &str) {
        self.git(&["checkout", "-q", "-B", branch, "base"]);
    }

    /// Merges `theirs` into `ours`, which has to conflict.
    fn merge(&self, ours: &str, theirs: &str) {
        self.git(&["checkout", "-q", ours]);
        let out = self
            .cmd("git")
            .args(["merge", "-q", "--no-edit", theirs])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "conflicts: {}", show(&out));
    }

    fn abort(&self) {
        self.git(&["merge", "--abort"]);
        self.git(&["reset", "-q", "--hard"]);
    }

    /// The index and every file outside git's own directory, plus the packets.
    fn state(&self) -> (String, BTreeMap<PathBuf, Vec<u8>>) {
        let mut files = BTreeMap::new();
        let mut dirs = vec![self.0.clone(), self.0.join(".git/yonk/conflicts")];
        while let Some(dir) = dirs.pop() {
            for e in std::fs::read_dir(dir).into_iter().flatten() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    if !p.ends_with(".git") {
                        dirs.push(p);
                    }
                } else {
                    let body = std::fs::read(&p).unwrap();
                    files.insert(p, body);
                }
            }
        }
        (self.git(&["ls-files", "-s"]), files)
    }

    /// `yonk resolve <path>` refuses for a reason that has `why` in it, and
    /// changes nothing.
    fn stays(&self, path: &str, why: &str) {
        let before = self.state();
        let out = self.yonk(&["resolve", path]);
        assert!(!out.status.success(), "{path}: {}", show(&out));
        let said = show(&out);
        assert!(said.contains(why), "{path}: want {why:?} in {said}");
        assert!(said.contains("name the entity"), "{said}");
        assert!(before == self.state(), "{path}: something was written");
    }

    /// `yonk resolve <path>` keeps `kept`, whose commit `held_at` held the
    /// other side's file: the file is `text`, staged, and its packet gone.
    fn keeps(&self, path: &str, kept: &str, held_at: &str, guard: &str, text: &str) {
        let before = self.read(path);
        assert!(before.contains("<<<<<<<"), "{path} is in conflict");
        let out = self.yonk(&["resolve", path]);
        assert!(out.status.success(), "{path}: {}", show(&out));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["path"], path);
        assert_eq!(v["status"], "resolved");
        assert_eq!(v["kept"], kept);
        assert_eq!(v["held_at"], held_at);
        assert_eq!(v["guard"], guard);
        assert_eq!(v["clean"], true);
        assert_eq!(v["staged"], true);
        assert_eq!(v["remaining"], serde_json::json!([]));
        let reason = v["reason"].as_str().unwrap();
        assert!(reason.starts_with(&format!("kept {kept}")), "{reason}");
        assert!(reason.contains(&held_at[..12]), "{reason}");
        assert_eq!(self.read(path), text);
        assert_eq!(self.git(&["show", &format!(":0:{path}")]), text);
        assert!(!self.packet(path).exists(), "the packet is gone");
    }

    fn packet(&self, path: &str) -> PathBuf {
        self.0.join(format!(".git/yonk/conflicts/{path}.json"))
    }
}

/// `early` holds the first version of `files`; `late` starts from the same
/// versions in its own commit, then changes them. Returns that commit.
fn stacked(r: &Repo, early: &[(&str, &str)], late: &[(&str, &str)]) -> String {
    r.git(&["tag", "-f", "base"]);
    r.branch("early");
    r.commit(early);
    r.branch("late");
    let held = r.commit(early);
    r.commit(late);
    held
}

/// Both side orders of merging `early` and `late`: which side is later.
const ORDERS: [(&str, &str, &str); 2] = [("late", "early", "ours"), ("early", "late", "theirs")];

const AREA: &str = "def area(w, h):\n    return w * h\n";
const AREA2: &str =
    "def area(w, h):\n    if w < 0:\n        raise ValueError(w)\n    return w * h * 1.0\n";

/// Checks that `path` stays a conflict in both side orders.
fn stays_both_ways(r: &Repo, path: &str, why: &str) {
    for (ours, theirs, _) in ORDERS {
        r.merge(ours, theirs);
        r.stays(path, why);
        r.abort();
    }
}

#[test]
fn a_new_file_keeps_the_later_side() {
    let r = Repo::new("new", &[("README.md", "# shapes\n")]);
    let held = stacked(&r, &[("src/geo.py", AREA)], &[("src/geo.py", AREA2)]);
    for (ours, theirs, kept) in ORDERS {
        r.merge(ours, theirs);
        assert!(r.packet("src/geo.py").exists(), "the driver ran");
        r.keeps("src/geo.py", kept, &held, "new-file", AREA2);
        r.abort();
    }
}

/// The other conflicts of the merge say nothing about a file that is new.
#[test]
fn a_new_file_is_settled_next_to_a_conflict_that_stays() {
    let r = Repo::new("beside", &[("app.py", "LIMIT = 1\n")]);
    let held = stacked(
        &r,
        &[("geo.py", AREA), ("app.py", "LIMIT = 2\n")],
        &[("geo.py", AREA2), ("app.py", "LIMIT = 4\n")],
    );
    // `late` never held the version of app.py that `early` ends with.
    r.git(&["checkout", "-q", "early"]);
    r.commit(&[("app.py", "LIMIT = 3\n")]);
    for (ours, theirs, kept) in ORDERS {
        r.merge(ours, theirs);
        r.stays("app.py", "neither side's own commits");
        r.keeps("geo.py", kept, &held, "new-file", AREA2);
        r.stays("app.py", "neither side's own commits");
        r.abort();
    }
}

#[test]
fn files_of_the_base_that_all_match_keep_the_later_side() {
    let ts = |body: &str| format!("export function total(xs: number[]) {{\n  {body}\n}}\n");
    let (b, e, l) = (
        ts("return 0;"),
        ts("return xs.length;"),
        ts("return xs.reduce((a, x) => a + x, 0);"),
    );
    let r = Repo::new("all", &[("a.py", "RATE = 1\n"), ("b.ts", &b)]);
    let held = stacked(
        &r,
        &[("a.py", "RATE = 2\n"), ("b.ts", &e)],
        &[("a.py", "RATE = 25\n"), ("b.ts", &l)],
    );
    for (ours, theirs, kept) in ORDERS {
        r.merge(ours, theirs);
        // The first answer does not change the second.
        r.keeps("a.py", kept, &held, "all-conflicts", "RATE = 25\n");
        r.keeps("b.ts", kept, &held, "all-conflicts", &l);
        r.abort();
    }
}

#[test]
fn lines_the_later_side_deleted_on_purpose_stay_deleted() {
    let early = "export default {\n  poweredBy: false,\n  experimental: {\n    router: true,\n    trace: true,\n  },\n};\n";
    let late = "export default {\n  poweredBy: true,\n};\n";
    let r = Repo::new("deleted", &[("README.md", "# app\n")]);
    let held = stacked(
        &r,
        &[("site.config.ts", early)],
        &[("site.config.ts", late)],
    );
    for (ours, theirs, kept) in ORDERS {
        r.merge(ours, theirs);
        r.keeps("site.config.ts", kept, &held, "new-file", late);
        r.abort();
    }
}

#[test]
fn a_file_without_a_packet_and_with_a_glob_in_its_name_is_settled() {
    let (e, l) = ("steps:\n  - build\n", "steps:\n  - build --all\n  - test\n");
    let r = Repo::new("glob", &[("README.md", "# ci\n")]);
    let held = stacked(
        &r,
        &[("ci/[id].yml", e), ("ci/i.yml", e)],
        &[("ci/[id].yml", l), ("ci/i.yml", l)],
    );
    for (ours, theirs, kept) in ORDERS {
        r.merge(ours, theirs);
        assert!(!r.packet("ci/[id].yml").exists());
        r.keeps("ci/[id].yml", kept, &held, "new-file", l);
        let left = r.git(&["ls-files", "-u", "--", "ci/i.yml"]);
        assert!(!left.is_empty(), "the file the glob matches is left alone");
        assert!(r.read("ci/i.yml").contains("<<<<<<<"));
        r.abort();
    }
}

#[test]
fn a_path_is_relative_to_the_current_directory() {
    let r = Repo::new("cwd", &[("README.md", "# shapes\n")]);
    stacked(&r, &[("src/geo.py", AREA)], &[("src/geo.py", AREA2)]);
    r.merge("late", "early");
    let out = r
        .cmd(env!("CARGO_BIN_EXE_yonk"))
        .current_dir(r.0.join("src"))
        .args(["resolve", "geo.py"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    assert_eq!(r.read("src/geo.py"), AREA2);
    assert!(r.git(&["ls-files", "-u"]).is_empty());
}

// ---------------------------------------------------------------------------
// Stays a conflict: a match that can be chance.

/// airbyte's `version.properties`: one branch passed through the other's
/// number, but the changelog and the build file are different work.
#[test]
fn a_version_file_that_matches_by_chance_stays() {
    let r = Repo::new(
        "version",
        &[
            ("version.properties", "version=1.0.0\n"),
            ("changelog.md", "# Log\n\n- 1.0.0: start\n"),
            ("build.gradle", "cdk = '1.0.0'\n"),
        ],
    );
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[
        ("version.properties", "version=1.0.1\n"),
        (
            "changelog.md",
            "# Log\n\n- 1.0.1: retry reads\n- 1.0.0: start\n",
        ),
        ("build.gradle", "cdk = '1.0.1'\nretries = 3\n"),
    ]);
    r.branch("late");
    r.commit(&[("version.properties", "version=1.0.1\n")]);
    r.commit(&[
        ("version.properties", "version=1.0.2\n"),
        (
            "changelog.md",
            "# Log\n\n- 1.0.2: faster parse\n- 1.0.0: start\n",
        ),
        ("build.gradle", "cdk = '1.0.2'\nthreads = 8\n"),
    ]);
    stays_both_ways(&r, "version.properties", "can be chance");
}

/// Connector metadata bumped on both sides, next to a docs table.
fn metadata(name: &str, tag: [&str; 3], extra: &str, docs: &str) {
    let meta = |t: &str| format!("data:\n  dockerImageTag: {t}\n{extra}  name: {name}\n");
    let page = |row: &str| format!("# {name}\n\n| Version | Change |\n|---|---|\n{row}");
    let r = Repo::new(name, &[("metadata.yaml", &meta(tag[0])), (docs, &page(""))]);
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[
        ("metadata.yaml", &meta(tag[1])),
        (docs, &page(&format!("| {} | fix paging |\n", tag[1]))),
    ]);
    r.branch("late");
    r.commit(&[("metadata.yaml", &meta(tag[1]))]);
    r.commit(&[
        ("metadata.yaml", &meta(tag[2])),
        (docs, &page(&format!("| {} | add a stream |\n", tag[2]))),
    ]);
    stays_both_ways(&r, "metadata.yaml", "can be chance");
}

#[test]
fn an_ads_connectors_metadata_stays() {
    metadata(
        "ads",
        ["7.3.1", "7.3.2", "7.3.3"],
        "  releaseStage: ga\n",
        "docs/ads.md",
    );
}

#[test]
fn a_hiring_connectors_metadata_stays() {
    metadata(
        "hiring",
        ["0.3.9", "0.3.10", "0.4.0"],
        "",
        "docs/hiring.txt",
    );
}

/// sentry's service map: only the test file matches; one source file is
/// edited on both sides and the other is deleted on one.
#[test]
fn a_test_file_whose_sources_do_not_match_stays() {
    let test = |n: &str| format!("def test_nodes():\n    assert nodes() == {n}\n");
    let r = Repo::new(
        "servicemap",
        &[
            ("test_map.py", &test("0")),
            ("map.py", "def nodes():\n    return 0\n"),
            ("task.py", "def task():\n    return 0\n"),
        ],
    );
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[
        ("test_map.py", &test("1")),
        ("map.py", "def nodes():\n    return 1\n"),
        ("task.py", "def task():\n    return 1\n"),
    ]);
    r.branch("late");
    r.commit(&[("test_map.py", &test("1"))]);
    r.git(&["rm", "-q", "task.py"]);
    r.commit(&[
        ("test_map.py", &test("2")),
        ("map.py", "def nodes():\n    return 1 + 1\n"),
    ]);
    stays_both_ways(&r, "test_map.py", "can be chance");
    stays_both_ways(&r, "task.py", "one side does not have the file");
}

#[test]
fn a_lone_version_file_of_the_base_stays() {
    let r = Repo::new("lone", &[("VERSION", "1\n")]);
    stacked(&r, &[("VERSION", "2\n")], &[("VERSION", "3\n")]);
    stays_both_ways(&r, "VERSION", "no other file is in conflict");
}

#[test]
fn files_that_match_in_opposite_directions_stay() {
    let r = Repo::new("opposite", &[("a.txt", "0\n"), ("b.txt", "0\n")]);
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[("a.txt", "1\n"), ("b.txt", "1\n")]);
    r.commit(&[("b.txt", "2\n")]);
    r.branch("late");
    r.commit(&[("a.txt", "1\n"), ("b.txt", "1\n")]);
    r.commit(&[("a.txt", "2\n")]);
    stays_both_ways(&r, "a.txt", "does not match the same way");
    stays_both_ways(&r, "b.txt", "does not match the same way");
}

const NEITHER: &str = "neither is later";

#[test]
fn a_file_that_matches_both_ways_stays() {
    let r = Repo::new("both", &[("README.md", "# x\n")]);
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[("a.txt", "2\n")]);
    r.commit(&[("a.txt", "1\n")]);
    r.branch("late");
    r.commit(&[("a.txt", "1\n")]);
    r.commit(&[("a.txt", "2\n")]);
    stays_both_ways(&r, "a.txt", NEITHER);
}

/// `early` took version 2 back on purpose; `late` is built on version 2, so
/// keeping it would lose that.
#[test]
fn a_side_that_went_back_to_the_version_stays() {
    let r = Repo::new("back", &[("README.md", "# x\n")]);
    r.git(&["tag", "base"]);
    for (branch, last) in [("early", "1\n"), ("late", "2\n3\n")] {
        r.branch(branch);
        for text in ["1\n", "2\n", last] {
            r.commit(&[("a.txt", text)]);
        }
    }
    stays_both_ways(&r, "a.txt", NEITHER);
}

/// Two files of the base match; `odd` does not. Resolving `odd` by hand
/// first must not make the rest look like a full match.
#[test]
fn a_hand_resolved_file_still_counts() {
    let r = Repo::new(
        "byhand",
        &[("a.txt", "0\n"), ("b.txt", "0\n"), ("odd.txt", "0\n")],
    );
    r.git(&["tag", "base"]);
    let both = [("a.txt", "1\n"), ("b.txt", "1\n")];
    r.branch("early");
    r.commit(&both);
    r.commit(&[("odd.txt", "early\n")]);
    r.branch("late");
    r.commit(&both);
    r.commit(&[("a.txt", "2\n"), ("b.txt", "2\n"), ("odd.txt", "late\n")]);
    for (ours, theirs, _) in ORDERS {
        r.merge(ours, theirs);
        r.stays("a.txt", "`odd.txt`");
        r.write("odd.txt", "early and late\n");
        r.git(&["add", "odd.txt"]);
        r.stays("a.txt", "`odd.txt`");
        r.abort();
    }
}

/// Git's line merge leaves `odd.py` in conflict and the Yonk driver merges
/// it, so the index does not list it. It still speaks against the match.
#[test]
fn a_file_only_git_leaves_in_conflict_still_counts() {
    let r = Repo::new(
        "gitonly",
        &[
            ("a.txt", "0\n"),
            ("b.txt", "0\n"),
            ("odd.py", "import os\n"),
        ],
    );
    r.git(&["tag", "base"]);
    let both = [("a.txt", "1\n"), ("b.txt", "1\n")];
    r.branch("early");
    r.commit(&both);
    r.commit(&[("odd.py", "import os\n\n\ndef early():\n    return 1\n")]);
    r.branch("late");
    r.commit(&both);
    r.commit(&[
        ("a.txt", "2\n"),
        ("b.txt", "2\n"),
        ("odd.py", "import os\n\n\ndef late():\n    return 2\n"),
    ]);
    for (ours, theirs, _) in ORDERS {
        r.merge(ours, theirs);
        assert!(r.git(&["ls-files", "-u", "odd.py"]).is_empty());
        r.stays("a.txt", "`odd.py`");
        r.abort();
    }
}

#[test]
fn a_file_nobody_held_stays() {
    let r = Repo::new("nomatch", &[("README.md", "# x\n")]);
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[("geo.py", AREA)]);
    r.branch("late");
    // One byte is not the same file.
    r.commit(&[("geo.py", &AREA.replace("w * h", "w *  h"))]);
    r.commit(&[("geo.py", AREA2)]);
    stays_both_ways(&r, "geo.py", "neither side's own commits");
}

#[test]
fn an_empty_file_stays() {
    let r = Repo::new("empty", &[("a.txt", "0\n"), ("b.txt", "0\n")]);
    stacked(
        &r,
        &[("a.txt", ""), ("b.txt", "1\n")],
        &[("a.txt", "2\n"), ("b.txt", "2\n")],
    );
    stays_both_ways(&r, "a.txt", "empty");
    stays_both_ways(&r, "b.txt", "`a.txt`");
}

#[test]
fn different_modes_stay() {
    let r = Repo::new("mode", &[("README.md", "# x\n")]);
    stacked(&r, &[("run.sh", "echo 1\n")], &[("run.sh", "echo 2\n")]);
    r.git(&["update-index", "--chmod=+x", "run.sh"]);
    r.git(&["commit", "-qm", "executable"]);
    r.git(&["reset", "-q", "--hard"]);
    stays_both_ways(&r, "run.sh", "file modes");
}

/// A stack kept up to date by merging: the version came in with the slice
/// below, on a merge's second parent, and was never a commit of its own.
#[test]
fn a_version_that_was_merged_in_counts() {
    let mine = "\n\ndef side(a):\n    return a ** 0.5\n";
    let r = Repo::new("slices", &[("README.md", "# x\n")]);
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[("geo.py", AREA)]);
    r.branch("slice1");
    r.commit(&[("geo.py", "def area(w, h):\n    return 0\n")]);
    r.git(&["checkout", "-q", "-B", "late"]);
    r.commit(&[("geo.py", &format!("def area(w, h):\n    return 0\n{mine}"))]);
    r.git(&["checkout", "-q", "slice1"]);
    let held = r.commit(&[("geo.py", AREA)]);
    r.git(&["checkout", "-q", "late"]);
    r.git(&["merge", "-q", "--no-edit", "slice1"]);
    assert_eq!(r.read("geo.py"), format!("{AREA}{mine}"));
    let late = format!("{AREA2}{mine}");
    r.commit(&[("geo.py", &late)]);
    for (ours, theirs, kept) in ORDERS {
        r.merge(ours, theirs);
        r.keeps("geo.py", kept, &held, "new-file", &late);
        r.abort();
    }
}

/// The version came in with a merged side branch, and the merge dropped it.
#[test]
fn a_version_only_a_merged_in_branch_held_stays() {
    let r = Repo::new("side", &[("README.md", "# x\n")]);
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[("geo.py", AREA)]);
    r.branch("side");
    r.commit(&[("geo.py", AREA)]);
    r.branch("late");
    r.commit(&[("geo.py", AREA2)]);
    r.git(&["merge", "-q", "--no-edit", "-s", "ours", "side"]);
    stays_both_ways(&r, "geo.py", "neither side's own commits");
}

// ---------------------------------------------------------------------------
// Stays a conflict: not one plain merge with its whole history.

#[test]
fn a_cherry_pick_and_a_squash_stay() {
    let r = Repo::new("pick", &[("README.md", "# x\n")]);
    stacked(&r, &[("geo.py", AREA)], &[("geo.py", AREA2)]);
    for how in [
        &["cherry-pick", "early"][..],
        &["merge", "--squash", "early"],
    ] {
        r.git(&["checkout", "-q", "late"]);
        let out = r.cmd("git").args(how).output().unwrap();
        assert!(!out.status.success(), "{}", show(&out));
        r.stays("geo.py", "no `git merge` is in progress");
        r.git(&["reset", "-q", "--hard"]);
    }
}

#[test]
fn a_rebase_stays() {
    let r = Repo::new("rebase", &[("README.md", "# x\n")]);
    stacked(&r, &[("geo.py", AREA)], &[("geo.py", AREA2)]);
    r.git(&["checkout", "-q", "early"]);
    r.commit(&[("geo.py", "def area(w, h):\n    return h * w\n")]);
    let out = r.cmd("git").args(["rebase", "late"]).output().unwrap();
    assert!(!out.status.success(), "{}", show(&out));
    r.stays("geo.py", "no `git merge` is in progress");
}

#[test]
fn two_merge_bases_stay() {
    let r = Repo::new("crisscross", &[("README.md", "# x\n")]);
    r.git(&["tag", "base"]);
    r.branch("early");
    let e = r.commit(&[("e.txt", "e\n")]);
    r.branch("late");
    let l = r.commit(&[("l.txt", "l\n")]);
    r.git(&["merge", "-q", "--no-edit", &e]);
    r.commit(&[("geo.py", AREA)]);
    r.commit(&[("geo.py", AREA2)]);
    r.git(&["checkout", "-q", "early"]);
    r.git(&["merge", "-q", "--no-edit", &l]);
    r.commit(&[("geo.py", AREA)]);
    stays_both_ways(&r, "geo.py", "2 merge bases");
}

#[test]
fn a_shallow_clone_stays() {
    let r = Repo::new("shallow", &[("README.md", "# x\n")]);
    stacked(&r, &[("geo.py", AREA)], &[("geo.py", AREA2)]);
    // Cut the history below the first commit: everything the rule reads is
    // still here, but git can no longer tell that it is complete.
    r.commit(&[]);
    r.merge("late", "early");
    let first = r.git(&["rev-parse", "base"]);
    std::fs::write(r.0.join(".git/shallow"), first).unwrap();
    r.stays("geo.py", "shallow");
}

/// What an octopus merge and a `git rebase --rebase-merges` leave behind.
#[test]
fn more_than_one_merge_at_once_stays() {
    let r = Repo::new("octopus", &[("README.md", "# x\n")]);
    stacked(&r, &[("geo.py", AREA)], &[("geo.py", AREA2)]);
    r.merge("late", "early");
    let head = r.read(".git/MERGE_HEAD");
    let base = r.git(&["rev-parse", "base"]);
    r.write(".git/MERGE_HEAD", &format!("{head}{base}"));
    r.stays("geo.py", "more than two sides");
    r.write(".git/MERGE_HEAD", &head);
    std::fs::create_dir(r.0.join(".git/rebase-merge")).unwrap();
    r.stays("geo.py", "a rebase is in progress");
}

/// Past the walk's limit nobody can say that the other side did not go back.
#[test]
fn a_file_changed_in_too_many_commits_stays() {
    let r = Repo::new("many", &[("README.md", "# x\n")]);
    stacked(&r, &[("a.txt", "1\n")], &[("a.txt", "2\n")]);
    for i in 0..200 {
        r.write("a.txt", &format!("3.{i}\n"));
        r.git(&["commit", "-qam", "work"]);
    }
    stays_both_ways(&r, "a.txt", "more than 200 commits");
}

#[test]
fn a_file_somebody_worked_on_stays() {
    let r = Repo::new("edited", &[("README.md", "# x\n")]);
    stacked(&r, &[("geo.py", AREA)], &[("geo.py", AREA2)]);
    for (ours, theirs, _) in ORDERS {
        r.merge(ours, theirs);
        let conflict = r.read("geo.py");
        r.write("geo.py", &format!("import math\n{conflict}"));
        r.stays("geo.py", "edited since the merge");
        r.write("geo.py", "def area(w, h):\n    return abs(w * h)\n");
        r.stays("geo.py", "no conflict markers");
        r.git(&["add", "geo.py"]);
        r.stays("geo.py", "git does not list it as in conflict");
        r.abort();
    }
}

/// The later side does not parse: the check every other fix gets refuses it.
#[test]
fn a_later_side_that_does_not_parse_stays() {
    let r = Repo::new("broken", &[("README.md", "# x\n")]);
    let broken = "def area(w, h:\n    return w *\n";
    stacked(&r, &[("geo.py", AREA)], &[("geo.py", broken)]);
    stays_both_ways(&r, "geo.py", "parse-error");
}

#[test]
fn a_file_that_is_not_text_stays() {
    let r = Repo::new("binary", &[("README.md", "# x\n")]);
    r.git(&["tag", "base"]);
    let put = |body: &[u8]| {
        std::fs::write(r.0.join("logo.bin"), body).unwrap();
        r.commit(&[]);
    };
    r.branch("early");
    put(b"\0\xff1");
    r.branch("late");
    put(b"\0\xff1");
    put(b"\0\xff2");
    stays_both_ways(&r, "logo.bin", "cannot be read as text");
}

// ---------------------------------------------------------------------------
// Around the rule.

#[test]
fn a_dry_run_says_the_same_and_writes_nothing() {
    let r = Repo::new("dry", &[("README.md", "# x\n")]);
    let held = stacked(&r, &[("geo.py", AREA)], &[("geo.py", AREA2)]);
    r.merge("early", "late");
    let before = r.state();
    let out = r.yonk(&["--dry-run", "resolve", "geo.py"]);
    assert!(out.status.success(), "{}", show(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "would-resolve");
    assert_eq!(v["kept"], "theirs");
    assert_eq!(v["held_at"], held.as_str());
    assert_eq!(v["staged"], false);
    assert!(before == r.state(), "a dry run wrote something");
}

#[test]
fn undo_brings_the_conflict_back() {
    let r = Repo::new("undo", &[("README.md", "# x\n")]);
    stacked(&r, &[("geo.py", AREA)], &[("geo.py", AREA2)]);
    r.merge("late", "early");
    let before = r.state();
    assert!(r.yonk(&["resolve", "geo.py"]).status.success());
    assert!(before != r.state());
    let out = r.yonk(&["undo"]);
    assert!(out.status.success(), "{}", show(&out));
    assert!(before == r.state(), "the conflict is back: {}", show(&out));
}

/// A held index lock: nothing is lost and nothing is reported as staged.
#[test]
fn a_locked_index_is_an_error() {
    let r = Repo::new("locked", &[("README.md", "# x\n")]);
    stacked(&r, &[("geo.py", AREA)], &[("geo.py", AREA2)]);
    r.merge("late", "early");
    let lock: &Path = &r.0.join(".git/index.lock");
    std::fs::write(lock, "").unwrap();
    let out = r.yonk(&["resolve", "geo.py"]);
    std::fs::remove_file(lock).unwrap();
    assert!(!out.status.success(), "{}", show(&out));
    assert!(!r.git(&["ls-files", "-u"]).is_empty(), "still unmerged");
}

// ---------------------------------------------------------------------------
// A lone file of the base whose whole edit the later side still has.

/// An API type whose route names stand in one line too long to merge inside.
fn routes(names: &[&str]) -> String {
    let old: Vec<String> = (0..400).map(|n| format!("\"/old/{n}\"")).collect();
    let new: Vec<String> = names.iter().map(|n| format!("\"{n}\"")).collect();
    let all = [&old[..200], &new, &old[200..]].concat().join(" | ");
    format!("export interface Routes {{\n  management: {all};\n}}\n")
}

const DAILY: [&str; 3] = [
    "/team/daily/activity/keys",
    "/team/daily/activity/search",
    "/team/daily/activity/export",
];

#[test]
fn a_lone_file_with_all_of_the_other_sides_edit_is_settled() {
    let (base, early) = (routes(&[]), routes(&DAILY));
    let late = routes(&[&DAILY[..], &["/team/key/bulk"]].concat());
    let r = Repo::new("allkept", &[("schema.ts", &base)]);
    let held = stacked(&r, &[("schema.ts", &early)], &[("schema.ts", &late)]);
    for (ours, theirs, kept) in ORDERS {
        r.merge(ours, theirs);
        r.keeps("schema.ts", kept, &held, "all-kept", &late);
        r.abort();
    }
}

#[test]
fn a_lone_file_without_all_of_the_other_sides_edit_stays() {
    let base = routes(&[]);
    let (two, other) = (&DAILY[..2], [DAILY[0], DAILY[1], "/team/daily/spend/all"]);
    let gone = base.replace("\"/old/7\" | ", "");
    let long = "  // generated_route_declarations\n}\n";
    let with_old = base.replace("}\n", long);
    for (name, base, early, late, why) in [
        // The later side dropped or replaced a route of the edit.
        (
            "dropped",
            &base,
            routes(&DAILY),
            routes(two),
            "changed some of that edit",
        ),
        (
            "replaced",
            &base,
            routes(&DAILY),
            routes(&other),
            "changed some of that edit",
        ),
        // Two new names, or none, can be the same by chance.
        (
            "few",
            &base,
            routes(two),
            routes(&DAILY),
            "only a few long words",
        ),
        (
            "removal",
            &base,
            gone.clone(),
            gone.replace("/old/9\"", "/old/nine\""),
            "only a few long words",
        ),
        // A line that the edit removed is back.
        (
            "back",
            &with_old,
            routes(&DAILY),
            routes(&DAILY)
                .replace("}\n", long)
                .replace("/old/9\"", "/old/nine\""),
            "a word again",
        ),
    ] {
        let r = Repo::new(&format!("lone-{name}"), &[("schema.ts", base)]);
        stacked(&r, &[("schema.ts", &early)], &[("schema.ts", &late)]);
        stays_both_ways(&r, "schema.ts", why);
    }
}

/// With a second file in conflict that does not match, the edit that is all
/// there proves nothing for the merge.
#[test]
fn a_file_with_all_of_the_edit_next_to_one_nobody_held_stays() {
    let late = routes(&[&DAILY[..], &["/team/key/bulk"]].concat());
    let r = Repo::new(
        "allkept-beside",
        &[("schema.ts", &routes(&[])), ("app.py", "LIMIT = 1\n")],
    );
    let early = routes(&DAILY);
    stacked(
        &r,
        &[("schema.ts", &early)],
        &[("schema.ts", &late), ("app.py", "LIMIT = 4\n")],
    );
    r.git(&["checkout", "-q", "early"]);
    r.commit(&[("app.py", "LIMIT = 3\n")]);
    stays_both_ways(
        &r,
        "schema.ts",
        "`app.py`, also in conflict, does not match",
    );
}

// ---------------------------------------------------------------------------
// A conflict only through the cross-file rule.

/// Alone, the test file merges clean: `late` only adds a test. It is in
/// conflict because that test calls a function that conflicts in `tasks.go`,
/// which git merges first (it goes from the last path to the first).
#[test]
fn a_file_in_conflict_only_through_another_one_is_settled() {
    let tasks =
        |args: &str| format!("package tasks\n\nfunc runTask({args}) int {{\n\treturn 1\n}}\n");
    let first = "package tasks\n\nimport \"testing\"\n\nfunc TestFirst(t *testing.T) {\n\tt.Log(\"first\")\n}\n";
    let more = format!("{first}\nfunc TestRun(t *testing.T) {{\n\tif runTask(1, 2) != 1 {{\n\t\tt.Fail()\n\t}}\n}}\n");
    let r = Repo::new("crossfile", &[("README.md", "# tasks\n")]);
    let held = stacked(
        &r,
        &[("tasks.go", &tasks("a int")), ("run_test.go", first)],
        &[("tasks.go", &tasks("a int, b int")), ("run_test.go", &more)],
    );
    for (name, text) in [("base", ""), ("one", first), ("two", &more)] {
        r.write(&format!(".git/{name}.go"), text);
    }
    let alone = [
        "merge",
        ".git/base.go",
        ".git/one.go",
        ".git/two.go",
        "run_test.go",
    ];
    let out = r.yonk(&[&alone[..], &["--output", ".git/out.go"]].concat());
    assert!(out.status.success(), "alone it is clean: {}", show(&out));
    // `early` goes on with tasks.go, so that file stays a conflict.
    r.git(&["checkout", "-q", "early"]);
    r.commit(&[("tasks.go", &tasks("a string"))]);
    for (ours, theirs, kept) in ORDERS {
        r.merge(ours, theirs);
        r.stays("tasks.go", "neither side's own commits");
        r.keeps("run_test.go", kept, &held, "new-file", &more);
        r.abort();
    }
}

// ---------------------------------------------------------------------------
// The later side undid the other's work.

/// `late` has its own file, takes `early`'s, and then goes back, with `end` as
/// its last version.
fn undone(name: &str, end: &str) -> Repo {
    let own = "def area(w, h):\n    return compute_rectangle_area(w, h)\n";
    let end = if end.is_empty() { own } else { end };
    let r = Repo::new(name, &[("README.md", "# shapes\n")]);
    r.git(&["tag", "-f", "base"]);
    r.branch("early");
    r.commit(&[("geo.py", AREA)]);
    r.branch("late");
    r.commit(&[("geo.py", own)]);
    r.commit(&[("geo.py", AREA)]);
    r.commit(&[("geo.py", own)]);
    r.commit(&[("geo.py", end)]);
    r
}

#[test]
fn a_file_put_back_to_an_older_version_stays() {
    stays_both_ways(
        &undone("putback", ""),
        "geo.py",
        "went back to an older one",
    );
}

#[test]
fn a_file_put_back_and_then_changed_stays() {
    let end = "def area(w, h):\n    return compute_rectangle_area(w, h) * 2\n";
    stays_both_ways(
        &undone("putback-more", end),
        "geo.py",
        "went back to an older one",
    );
}

/// The later side worked on the other's file, tried more, and took only that
/// back: its last version was there before, but it was made from that file. (A
/// next.js branch added a flag to a test and removed it again.)
#[test]
fn a_side_that_undid_only_its_own_work_is_still_later() {
    let tried = "def area(w, h, unit):\n    return w * h * 1.0 * unit\n";
    let r = Repo::new("ownwork", &[("README.md", "# shapes\n")]);
    r.git(&["tag", "-f", "base"]);
    r.branch("early");
    r.commit(&[("geo.py", AREA)]);
    r.branch("late");
    r.commit(&[("geo.py", AREA)]);
    r.commit(&[("geo.py", AREA2)]);
    r.commit(&[("geo.py", tried)]);
    let held = r.commit(&[("geo.py", AREA)]);
    r.commit(&[("geo.py", AREA2)]);
    for (ours, theirs, kept) in ORDERS {
        r.merge(ours, theirs);
        r.keeps("geo.py", kept, &held, "new-file", AREA2);
        r.abort();
    }
}

/// Files that all match, one of which the later side put back to the merge
/// base's version before it changed it again.
#[test]
fn a_file_put_back_to_the_base_stays() {
    let r = Repo::new("putbase", &[("a.py", "RATE = 1\n"), ("b.py", "SIZE = 1\n")]);
    r.git(&["tag", "-f", "base"]);
    r.branch("early");
    r.commit(&[("a.py", "RATE = 2\n"), ("b.py", "SIZE = 2\n")]);
    r.branch("late");
    r.commit(&[("a.py", "RATE = 2\n"), ("b.py", "SIZE = 2\n")]);
    r.commit(&[("a.py", "RATE = 1\n"), ("b.py", "SIZE = 3\n")]);
    r.commit(&[("a.py", "RATE = 5\n")]);
    stays_both_ways(&r, "a.py", "went back to an older one");
    stays_both_ways(&r, "b.py", "does not match the same way");
}

/// `early` never changed b.py, and `late` passed through that same version: a
/// match with the merge base's file. Git settles such a file by itself, so the
/// index is made here as a tool that wants it looked at would leave it.
#[test]
fn a_match_that_is_only_the_base_version_stays() {
    let r = Repo::new(
        "onlybase",
        &[("a.py", "RATE = 1\n"), ("b.py", "SIZE = 1\n")],
    );
    r.git(&["tag", "-f", "base"]);
    r.branch("early");
    r.commit(&[("a.py", "RATE = 2\n")]);
    r.branch("late");
    r.commit(&[("a.py", "RATE = 2\n"), ("b.py", "SIZE = 2\n")]);
    r.commit(&[("b.py", "SIZE = 1\n")]);
    r.commit(&[("a.py", "RATE = 25\n"), ("b.py", "SIZE = 3\n")]);
    for (ours, theirs, _) in ORDERS {
        r.merge(ours, theirs);
        let stages: Vec<String> = [(1, "base"), (2, ours), (3, theirs)]
            .iter()
            .map(|(n, rev)| {
                let id = r.git(&["rev-parse", &format!("{rev}:b.py")]);
                format!("100644 {} {n}\tb.py\n", id.trim())
            })
            .collect();
        r.git(&["update-index", "--force-remove", "b.py"]);
        r.write(".git/stages", &stages.concat());
        let out = r
            .cmd("git")
            .args(["update-index", "--index-info"])
            .stdin(std::fs::File::open(r.0.join(".git/stages")).unwrap())
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", show(&out));
        r.stays("b.py", "merge base's version");
        r.stays("a.py", "can be chance");
        r.abort();
    }
}

/// As above, with the conflicts alone.
#[test]
fn conflicts_changed_tried_and_changed_back_are_still_later() {
    let r = page_repo("ownwork-part");
    let (taken, late) = (page(IMPORT, ELEMENT, "''"), page(IMPORT2, ELEMENT2, "''"));
    partly(&r, &taken, &late);
    let held = r.commit(&[("page.tsx", &taken)]);
    r.commit(&[("page.tsx", &late)]);
    let want = page(IMPORT2, ELEMENT2, "'paid orders only'");
    for (ours, theirs, kept) in ORDERS {
        r.merge(ours, theirs);
        r.keeps("page.tsx", kept, &held, "conflicts", &want);
        r.abort();
    }
}

/// The same for the conflicts alone: the file as a whole was never the same
/// before, only the text of its conflicts.
#[test]
fn conflicts_put_back_to_an_older_text_stay() {
    let r = page_repo("putback-part");
    let (own, taken) = (page(IMPORT2, ELEMENT2, "''"), page(IMPORT, ELEMENT, "''"));
    partly(&r, &own, &taken);
    r.commit(&[(
        "page.tsx",
        &own.replace("return 'Orders'", "return 'All orders'"),
    )]);
    stays_both_ways(&r, "page.tsx", "went back to an older one");
}

// ---------------------------------------------------------------------------
// One conflict at a time: the files differ elsewhere too.

/// A page that imports its parts and renders them. `import` and `element` are
/// what the branches add; `footer` is work outside them.
fn page(import: &str, element: &str, footer: &str) -> String {
    format!(
        "import {{ Table }} from './Table';\n{import}import {{ Panel }} from './Panel';\n\n\
         export function Orders({{ rows }}: Props) {{\n  return (\n    <Panel>\n{element}      \
         <Table rows={{rows}} />\n    </Panel>\n  );\n}}\n\n\
         export function title() {{\n  return 'Orders';\n}}\n\n\
         export function footer() {{\n  return {footer};\n}}\n"
    )
}

const IMPORT: &str = "import { ShipmentSummaryBanner } from './ShipmentBanners';\n";
const IMPORT2: &str = "import { ShipmentSummaryBanner } from './shipments/ShipmentBanners';\n";
const ELEMENT: &str = "      <ShipmentSummaryBanner\n        shipments={rows}\n        \
                       currency={currency}\n      />\n";
const ELEMENT2: &str = "      <ShipmentSummaryBanner\n        shipments={rows}\n        \
                        filterShipments={filterShipments}\n        currency={currency}\n      />\n";

/// `early` adds the import and the element and works on the footer; `late`
/// holds `first` in its own commit, then `then`. Returns that commit.
fn partly(r: &Repo, first: &str, then: &str) -> String {
    r.git(&["tag", "-f", "base"]);
    r.branch("early");
    r.commit(&[("page.tsx", &page(IMPORT, ELEMENT, "'all'"))]);
    r.commit(&[("page.tsx", &page(IMPORT, ELEMENT, "'paid orders only'"))]);
    r.branch("late");
    let held = r.commit(&[("page.tsx", first)]);
    r.commit(&[("page.tsx", then)]);
    held
}

fn page_repo(name: &str) -> Repo {
    Repo::new(name, &[("page.tsx", &page("", "", "''"))])
}

#[test]
fn conflicts_the_later_side_once_held_are_taken_from_it() {
    let r = page_repo("blocks");
    let held = partly(
        &r,
        &page(IMPORT, ELEMENT, "''"),
        &page(IMPORT2, ELEMENT2, "''"),
    );
    // The later side's conflicts, and the other side's footer.
    let want = page(IMPORT2, ELEMENT2, "'paid orders only'");
    for (ours, theirs, kept) in ORDERS {
        r.merge(ours, theirs);
        assert_eq!(r.read("page.tsx").matches("<<<<<<<").count(), 2);
        let before = r.state();
        let out = r.yonk(&["--dry-run", "resolve", "page.tsx"]);
        assert!(out.status.success(), "{}", show(&out));
        assert!(before == r.state(), "a dry run wrote something");
        r.keeps("page.tsx", kept, &held, "conflicts", &want);
        r.abort();
    }
}

#[test]
fn conflicts_of_which_only_some_were_held_stay() {
    let r = page_repo("some");
    partly(&r, &page(IMPORT, "", "''"), &page(IMPORT2, ELEMENT2, "''"));
    stays_both_ways(&r, "page.tsx", "every conflict");
}

#[test]
fn conflicts_held_only_in_different_commits_stay() {
    let r = page_repo("apart");
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[("page.tsx", &page(IMPORT, ELEMENT, "'paid orders only'"))]);
    r.branch("late");
    r.commit(&[("page.tsx", &page(IMPORT, "", "''"))]);
    r.commit(&[("page.tsx", &page("", ELEMENT, "''"))]);
    r.commit(&[("page.tsx", &page(IMPORT2, ELEMENT2, "''"))]);
    stays_both_ways(&r, "page.tsx", "every conflict");
}

/// The same short line can be written by both branches on their own.
#[test]
fn conflicts_of_only_common_lines_stay() {
    let r = page_repo("common");
    let (old, new) = ("      <hr />\n", "      <br />\n");
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[("page.tsx", &page("", old, "'paid orders only'"))]);
    r.branch("late");
    r.commit(&[("page.tsx", &page("", old, "''"))]);
    r.commit(&[("page.tsx", &page("", new, "''"))]);
    stays_both_ways(&r, "page.tsx", "common lines");
}

#[test]
fn conflicts_each_side_once_held_of_the_other_stay() {
    let r = page_repo("twoways");
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[("page.tsx", &page(IMPORT2, ELEMENT2, "'a'"))]);
    r.commit(&[("page.tsx", &page(IMPORT, ELEMENT, "'paid orders only'"))]);
    r.branch("late");
    r.commit(&[("page.tsx", &page(IMPORT, ELEMENT, "''"))]);
    r.commit(&[("page.tsx", &page(IMPORT2, ELEMENT2, "''"))]);
    stays_both_ways(&r, "page.tsx", "neither is later");
}

/// `early` had the later side's extra lines and took them out again, though
/// never its whole conflicts.
#[test]
fn a_line_the_other_side_removed_stays_a_conflict() {
    let r = page_repo("removed");
    let had = "      <ShipmentSummaryBanner\n        filterShipments={filterShipments}\n      />\n";
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[("page.tsx", &page("", had, "'a'"))]);
    r.commit(&[("page.tsx", &page(IMPORT, ELEMENT, "'paid orders only'"))]);
    r.branch("late");
    r.commit(&[("page.tsx", &page(IMPORT, ELEMENT, "''"))]);
    r.commit(&[("page.tsx", &page(IMPORT2, ELEMENT2, "''"))]);
    stays_both_ways(&r, "page.tsx", "and removed it");
}

#[test]
fn conflicts_in_a_file_somebody_worked_on_stay() {
    let r = page_repo("worked");
    partly(
        &r,
        &page(IMPORT, ELEMENT, "''"),
        &page(IMPORT2, ELEMENT2, "''"),
    );
    r.merge("late", "early");
    let edited = r.read("page.tsx").replace("'Orders'", "'All orders'");
    r.write("page.tsx", &edited);
    r.stays("page.tsx", "edited since the merge");
}

/// The driver sees three files and no history, so it never takes a side; a
/// file whose result nothing can check stays a conflict too.
#[test]
fn conflicts_of_a_file_without_a_language_stay() {
    let r = Repo::new("notes", &[("notes.txt", "a\nz\nend\n")]);
    let (old, new) = (
        "a\nthe shipment summary banner\nthe shipment currency\nz\nend\n",
        "a\nthe shipment summary banner, filtered\nz\nend\n",
    );
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[("notes.txt", old)]);
    r.commit(&[("notes.txt", &old.replace("end", "the end"))]);
    r.branch("late");
    r.commit(&[("notes.txt", old)]);
    r.commit(&[("notes.txt", new)]);
    stays_both_ways(&r, "notes.txt", "language can't be checked");
}

// ---------------------------------------------------------------------------
// A new file in conflict as proof for a whole file of the base.

const PROVIDER: &str = "export const restrictedShipmentApis = [addedLink, openModal];\n";
const PROVIDER2: &str =
    "export const restrictedShipmentApis = [addedLink, openModal, openComposer];\n";

const APIS: &str = "export const addedLinkApi = makeAddedLink();\nexport const openModalApi = \
                    makeOpenModal();\nexport const openSidebarApi = makeSidebar();\n";
const APIS2: &str = "export const addedLinkApi = makeAddedLink();\nexport const openModalApi = \
                     makeOpenModal();\nexport const openSidebarApi = makeSidebar();\nexport \
                     const openComposerApi = makeComposer();\n";

/// `list.ts` is in the base and matches; `picker.ts` is edited on both sides;
/// `apis.ts` is new on both.
fn proven(name: &str, apis: [&str; 2]) -> (Repo, String) {
    let r = Repo::new(
        name,
        &[
            ("list.ts", "export const apis = [];\n"),
            ("picker.ts", "export const picker = 'none';\n"),
        ],
    );
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[
        ("list.ts", PROVIDER),
        ("apis.ts", apis[0]),
        ("picker.ts", "export const picker = 'early';\n"),
    ]);
    r.branch("late");
    let held = r.commit(&[("list.ts", PROVIDER), ("apis.ts", apis[0])]);
    r.commit(&[
        ("list.ts", PROVIDER2),
        ("apis.ts", apis[1]),
        ("picker.ts", "export const picker = 'late';\n"),
    ]);
    (r, held)
}

#[test]
fn a_new_file_that_matches_at_the_same_commit_is_proof() {
    let (r, held) = proven("proof", [APIS, APIS2]);
    let new = "new-file-same-commit";
    for (ours, theirs, kept) in ORDERS {
        r.merge(ours, theirs);
        r.keeps("list.ts", kept, &held, new, PROVIDER2);
        r.abort();
    }
    stays_both_ways(&r, "picker.ts", "neither side's own commits");
}

#[test]
fn a_new_file_of_a_few_short_lines_is_no_proof() {
    let (r, _) = proven("short", ["export const v = 1;\n", "export const v = 2;\n"]);
    stays_both_ways(&r, "list.ts", "does not match the same way");
}

#[test]
fn a_new_file_that_matches_at_another_commit_is_no_proof() {
    let (r, _) = proven("elsewhere", [APIS, APIS2]);
    // `late` reaches `early`'s `apis.ts` only after it has left its `list.ts`.
    r.branch("late");
    r.commit(&[("list.ts", PROVIDER)]);
    r.commit(&[("list.ts", PROVIDER2)]);
    r.commit(&[
        ("apis.ts", APIS),
        ("picker.ts", "export const picker = 'late';\n"),
    ]);
    r.commit(&[("apis.ts", APIS2)]);
    stays_both_ways(&r, "list.ts", "does not match the same way");
}

#[test]
fn a_file_that_matches_the_other_way_beats_a_new_file() {
    let (r, _) = proven("opposed", [APIS, APIS2]);
    r.branch("early");
    r.commit(&[
        ("list.ts", PROVIDER),
        ("apis.ts", APIS),
        ("picker.ts", "export const picker = 'late';\n"),
    ]);
    r.commit(&[("picker.ts", "export const picker = 'early';\n")]);
    stays_both_ways(&r, "list.ts", "does not match the same way");
}

/// Another file that matches both ways speaks against a new file's proof.
#[test]
fn a_file_that_matches_both_ways_beats_a_new_file() {
    let (r, _) = proven("bothways", [APIS, APIS2]);
    r.branch("early");
    r.commit(&[
        ("list.ts", PROVIDER),
        ("apis.ts", APIS),
        ("picker.ts", "export const picker = 'late';\n"),
    ]);
    r.commit(&[("picker.ts", "export const picker = 'early';\n")]);
    r.branch("late");
    r.commit(&[
        ("list.ts", PROVIDER),
        ("apis.ts", APIS),
        ("picker.ts", "export const picker = 'early';\n"),
    ]);
    r.commit(&[
        ("list.ts", PROVIDER2),
        ("apis.ts", APIS2),
        ("picker.ts", "export const picker = 'late';\n"),
    ]);
    stays_both_ways(&r, "list.ts", "matches both ways");
}

/// The lines around a common line are the later side's own: the other side
/// never had them, so they are no proof of what the later side took.
#[test]
fn conflicts_told_apart_only_by_the_later_sides_lines_stay() {
    let r = page_repo("ownlines");
    let mine = |middle: &str| {
        format!(
            "      <LateShipmentNotice />\n      <LateShipmentNotice compact />\n{middle}      \
             <LateShipmentFooter />\n      <LateShipmentFooter compact />\n"
        )
    };
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[(
        "page.tsx",
        &page("", "      <hr />\n", "'paid orders only'"),
    )]);
    r.branch("late");
    r.commit(&[("page.tsx", &page("", &mine("      <hr />\n"), "''"))]);
    r.commit(&[("page.tsx", &page("", &mine("      <br />\n"), "''"))]);
    stays_both_ways(&r, "page.tsx", "nor do its conflicts alone");
}

/// `page` with a second component that holds `element` as `page` does.
fn with_copy(page: &str, element: &str) -> String {
    let copy = format!(
        "export function Archive({{ rows }}: Props) {{\n  return (\n    <Panel>\n{element}      \
         <Table rows={{rows}} />\n    </Panel>\n  );\n}}\n\nexport function footer()"
    );
    page.replace("export function footer()", &copy)
}

/// The later side's own file still has the other side's text, at another
/// place (moved or copied code): nothing shows that it changed it.
#[test]
fn a_conflict_the_later_side_still_has_elsewhere_stays() {
    let r = page_repo("copied");
    partly(
        &r,
        &page(IMPORT, ELEMENT, "''"),
        &with_copy(&page(IMPORT, ELEMENT2, "''"), ELEMENT),
    );
    stays_both_ways(&r, "page.tsx", "still has");
}

/// One of the two conflicts is enough.
#[test]
fn one_of_the_conflicts_still_elsewhere_in_the_later_side_stays() {
    let r = page_repo("copiedone");
    partly(
        &r,
        &page(IMPORT, ELEMENT, "''"),
        &with_copy(&page(IMPORT2, ELEMENT2, "''"), ELEMENT),
    );
    stays_both_ways(&r, "page.tsx", "still has");
}

/// The later side removed a line of the conflict; the other side took that
/// too and then put the line back on purpose.
#[test]
fn a_line_the_other_side_put_back_stays_a_conflict() {
    let r = page_repo("restored");
    let less = ELEMENT.replace("        currency={currency}\n", "");
    let edited = ELEMENT2.replace("        currency={currency}\n", "");
    r.git(&["tag", "base"]);
    r.branch("early");
    for (element, footer) in [(ELEMENT, "'all'"), (&less, "'all'"), (ELEMENT, "'paid'")] {
        r.commit(&[("page.tsx", &page(IMPORT, element, footer))]);
    }
    r.branch("late");
    for element in [ELEMENT, &less, &edited] {
        r.commit(&[("page.tsx", &page(IMPORT, element, "''"))]);
    }
    stays_both_ways(&r, "page.tsx", "came back");
}

/// The other side deleted the whole file and then restored it.
#[test]
fn a_file_the_other_side_deleted_and_restored_stays_a_conflict() {
    let r = page_repo("revived");
    r.git(&["tag", "base"]);
    r.branch("early");
    r.commit(&[("page.tsx", &page(IMPORT, ELEMENT, "'all'"))]);
    r.git(&["rm", "-q", "page.tsx"]);
    r.commit(&[]);
    r.commit(&[("page.tsx", &page(IMPORT, ELEMENT, "'paid'"))]);
    r.branch("late");
    r.commit(&[("page.tsx", &page(IMPORT, ELEMENT, "''"))]);
    r.commit(&[("page.tsx", &page(IMPORT, ELEMENT2, "''"))]);
    stays_both_ways(&r, "page.tsx", "came back");
}
