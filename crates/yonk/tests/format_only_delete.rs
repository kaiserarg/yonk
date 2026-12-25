//! `yonk resolve <path>` with no fix (bead yonk-cw5k9.24): when one side deleted
//! a Markdown file and the other changed only its blank lines and table padding,
//! the deletion is kept. Each merge here is a real `git merge`, and every case
//! that must stay a conflict has a test: the file and the index are then exactly
//! as the merge left them.

use std::collections::BTreeMap;
use std::path::PathBuf;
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
        let dir = std::env::temp_dir().join(format!("yonk-format-{name}-{}", std::process::id()));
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
            "*.py merge=yonk\n*.ts merge=yonk\n*.tsx merge=yonk\n*.go merge=yonk\n*.md merge=yonk\n*.mdx merge=yonk\n",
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
        assert!(said.contains("stays a conflict"), "{said}");
        assert!(said.contains(why), "{path}: want {why:?} in {said}");
        assert!(before == self.state(), "{path}: something was written");
        assert!(!self.git(&["ls-files", "-u"]).is_empty(), "{path}");
    }
}

/// Both side orders, and the side that deleted the file.
const ORDERS: [(&str, &str, &str); 2] = [
    ("gone", "tidy", "ours"),
    ("tidy", "gone", "theirs"),
];

/// `gone` deletes `path`, which starts as `base`; `tidy` makes it `side`.
fn deleted(name: &str, path: &str, base: &str, side: &str) -> Repo {
    let r = Repo::new(name, &[(path, base), ("keep.txt", "k\n")]);
    r.git(&["tag", "base"]);
    r.branch("gone");
    r.git(&["rm", "-q", path]);
    r.commit(&[]);
    r.branch("tidy");
    r.commit(&[(path, side)]);
    r
}

fn stays_both_ways(r: &Repo, path: &str, why: &str) {
    for (ours, theirs, _) in ORDERS {
        r.merge(ours, theirs);
        r.stays(path, why);
        r.abort();
    }
}

const MORE: &str = "changed more in it than blank lines and table padding";
const RENAMED: &str = "the branches hold something else there";

const PAGE: &str = "---\ntitle: Kites\n---\n# Kites\nThree shapes.\n\n\n| Shape | Wind |\n|---|:-:|\n| delta | 4 |\n\n- fly it\n  - high\n```sh\nkite --up\n\nkite --down\n```\n\nExample:\n\n    reel out\n    reel in\n";
const TIDY: &str = "---\ntitle: Kites\n---\n\n# Kites\n\nThree shapes.\n\n| Shape | Wind |\n| ----- | :--: |\n| delta |  4   |\n\n- fly it\n  - high\n\n```sh\nkite --up\n\nkite --down\n```\n\nExample:\n\n    reel out\n    reel in\n";

#[test]
fn a_deletion_beats_a_reformat() {
    for (name, path) in [("md", "docs/kites.md"), ("mdx", "docs/[id].mdx")] {
        let r = deleted(name, path, PAGE, TIDY);
        for (ours, theirs, kept) in ORDERS {
            r.merge(ours, theirs);
            assert_eq!(r.read(path), TIDY, "git keeps the changed file");
            let out = r.yonk(&["resolve", path]);
            assert!(out.status.success(), "{path}: {}", show(&out));
            let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(v["path"], path);
            assert_eq!(v["status"], "resolved");
            assert_eq!(v["kept"], kept);
            assert_eq!(v["guard"], "format-only");
            assert_eq!(v["deleted"], true);
            assert_eq!(v["remaining"], serde_json::json!([]));
            assert_eq!(v["clean"], true);
            assert_eq!(v["staged"], true);
            let reason = v["reason"].as_str().unwrap();
            assert!(reason.starts_with(&format!("kept {kept}")), "{reason}");
            assert!(!r.0.join(path).exists());
            assert!(r.git(&["ls-files", "-u"]).is_empty());
            r.git(&["commit", "-q", "--no-edit"]);
            assert_eq!(
                r.git(&["ls-tree", "-r", "--name-only", "HEAD"]),
                ".gitattributes\nkeep.txt\n"
            );
            r.git(&["reset", "-q", "--hard", "HEAD^"]);
        }
    }
}

/// The other conflict of the merge is left alone.
#[test]
fn only_the_named_file_is_settled() {
    let r = deleted("beside", "a.md", PAGE, TIDY);
    for branch in ["gone", "tidy"] {
        r.git(&["checkout", "-q", branch]);
        r.commit(&[("keep.txt", branch)]);
    }
    for (ours, theirs, _) in ORDERS {
        r.merge(ours, theirs);
        let before = r.read("keep.txt");
        assert!(r.yonk(&["resolve", "a.md"]).status.success());
        assert_eq!(r.read("keep.txt"), before);
        assert_eq!(r.git(&["ls-files", "-u"]).lines().count(), 3);
        r.abort();
    }
}

