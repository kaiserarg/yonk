//! `yonk reuse`: skip a command when nothing it reads has changed.
//!
//! Each test runs the built binary on small shell scripts in a scratch
//! repository, watched by the real `strace`. Without `strace` they are skipped,
//! unless `YONK_REQUIRE_STRACE` is set (CI sets it).
#![cfg(target_os = "linux")]

#[path = "../src/test_support.rs"]
mod test_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use test_support::TempDir;

struct Repo {
    dir: TempDir,
}

impl Repo {
    /// `None` when the machine can't trace programs.
    fn new(tag: &str) -> Option<Repo> {
        let works = Command::new("strace")
            .args(["-f", "-o", "/dev/null", "true"])
            .output()
            .is_ok_and(|o| o.status.success());
        if !works {
            assert!(
                std::env::var_os("YONK_REQUIRE_STRACE").is_none(),
                "strace does not work here"
            );
            eprintln!("skipped: strace does not work here");
            return None;
        }
        let r = Repo {
            dir: TempDir::new(tag),
        };
        for d in ["repo", "home", "tmp"] {
            fs::create_dir(r.dir.path().join(d)).unwrap();
        }
        assert!(r.cmd("git").args(["init", "-q"]).status().unwrap().success());
        Some(r)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join("repo").join(rel)
    }

    fn write(&self, rel: &str, text: &str) {
        fs::create_dir_all(self.path(rel).parent().unwrap()).unwrap();
        fs::write(self.path(rel), text).unwrap();
    }

    /// A program in the repository, with an environment of its own.
    fn cmd(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut c = Command::new(program);
        c.current_dir(self.path(""))
            .env_clear()
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("HOME", self.dir.path().join("home"))
            .env("TMPDIR", self.dir.path().join("tmp"));
        c
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .output()
            .unwrap()
    }

    /// `yonk reuse <opts> -- sh <script>`; whether it was skipped.
    fn reuse(&self, opts: &[&str], script: &str) -> (bool, Output) {
        let mut args = vec!["reuse"];
        args.extend(opts);
        args.extend(["--", "sh", script]);
        let o = self.yonk(&args);
        (err(&o).contains("skipped: passed"), o)
    }

    #[track_caller]
    fn skips(&self, opts: &[&str], script: &str) {
        let (skipped, o) = self.reuse(opts, script);
        assert!(skipped, "expected a skip: {}", err(&o));
        assert!(o.status.success());
    }

