//! `yonk queue run` proves that the merge lost no change before it tests it:
//! a wrong build (here a `git` that merges wrongly) lands nothing and sends
//! nobody back, and no right build is reported.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

#[path = "../src/test_support.rs"]
mod test_support;
use test_support::TempDir;

const YONK: &str = env!("CARGO_BIN_EXE_yonk");
const METHODS: [&str; 2] = ["merge", "squash"];

fn hermetic(cmd: &mut Command) -> &mut Command {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Ann")
        .env("GIT_AUTHOR_EMAIL", "ann@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("YONK_AGENT")
        .env_remove("YONK_AGENT_ID")
}

fn text(tag: &str) -> String {
    (0..8).map(|i| format!("{tag} line {i}\n")).collect()
}

/// A repository with `files` on `main`, checked out elsewhere so the queue
/// can move `main`.
struct Repo {
    tmp: TempDir,
}

impl Repo {
    fn new(files: &[&str]) -> Repo {
        let tmp = TempDir::new("queue-nothing-lost");
        std::fs::create_dir(tmp.join("repo")).unwrap();
        let repo = Repo { tmp };
        repo.git(&["init", "-q", "-b", "main"]);
        for file in files {
            repo.write(file, &text(file));
        }
        repo.commit();
        repo.git(&["checkout", "-q", "-b", "scratch"]);
        repo
    }

    fn dir(&self) -> PathBuf {
        self.tmp.join("repo")
    }

    fn git(&self, args: &[&str]) -> String {
        let mut cmd = Command::new("git");
        let out = hermetic(cmd.arg("-C").arg(self.dir()).args(args))
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout)
            .unwrap()
            .trim_end()
            .to_string()
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.dir().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn commit(&self) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "work"]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// A commit on `from` made by `change`.
    fn branch(&self, from: &str, change: impl FnOnce(&Repo)) -> String {
        self.git(&["checkout", "-q", "--detach", from]);
        change(self);
        let head = self.commit();
        self.git(&["checkout", "-q", "scratch"]);
        head
    }

    fn advance_main(&self, change: impl FnOnce(&Repo)) {
        self.git(&["checkout", "-q", "main"]);
        change(self);
        self.commit();
        self.git(&["checkout", "-q", "scratch"]);
    }

    fn remove(&self, file: &str) {
        std::fs::remove_file(self.dir().join(file)).unwrap();
    }

    fn yonk(&self, args: &[&str], path: Option<&str>) -> Output {
        let mut cmd = Command::new(YONK);
        cmd.arg("queue").arg("-C").arg(self.dir()).args(args);
        if let Some(path) = path {
            cmd.env("PATH", path);
        }
        hermetic(&mut cmd)
            .env("HOME", self.tmp.path())
            .output()
            .expect("yonk runs")
    }

    fn enqueue(&self, pr: u64, head: &str) {
        let pr = pr.to_string();
        let out = self.yonk(&["enqueue", "--pr", &pr, "--head", head], None);
        assert!(out.status.success(), "{out:?}");
    }

    fn run(&self, method: &str, path: Option<&str>) -> Output {
        let test = format!("touch '{}'", self.tmp.join("tested").display());
        self.yonk(&["run", "--method", method, "--test-cmd", &test], path)
    }

    /// Land what is queued; how many paths were checked and left to the merge
    /// in the last build.
    fn lands(&self, method: &str) -> (usize, usize) {
        let out = self.run(method, None);
        assert!(out.status.success(), "{out:?}");
        let said = String::from_utf8(out.stdout).unwrap();
        assert!(said.contains("landed #"), "{said}");
        let log = String::from_utf8(out.stderr).unwrap();
        let line = log
            .lines()
            .rfind(|l| l.contains("lost nothing"))
            .expect("the check says what it did");
        let mut numbers = line
            .split_once(": ")
            .and_then(|(_, rest)| rest.split_once(": "))
            .expect("two counts")
            .1
            .split_whitespace()
            .filter_map(|w| w.parse().ok());
        (numbers.next().unwrap(), numbers.next().unwrap())
    }

    /// A `PATH` whose `git` runs `sh` in place of `merge-tree`, with the real
    /// git in `$git`, the repository in `$2` and the two commits in `$ours`
    /// and `$theirs`.
    fn wrong_git(&self, sh: &str) -> String {
        let path = std::env::var("PATH").unwrap();
        let real = std::env::split_paths(&path)
            .map(|dir| dir.join("git"))
            .find(|git| git.is_file())
            .expect("git is on PATH");
        let bin = self.tmp.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = format!(
            "#!/bin/sh\ngit='{}'\n\
             case \" $* \" in *' merge-tree '*) ;; *) exec \"$git\" \"$@\" ;; esac\n\
             for a; do ours=$theirs; theirs=$a; done\n{sh}\n",
            real.display()
        );
        std::fs::write(bin.join("git"), script).unwrap();
        std::fs::set_permissions(bin.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
        format!("{}:{path}", bin.display())
    }

    fn assert_nothing_happened(&self, main: &str, out: &Output) -> String {
        assert!(!out.status.success(), "{out:?}");
        assert_eq!(self.git(&["rev-parse", "main"]), main);
        assert!(!self.tmp.join("tested").exists(), "the tests ran");
        let status = self.yonk(&["status"], None);
        let status = String::from_utf8(status.stdout).unwrap();
        assert!(status.contains("#1") && status.contains("#2"), "{status}");
        assert!(!status.contains("ejected"), "{status}");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }
}

#[test]
fn a_build_that_drops_a_file_lands_nothing() {
    for method in METHODS {
        let r = Repo::new(&["a.txt", "b.txt"]);
        let one = r.branch("main", |r| r.write("new.txt", "new\n"));
        let two = r.branch("main", |r| r.write("b.txt", "two\n"));
        r.enqueue(1, &one);
        r.enqueue(2, &two);
        let main = r.git(&["rev-parse", "main"]);
        let path = r.wrong_git(
            "tree=$(\"$git\" \"$@\" | head -n 1)\n\
             \"$git\" -C \"$2\" ls-tree \"$tree\" | grep -v new.txt | \"$git\" -C \"$2\" mktree",
        );
        let out = r.run(method, Some(&path));
        let err = r.assert_nothing_happened(&main, &out);
        let blob = r.git(&["rev-parse", &format!("{one}:new.txt")]);
        for part in [
            "`new.txt`",
            "only PR #1 changed it",
            "main has none",
            &format!("PR #1 has 100644 {blob}"),
            "the merged result has none",
            "bug in Yonk or Git",
        ] {
            assert!(err.contains(part), "{method}: {part} not in {err}");
        }
    }
}

/// What happened to GitHub's queue: the merge started from an old commit, so
/// what main got since was undone.
#[test]
fn a_build_that_merges_from_an_old_base_lands_nothing() {
    for method in METHODS {
        let r = Repo::new(&["a.txt", "b.txt"]);
        let one = r.branch("main", |r| r.write("b.txt", "one\n"));
        let two = r.branch("main", |r| r.write("c.txt", "two\n"));
        let old = r.git(&["rev-parse", "main:a.txt"]);
        r.advance_main(|r| r.write("a.txt", "newer\n"));
        r.enqueue(1, &one);
        r.enqueue(2, &two);
        let main = r.git(&["rev-parse", "main"]);
        // The pull request's own tree: main's newer `a.txt` is gone.
        let path = r.wrong_git("exec \"$git\" -C \"$2\" rev-parse \"$theirs^{tree}\"");
        let out = r.run(method, Some(&path));
        let err = r.assert_nothing_happened(&main, &out);
        let new = r.git(&["rev-parse", "main:a.txt"]);
        for part in [
            "`a.txt`",
            "no pull request of the batch changed it",
            &format!("main has 100644 {new}"),
            "PR #1 has 100644",
            &format!("the merged result has 100644 {old}"),
        ] {
            assert!(err.contains(part), "{method}: {part} not in {err}");
        }
    }
}

#[test]
fn a_lost_mode_change_is_caught() {
    let r = Repo::new(&["a.sh", "b.txt"]);
    let one = r.branch("main", |r| {
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(r.dir().join("a.sh"), mode).unwrap();
    });
    let two = r.branch("main", |r| r.write("b.txt", "two\n"));
    r.enqueue(1, &one);
    r.enqueue(2, &two);
    let main = r.git(&["rev-parse", "main"]);
    let path = r.wrong_git(
        "tree=$(\"$git\" \"$@\" | head -n 1)\n\
         \"$git\" -C \"$2\" ls-tree \"$tree\" | sed 's/^100755/100644/' | \"$git\" -C \"$2\" mktree",
    );
    let out = r.run("merge", Some(&path));
    let err = r.assert_nothing_happened(&main, &out);
    assert!(err.contains("PR #1 has 100755"), "{err}");
}

#[test]
fn adds_deletes_and_mode_changes_are_right() {
    for method in METHODS {
        let r = Repo::new(&["a.sh", "b.txt", "c.txt", "d.txt"]);
        let one = r.branch("main", |r| {
            r.write("new/n.txt", "new\n");
            r.remove("b.txt");
        });
        let two = r.branch("main", |r| {
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(r.dir().join("a.sh"), mode).unwrap();
        });
        r.advance_main(|r| {
            r.write("d.txt", "main\n");
            r.remove("c.txt");
        });
        r.enqueue(1, &one);
        r.enqueue(2, &two);
        // a.sh, b.txt, d.txt, new/n.txt.
        assert_eq!(r.lands(method), (4, 0), "{method}");
    }
}

#[test]
fn a_pull_request_stacked_on_a_squashed_one_is_right() {
    let r = Repo::new(&["a.txt", "b.txt"]);
    let one = r.branch("main", |r| r.write("a.txt", "one\n"));
    let two = r.branch(&one, |r| {
        r.write("a.txt", "two\n");
        r.write("c.txt", "two\n");
    });
    r.enqueue(1, &one);
    r.lands("squash");
    r.advance_main(|r| r.write("b.txt", "main\n"));
    r.enqueue(2, &two);
    // Against the squashed head, `a.txt` is this pull request's alone.
    assert_eq!(r.lands("squash"), (3, 0));
    assert_eq!(r.git(&["show", "main:a.txt"]), "two");
}

/// Two merges of the same two commits: merged against one of them, the other
/// one's changes would look made up.
#[test]
fn a_criss_cross_history_is_left_to_the_merge() {
    for method in METHODS {
        let r = Repo::new(&["a.txt", "b.txt", "c.txt"]);
        let x = r.branch("main", |r| r.write("a.txt", "x\n"));
        let y = r.branch("main", |r| r.write("b.txt", "y\n"));
        r.git(&["checkout", "-q", "main"]);
        r.git(&["merge", "-q", "--no-ff", "--no-edit", &x]);
        r.git(&["merge", "-q", "--no-ff", "--no-edit", &y]);
        r.git(&["checkout", "-q", "--detach", &y]);
        r.git(&["merge", "-q", "--no-ff", "--no-edit", &x]);
        let head = r.branch("HEAD", |r| r.write("c.txt", "pr\n"));
        r.enqueue(1, &head);
        let (checked, left_out) = r.lands(method);
        assert!(left_out > 0 && checked + left_out == 3, "{checked} {left_out}");
    }
}

/// Main renamed a directory the pull request adds a file to: Git moves that
/// file along.
#[test]
fn a_directory_rename_is_left_to_the_merge() {
    for method in METHODS {
        let r = Repo::new(&["old/a.txt", "old/b.txt", "c.txt"]);
        r.git(&["config", "merge.directoryRenames", "true"]);
        let one = r.branch("main", |r| r.write("old/added.txt", "pr\n"));
        r.advance_main(|r| {
            std::fs::rename(r.dir().join("old"), r.dir().join("new")).unwrap();
        });
        r.enqueue(1, &one);
        let (checked, left_out) = r.lands(method);
        assert_eq!(r.git(&["show", "main:new/added.txt"]), "pr");
        // The renamed files where they are now, and both places of the added one.
        assert_eq!((checked, left_out), (1, 4), "{method}");
    }
}