/// The last file of a directory, resolved from inside it.
#[test]
fn a_path_is_relative_to_the_current_directory() {
    let r = deleted("cwd", "docs/a.md", PAGE, TIDY);
    r.merge("gone", "tidy");
    let out = r
        .cmd(env!("CARGO_BIN_EXE_yonk"))
        .current_dir(r.0.join("docs"))
        .args(["resolve", "a.md"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    assert!(out.stderr.is_empty(), "{}", show(&out));
    assert!(!r.0.join("docs/a.md").exists());
    let undo = r.yonk(&["undo"]);
    assert!(undo.status.success(), "{}", show(&undo));
    assert_eq!(r.read("docs/a.md"), TIDY);
}

// ---------------------------------------------------------------------------
// Stays a conflict: more than layout changed.

#[test]
fn any_other_change_stays() {
    for (name, from, to) in [
        ("letter", "Three shapes", "Three Shapes"),
        ("digit", "|  4   |", "|  5   |"),
        ("punctuation", "shapes.", "shapes!"),
        ("alignment", ":--:", "----"),
        ("fence", "kite --up\n\n", "kite --up\n\n\n"),
        ("fence-line", "kite --up", "kite  --up"),
        ("list-indent", "  - high", "    - high"),
        ("code-indent", "    reel in", "     reel in"),
        ("code-blank", "reel out\n", "reel out\n\n"),
        ("front", "title: Kites\n", "title: Kites\n\n"),
        ("break", "shapes.\n", "shapes.  \n"),
    ] {
        let side = TIDY.replacen(from, to, 1);
        assert_ne!(side, TIDY, "{name}");
        let r = deleted(name, "a.md", PAGE, &side);
        stays_both_ways(&r, "a.md", MORE);
    }
}

/// A fence line that is only text must not hide where the real fence is.
#[test]
fn a_blank_line_in_an_unclear_fence_stays() {
    for (name, path, base) in [
        (
            "nested-fence",
            "a.md",
            "- ```md\n  1. item\n      ```js\n      code\n      ```\n  x\n  y\n  ```\n",
        ),
        ("pre-fence", "a.md", "<pre>\n```\n</pre>\n\n```\nx\ny\n```\n"),
        ("comment-fence", "a.md", "<!--\n```\n-->\n\n```\nx\ny\n```\n"),
        ("mdx-comment-fence", "a.mdx", "{/*\n```\n*/}\n\n```\nx\ny\n```\n\n{/*\n```\n*/}\n"),
    ] {
        let side = base.replacen("x\n", "x\n\n", 1);
        assert_ne!(side, base, "{name}");
        let r = deleted(name, path, base, &side);
        stays_both_ways(&r, path, MORE);
    }
}

/// A blank line can carry meaning there, so the rule reads Markdown only.
#[test]
fn other_formats_stay() {
    for (name, path, base) in [
        ("py", "a.py", "TEXT = \"\"\"a\nb\"\"\"\n"),
        ("yaml", "a.yaml", "text: |\n  a\n  b\n"),
        ("txt", "a.txt", "a\nb\n"),
    ] {
        let r = deleted(name, path, base, &base.replacen("a\n", "a\n\n", 1));
        stays_both_ways(&r, path, "branch history does not settle it");
    }
}

#[test]
fn a_file_that_is_not_utf8_stays() {
    let r = Repo::new("latin", &[("keep.txt", "k\n")]);
    std::fs::write(r.0.join("a.md"), b"caf\xe9\nb\n").unwrap();
    r.commit(&[]);
    r.git(&["tag", "base"]);
    r.branch("gone");
    r.git(&["rm", "-q", "a.md"]);
    r.commit(&[]);
    r.branch("tidy");
    std::fs::write(r.0.join("a.md"), b"caf\xe9\n\nb\n").unwrap();
    r.commit(&[]);
    stays_both_ways(&r, "a.md", "not UTF-8");
}

#[test]
fn a_mode_change_stays() {
    let r = deleted("mode", "a.md", PAGE, TIDY);
    r.git(&["checkout", "-q", "tidy"]);
    r.git(&["update-index", "--chmod=+x", "a.md"]);
    r.git(&["commit", "-qm", "executable"]);
    r.git(&["reset", "-q", "--hard"]);
    stays_both_ways(&r, "a.md", "file mode");
}

// ---------------------------------------------------------------------------
// Stays a conflict: not a plain deletion in one plain merge.

/// One side moved the file and the other deleted it: git lists the same two
/// stages, but under the new name.
#[test]
fn a_rename_stays() {
    let r = deleted("rename", "a.md", PAGE, TIDY);
    r.git(&["checkout", "-q", "tidy"]);
    r.git(&["mv", "a.md", "b.md"]);
    r.commit(&[]);
    for (ours, theirs, _) in ORDERS {
        r.merge(ours, theirs);
        assert_eq!(r.git(&["ls-files", "-u", "b.md"]).lines().count(), 2);
        r.stays("b.md", RENAMED);
        r.abort();
    }
}

#[test]
fn a_file_somebody_worked_on_stays() {
    let r = deleted("edited", "a.md", PAGE, TIDY);
    for (ours, theirs, _) in ORDERS {
        r.merge(ours, theirs);
        r.write("a.md", &format!("{TIDY}\nMy note.\n"));
        r.stays("a.md", "edited since the merge");
        std::fs::remove_file(r.0.join("a.md")).unwrap();
        r.stays("a.md", "cannot be read");
        r.abort();
    }
}

#[test]
fn a_cherry_pick_stays() {
    let r = deleted("pick", "a.md", PAGE, TIDY);
    for (ours, theirs, _) in ORDERS {
        r.git(&["checkout", "-q", ours]);
        let out = r.cmd("git").args(["cherry-pick", theirs]).output().unwrap();
        assert!(!out.status.success(), "{}", show(&out));
        r.stays("a.md", "no `git merge` is in progress");
        r.git(&["reset", "-q", "--hard"]);
    }
}

#[test]
fn two_merge_bases_stay() {
    let r = Repo::new("crisscross", &[("a.md", PAGE), ("keep.txt", "k\n")]);
    r.git(&["tag", "base"]);
    r.branch("gone");
    let g = r.commit(&[("g.txt", "g\n")]);
    r.branch("tidy");
    let t = r.commit(&[("t.txt", "t\n")]);
    r.git(&["merge", "-q", "--no-edit", &g]);
    r.commit(&[("a.md", TIDY)]);
    r.git(&["checkout", "-q", "gone"]);
    r.git(&["merge", "-q", "--no-edit", &t]);
    r.git(&["rm", "-q", "a.md"]);
    r.commit(&[]);
    stays_both_ways(&r, "a.md", "several merge bases");
}

/// What an octopus merge and a `git rebase --rebase-merges` leave behind.
#[test]
fn more_than_one_merge_at_once_stays() {
    let r = deleted("octopus", "a.md", PAGE, TIDY);
    r.merge("gone", "tidy");
    let head = r.read(".git/MERGE_HEAD");
    let base = r.git(&["rev-parse", "base"]);
    r.write(".git/MERGE_HEAD", &format!("{head}{base}"));
    r.stays("a.md", "more than two sides");
    r.write(".git/MERGE_HEAD", &head);
    std::fs::create_dir(r.0.join(".git/rebase-merge")).unwrap();
    r.stays("a.md", "a rebase is in progress");
}

// ---------------------------------------------------------------------------
// Around the rule.

#[test]
fn a_dry_run_says_the_same_and_writes_nothing() {
    let r = deleted("dry", "a.md", PAGE, TIDY);
    r.merge("tidy", "gone");
    let before = r.state();
    let out = r.yonk(&["--dry-run", "resolve", "a.md"]);
    assert!(out.status.success(), "{}", show(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "would-resolve");
    assert_eq!(v["kept"], "theirs");
    assert_eq!(v["staged"], false);
    assert!(before == r.state(), "a dry run wrote something");
}

#[test]
fn undo_brings_the_conflict_back() {
    let r = deleted("undo", "a.md", PAGE, TIDY);
    for (ours, theirs, _) in ORDERS {
        r.merge(ours, theirs);
        let before = r.state();
        assert!(r.yonk(&["resolve", "a.md"]).status.success());
        assert!(before != r.state());
        let out = r.yonk(&["undo"]);
        assert!(out.status.success(), "{}", show(&out));
        assert!(before == r.state(), "the conflict is back: {}", show(&out));
        r.abort();
    }
}

#[test]
fn a_locked_index_is_an_error() {
    let r = deleted("locked", "a.md", PAGE, TIDY);
    r.merge("gone", "tidy");
    let before = r.state();
    let lock = r.0.join(".git/index.lock");
    std::fs::write(&lock, "").unwrap();
    let out = r.yonk(&["resolve", "a.md"]);
    std::fs::remove_file(&lock).unwrap();
    assert!(!out.status.success(), "{}", show(&out));
    assert!(before == r.state(), "something was lost");
}