    #[track_caller]
    fn runs(&self, opts: &[&str], script: &str) -> String {
        let (skipped, o) = self.reuse(opts, script);
        assert!(!skipped, "expected a run: {}", err(&o));
        err(&o)
    }
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn runs_again_only_when_something_it_used_changed() {
    let Some(r) = Repo::new("reuse-basic") else {
        return;
    };
    r.write(
        "t.sh",
        "cd sub\n(cat a.txt; cd deeper && cat ../../b.txt) >/dev/null\n\
         ls ../dir >/dev/null\ntest ! -e ../flag\necho ran\n",
    );
    r.write("sub/a.txt", "1");
    r.write("sub/deeper/x", "1");
    r.write("b.txt", "1");
    r.write("dir/one", "1");
    let first = r.reuse(&[], "t.sh").1;
    assert_eq!(String::from_utf8_lossy(&first.stdout), "ran\n");
    r.skips(&[], "t.sh");

    // Not used: a new file, an edit to a file it only lists.
    r.write("README.md", "docs");
    r.write("dir/one", "2");
    r.skips(&[], "t.sh");

    // Used, in every way: content, a file read by a child process elsewhere, a
    // directory's names, the script itself.
    for (path, text) in [
        ("sub/a.txt", "2"),
        ("b.txt", "2"),
        ("dir/two", ""),
        ("t.sh", "cat b.txt\n"),
    ] {
        r.write(path, text);
        let why = r.runs(&[], "t.sh");
        let named = Path::new(path).parent().filter(|_| path == "dir/two");
        let named = named.unwrap_or(Path::new(path)).display().to_string();
        assert!(why.contains(&format!("changed since it passed: {named}")), "{why}");
        r.skips(&[], "t.sh");
    }
}

#[test]
fn a_file_that_appears_runs_it_and_a_failure_is_never_reused() {
    let Some(r) = Repo::new("reuse-fail") else {
        return;
    };
    r.write("t.sh", "test ! -e flag || exit 3\n");
    r.runs(&[], "t.sh");
    r.skips(&[], "t.sh");
    r.write("flag", "");
    for _ in 0..2 {
        let (skipped, o) = r.reuse(&[], "t.sh");
        assert!(!skipped);
        assert_eq!(o.status.code(), Some(3), "the command's own exit code");
    }
    // Back to what passed: the old pass counts again.
    fs::remove_file(r.path("flag")).unwrap();
    r.skips(&[], "t.sh");
}

#[test]
fn the_environment_must_match_but_not_ci_run_ids() {
    let Some(r) = Repo::new("reuse-env") else {
        return;
    };
    r.write("t.sh", "echo \"[$GITHUB_SHA]\"\n");
    let run = |vars: &[(&str, &str)], opts: &[&str]| {
        let o = r
            .cmd(env!("CARGO_BIN_EXE_yonk"))
            .arg("reuse")
            .args(opts)
            .args(["--", "sh", "t.sh"])
            .envs(vars.iter().copied())
            .output()
            .unwrap();
        (err(&o).contains("skipped: passed"), String::from_utf8_lossy(&o.stdout).into_owned())
    };
    assert_eq!(run(&[("GITHUB_SHA", "a")], &[]), (false, "[]\n".into()));
    assert!(run(&[("GITHUB_SHA", "b")], &[]).0);
    assert!(!run(&[("GITHUB_SHA", "b"), ("MODE", "x")], &[]).0);
    let keep = ["--env", "GITHUB_SHA"];
    assert_eq!(run(&[("GITHUB_SHA", "a")], &keep), (false, "[a]\n".into()));
    assert!(run(&[("GITHUB_SHA", "a")], &keep).0);
    assert!(!run(&[("GITHUB_SHA", "b")], &keep).0);
}

#[test]
fn runs_that_leave_something_behind_or_reach_out_are_not_kept() {
    let Some(r) = Repo::new("reuse-refuse") else {
        return;
    };
    let cases = [
        ("echo x > built.txt\n", "leaves files a skipped run would not make: built.txt"),
        ("cat in.txt >/dev/null; rm in.txt\n", "it removes files: in.txt"),
        ("(exec 3<>/dev/tcp/127.0.0.1/9) 2>/dev/null; true\n", "it connected to 127.0.0.1:9"),
    ];
    for (i, (script, why)) in cases.iter().enumerate() {
        r.write("in.txt", "1");
        let name = format!("t{i}.sh");
        r.write(&name, script);
        for _ in 0..2 {
            r.write("in.txt", "1");
            let o = r.yonk(&["reuse", "--", "bash", &name]);
            assert!(o.status.success());
            assert!(err(&o).contains(why), "{script}: {}", err(&o));
        }
    }
    // Told that the output doesn't matter, it is kept. Files it cleans up
    // itself, and temporary ones, never matter.
    r.write(
        "ok.sh",
        "echo x > built.txt; echo y > own; cat own; rm own; mktemp; mktemp -d\n",
    );
    r.runs(&["--scratch", "built.txt"], "ok.sh");
    r.skips(&["--scratch", "built.txt"], "ok.sh");
    let left = fs::read_dir(r.dir.path().join("tmp")).unwrap().count();
    assert_eq!(left, 0, "temporary files are removed");
}

#[test]
fn each_decides_file_by_file() {
    let Some(r) = Repo::new("reuse-each") else {
        return;
    };
    for f in ["a", "b", "c"] {
        r.write(&format!("tests/{f}.sh"), &format!("cat lib/{f}.txt\n"));
        r.write(&format!("lib/{f}.txt"), "ok\n");
    }
    let each = |glob: &str| r.yonk(&["reuse", "--each", glob, "-j", "2", "--", "sh", "{}"]);
    let o = each("tests/*.sh");
    assert!(err(&o).contains("skipped 0 of 3 files"), "{}", err(&o));
    fs::remove_file(r.path("lib/b.txt")).unwrap();
    let o = each("tests/*.sh");
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("skipped 2 of 3 files"), "{}", err(&o));
    assert!(err(&o).contains("failed: tests/b.sh"), "{}", err(&o));
    // A glob that matches nothing must not look like a pass.
    assert_eq!(each("test/*.sh").status.code(), Some(2));
    let o = r.yonk(&["reuse", "--each", "tests/*.sh", "--", "sh", "x"]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn recheck_catches_what_the_trace_cannot_see() {
    let Some(r) = Repo::new("reuse-recheck") else {
        return;
    };
    // The clock decides: no file shows that.
    r.write("t.sh", "test \"$(date +%s)\" -lt \"$(cat limit)\"\n");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    r.write("limit", &(now + 4).to_string());
    r.runs(&[], "t.sh");
    r.skips(&[], "t.sh");
    std::thread::sleep(std::time::Duration::from_secs(5));
    r.skips(&[], "t.sh");
    let (_, o) = r.reuse(&["--recheck", "100"], "t.sh");
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("RECHECK FAILED"), "{}", err(&o));
    // Forgotten: no reuse without a new pass.
    assert!(r.runs(&[], "t.sh").contains("no earlier pass"));
    let stats = r.yonk(&["reuse", "--stats"]);
    let stats = String::from_utf8_lossy(&stats.stdout).into_owned();
    assert!(stats.contains("skipped  2 runs"), "{stats}");
    assert!(stats.contains("rechecks 1 reusable passes run again, 1 failed"), "{stats}");
}

#[test]
fn dry_run_store_and_other_checkouts() {
    let Some(r) = Repo::new("reuse-store") else {
        return;
    };
    r.write("t.sh", "cat a.txt\n");
    r.write("a.txt", "1");
    let o = r.yonk(&["--dry-run", "reuse", "--", "sh", "t.sh"]);
    assert!(err(&o).contains("would run"), "{}", err(&o));
    assert!(o.stdout.is_empty());
    assert!(!r.path(".git/yonk/reuse").exists(), "a dry run writes nothing");

    let store = r.dir.path().join("store");
    let opts = ["--store", store.to_str().unwrap(), "--any-dir"];
    r.runs(&opts, "t.sh");
    // The same files in another directory.
    let other = r.dir.path().join("other");
    assert!(Command::new("cp").arg("-r").arg(r.path("")).arg(&other).status().unwrap().success());
    let there = |opts: &[&str]| {
        let o = r
            .cmd(env!("CARGO_BIN_EXE_yonk"))
            .current_dir(&other)
            .arg("reuse")
            .args(opts)
            .args(["--", "sh", "t.sh"])
            .output()
            .unwrap();
        err(&o).contains("skipped: passed")
    };
    assert!(there(&opts));
    assert!(!there(&opts[..2]), "without --any-dir the directory must match");
}

#[test]
fn runs_plainly_without_strace() {
    let Some(r) = Repo::new("reuse-plain") else {
        return;
    };
    let bin = r.dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    for tool in ["git", "sh"] {
        let found = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(tool));
        let real = found.into_iter().find(|p| p.exists()).unwrap();
        std::os::unix::fs::symlink(real, bin.join(tool)).unwrap();
    }
    r.write("t.sh", "echo ran; exit $(($(printf %s 0)))\n");
    for _ in 0..2 {
        let o = r
            .cmd(env!("CARGO_BIN_EXE_yonk"))
            .env("PATH", &bin)
            .args(["reuse", "--", "sh", "t.sh"])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", err(&o));
        assert_eq!(String::from_utf8_lossy(&o.stdout), "ran\n");
        assert!(err(&o).contains("strace can't be used here"), "{}", err(&o));
    }
}
