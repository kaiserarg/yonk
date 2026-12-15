//! End to end for the op log and `yonk undo` (bead yonk-5ns.8): undo after
//! `yonk save`, after a `yonk sync` that stopped on a conflict, after
//! `yonk resolve`; `--dry-run` changes nothing; `--list` shows the log.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[path = "../src/test_support.rs"]
mod test_support;
use test_support::TempDir;

const APP: &str = "\
def greet(name):
    return \"hi \" + name


def total(xs):
    return sum(xs)
";

struct Fx {
    root: TempDir,
}

impl Fx {
    fn cmd(&self, program: &str, dir: &Path) -> Command {
        let mut c = Command::new(program);
        c.current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("YONK_AGENT")
            .env("GIT_CEILING_DIRECTORIES", self.root.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.root.join(".no-global-config"))
            .env("HOME", self.root.path())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid");
        c
    }

    fn dir(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn git(&self, rel: &str, args: &[&str]) -> String {
        let o = self
            .cmd("git", &self.dir(rel))
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            o.status.success() || args[0] == "merge",
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_owned()
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"), &self.dir("work"))
            .args(args)
            .output()
            .unwrap()
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.dir(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir(rel)).unwrap()
    }

    fn commit(&self, rel: &str, msg: &str) {
        self.git(rel, &["add", "-A"]);
        self.git(rel, &["commit", "-qm", msg]);
    }

    /// `remote.git` (bare), `seed` (pushes main) and `work` (a clone on
    /// `agent/x` with this build of yonk as its merge driver).
    fn new(tag: &str) -> Fx {
        let f = Fx {
            root: TempDir::new(&format!("undo-{tag}")),
        };
        f.git(".", &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        f.git(".", &["init", "-q", "-b", "main", "seed"]);
        f.write("seed/app.py", APP);
        f.write("seed/.gitattributes", "*.py merge=yonk\n");
        f.commit("seed", "base");
        f.git("seed", &["remote", "add", "origin", "../remote.git"]);
        f.git("seed", &["push", "-q", "origin", "main"]);
        f.git(".", &["clone", "-q", "remote.git", "work"]);
        f.git("work", &["switch", "-q", "-c", "agent/x"]);
        let driver = format!(
            "'{}' merge --marker-size %L %O %A %B %P",
            env!("CARGO_BIN_EXE_yonk")
        );
        f.git("work", &["config", "merge.yonk.driver", &driver]);
        f
    }

    /// Everything an undo must restore in `work`: HEAD, branch tips, the
    /// index (stages included), the worktree and the merge state.
    fn state(&self) -> String {
        format!(
            "{}\n{}\n{}\n{}\n{}\n{}",
            self.git("work", &["symbolic-ref", "-q", "HEAD"]),
            self.git("work", &["for-each-ref", "refs/heads"]),
            self.git("work", &["ls-files", "-s"]),
            self.git("work", &["status", "--porcelain", "--untracked-files=all"]),
            self.dir("work/.git/MERGE_HEAD").exists(),
            self.read("work/app.py"),
        )
    }

    /// `seed` moves main so that `work`'s edit to `total` conflicts.
    fn conflicting_main(&self) {
        self.write("work/app.py", &APP.replace("sum(xs)", "sum(xs) + 1"));
        self.commit("work", "mine");
        self.write("seed/app.py", &APP.replace("sum(xs)", "sum(xs) + 2"));
        self.commit("seed", "theirs");
        self.git("seed", &["push", "-q", "origin", "main"]);
    }
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn undo_after_save_restores_the_uncommitted_change() {
    let f = Fx::new("save");
    f.write("work/app.py", &APP.replace("hi", "hello"));
    f.write("work/notes.txt", "untracked\n");
    let before = f.state();
    let o = f.yonk(&["save", "feat: say hello"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        f.git("work", &["log", "-1", "--format=%s"]),
        "feat: say hello"
    );

    let o = f.yonk(&["undo"]);
    assert!(o.status.success(), "{}", text(&o));
    let out = text(&o);
    assert!(out.contains("op #1 `save`"), "{out}");
    assert!(out.contains("HEAD: agent/x"), "{out}");
    assert_eq!(f.state(), before);
    assert_eq!(f.read("work/notes.txt"), "untracked\n");

    // The undo is recorded: a second undo redoes the save.
    let o = f.yonk(&["undo"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        f.git("work", &["log", "-1", "--format=%s"]),
        "feat: say hello"
    );
}

#[test]
fn undo_after_a_conflicted_sync_drops_the_merge() {
    let f = Fx::new("sync");
    f.conflicting_main();
    let before = f.state();
    let o = f.yonk(&["sync"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(f.dir("work/.git/MERGE_HEAD").exists());
    assert!(f.read("work/app.py").contains("<<<<<<<"));

    let o = f.yonk(&["undo"]);
    assert!(o.status.success(), "{}", text(&o));
    let out = text(&o);
    assert!(out.contains("clears MERGE_HEAD"), "{out}");
    assert!(out.contains("revert  app.py"), "{out}");
    assert_eq!(f.state(), before);
    assert!(f.git("work", &["ls-files", "-u"]).is_empty());
}

#[test]
fn undo_after_resolve_brings_the_conflict_back() {
    let f = Fx::new("resolve");
    f.conflicting_main();
    let o = f.yonk(&["sync"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    let conflicted = f.state();
    assert!(!f.git("work", &["ls-files", "-u"]).is_empty());

    let o = f.yonk(&["resolve", "app.py::total", "--take", "ours"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(
        f.git("work", &["ls-files", "-u"]).is_empty(),
        "resolved and staged"
    );

    let o = f.yonk(&["undo"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("`resolve`"), "{}", text(&o));
    assert_eq!(f.state(), conflicted);
    assert!(
        !f.git("work", &["ls-files", "-u"]).is_empty(),
        "conflicted again"
    );

    let o = f.yonk(&["undo", "--list"]);
    let list = text(&o);
    assert!(list.contains("undo") && list.contains("sync"), "{list}");
}

#[test]
fn dry_run_changes_nothing() {
    let f = Fx::new("dry");
    f.write("work/app.py", &APP.replace("hi", "hey"));
    let o = f.yonk(&["save", "feat: hey"]);
    assert!(o.status.success(), "{}", text(&o));
    f.write("work/extra.txt", "x\n");
    f.write("work/app.py", &APP.replace("hi", "yo"));
    let before = f.state();
    let refs = f.git("work", &["for-each-ref"]);

    let o = f.yonk(&["--dry-run", "undo"]);
    assert!(o.status.success(), "{}", text(&o));
    let out = text(&o);
    assert!(out.contains("dry run: nothing changed"), "{out}");
    assert!(out.contains("delete  extra.txt"), "{out}");
    assert!(out.contains("revert  app.py"), "{out}");
    assert_eq!(f.state(), before);
    assert_eq!(f.git("work", &["for-each-ref"]), refs, "no op recorded");

    // A dry-run save records no op either.
    let o = f.yonk(&["--dry-run", "save", "feat: more"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(f.state(), before);
    assert_eq!(f.git("work", &["for-each-ref"]), refs);
}

#[test]
fn undo_with_an_empty_log_or_too_many_is_an_error() {
    let f = Fx::new("empty");
    let o = f.yonk(&["undo"]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(text(&o).contains("cannot undo"), "{}", text(&o));
    let o = f.yonk(&["undo", "--list"]);
    assert!(o.status.success());
    assert!(text(&o).contains("empty"));
    f.write("work/app.py", &APP.replace("hi", "hey"));
    let o = f.yonk(&["save", "feat: hey"]);
    assert!(o.status.success(), "{}", text(&o));
    let o = f.yonk(&["undo", "2"]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(
        text(&o).contains("has 1 op(s); cannot undo 2"),
        "{}",
        text(&o)
    );
}
