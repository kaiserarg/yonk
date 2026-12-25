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

/// What passes for `ok` files and fails for `bad` ones. Every case found a
/// wrong skip in an earlier version: the command passes, `change` makes it
/// fail, and it must then run, whether or not the first pass was kept.
#[test]
fn hidden_inputs_never_cause_a_wrong_skip() {
    let Some(r) = Repo::new("reuse-hidden") else {
        return;
    };
    const T: &str = "T() { ! grep -q bad \"$1\"; }\n";
    // name, script, change
    let cases = [
        ("own link", "ln -s f l; T l; x=$?; rm l; exit $x", "echo bad >f"),
        ("link in tmp", "ln -s $PWD/src $TMPDIR/s; T $TMPDIR/s/f", "echo bad >src/f"),
        ("link in own dir", "mkdir o; ln -s ../src o/s; T o/s/f; x=$?; rm -r o; exit $x", "echo bad >src/f"),
        ("proc cwd", "T /proc/self/cwd/f", "echo bad >f"),
        ("tracked target", "T src/target/m", "echo bad >src/target/m"),
        ("append", "echo hi >>log; T log; x=$?; rm log; exit $x", "echo bad >log"),
        ("lost directory", "echo x >out/a && rm out/a", "rmdir out"),
        ("existing directory", "mkdir made && rmdir made", "mkdir made"),
        ("link and dots", "T l/../f2", "ln -sfn b/s l"),
        ("relative interpreter", "./rel", "printf '#!/bin/false\\n' >i"),
        ("own script", "printf \"#!$PWD/i\\n\" >$TMPDIR/g; chmod +x $TMPDIR/g; $TMPDIR/g", "printf '#!/bin/false\\n' >i"),
    ];
    for (name, script, change) in cases {
        let setup = "rm -rf ./* && mkdir -p src/target out a/s b/s && \
             for x in f src/f src/target/m a/f2; do echo ok >$x; done; echo bad >b/f2; ln -s a/s l; \
             printf '#!/bin/true\\n' >i; printf '#!./i\\n' >rel; chmod +x i rel; \
             git add -f src/target/m";
        let sh = |code: &str| {
            let done = r.cmd("sh").args(["-c", code]).output().unwrap();
            assert!(done.status.success(), "{name}: {code}: {}", err(&done));
        };
        sh(setup);
        r.write("t.sh", &format!("{T}{script}\n"));
        let (_, first) = r.reuse(&[], "t.sh");
        assert!(first.status.success(), "{name}: {}", err(&first));
        sh(change);
        let (skipped, second) = r.reuse(&[], "t.sh");
        assert!(!skipped, "{name}: wrong skip: {}", err(&second));
        assert!(!second.status.success(), "{name}: the case proves nothing");
    }
}

/// Somebody else changes what the command has already read, while it runs.
#[test]
fn changes_by_others_during_the_run_are_noticed() {
    let Some(r) = Repo::new("reuse-race") else {
        return;
    };
    for (name, read, change) in [
        ("new file in a listing", "ls d", "echo x >d/new"),
        ("link to a directory", "cat cur/f", "ln -sfn b cur"),
        ("link to a file", "cat lf", "ln -sfn b/f lf"),
        ("swapped directory", "cat a/f", "mv a c; mv b a"),
    ] {
        let setup = "rm -rf ./* && mkdir a b d && echo 1 >a/f && echo 2 >b/f && \
                     ln -s a cur && ln -s a/f lf";
        assert!(r.cmd("sh").args(["-c", setup]).status().unwrap().success());
        r.write("t.sh", &format!("{read}\nsleep 1\n"));
        let child = r
            .cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(["reuse", "--", "sh", "t.sh"])
            .stderr(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(600));
        assert!(r.cmd("sh").args(["-c", change]).status().unwrap().success());
        let o = child.wait_with_output().unwrap();
        assert!(err(&o).contains("changed during the run"), "{name}: {}", err(&o));
    }
}

#[test]
fn the_program_a_name_leads_to_is_an_input() {
    let Some(r) = Repo::new("reuse-path") else {
        return;
    };
    let run = || {
        let path = format!("{}:/usr/bin:/bin", r.path("bin").display());
        let o = r
            .cmd(env!("CARGO_BIN_EXE_yonk"))
            .env("PATH", path)
            .args(["reuse", "--", "true"])
            .output()
            .unwrap();
        (err(&o).contains("skipped: passed"), o.status.success())
    };
    assert_eq!(run(), (false, true));
    assert_eq!(run(), (true, true));
    r.write("bin/true", "#!/bin/sh\nexit 1\n");
    assert!(r.cmd("chmod").args(["+x", "bin/true"]).status().unwrap().success());
    assert_eq!(run(), (false, false));
    let o = r.yonk(&["reuse", "--", "no-such-program"]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn options_mean_what_they_say() {
    let Some(r) = Repo::new("reuse-options") else {
        return;
    };
    // --ignore is relative to where the command runs.
    r.write("p/t.sh", "cat f ../f\n");
    r.write("p/f", "1");
    r.write("f", "1");
    let run = |opts: &[&str]| {
        let o = r
            .cmd(env!("CARGO_BIN_EXE_yonk"))
            .current_dir(r.path("p"))
            .arg("reuse")
            .args(opts)
            .args(["--", "sh", "t.sh"])
            .output()
            .unwrap();
        (o.status.code(), err(&o).contains("skipped: passed"))
    };
    assert_eq!(run(&["--ignore", "f"]), (Some(0), false));
    r.write("p/f", "2");
    assert_eq!(run(&["--ignore", "f"]), (Some(0), true));
    r.write("f", "2");
    assert_eq!(run(&["--ignore", "f"]), (Some(0), false));
    assert_eq!(run(&["--ignore", ".."]).0, Some(2), "the whole repository");
    // A store around the repository leaves its files inputs.
    let store = r.dir.path().to_str().unwrap().to_string();
    assert_eq!(run(&["--store", &store]), (Some(0), false));
    r.write("f", "3");
    assert_eq!(run(&["--store", &store]), (Some(0), false));
    // Accepting the network once doesn't accept it for others.
    assert_eq!(run(&["--allow-network"]), (Some(0), false));
    r.write("f", "4");
    assert_eq!(run(&["--allow-network"]), (Some(0), false));
    assert_eq!(run(&[]), (Some(0), false));
}
