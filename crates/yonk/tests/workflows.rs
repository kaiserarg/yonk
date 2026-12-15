//! End to end: Yonk outside a plain `git merge`.
//!
//! Every git command that replays changes goes through the same merge
//! machinery (merge-ort), so a merge driver registered with `yonk setup` should
//! also run for `git rebase`, `git cherry-pick`, `git pull --rebase` and
//! `git stash pop`. Jujutsu never calls git merge drivers; there the flow is
//! `jj rebase` (which records a conflict) followed by `jj resolve --tool yonk`.
//!
//! Each flow runs on a fixture where git's line merge conflicts (two sides add
//! a different function at the end of the same file) and is checked twice:
//! without Yonk it must conflict (so the fixture really is a false conflict),
//! with Yonk it must finish cleanly and keep both functions exactly once. A
//! real conflict (both sides edit the same line) must still stop the flow.
//!
//! Results are written up in `docs/WORKFLOWS.md`. The jj tests skip when `jj`
//! isn't installed; `YONK_TEST_JJ` points at a jj binary off PATH and
//! `YONK_TEST_JJ_REQUIRED=1` turns the skip into a failure. No network: remotes
//! are local bare repos, and HOME and git/jj config are isolated per test.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

// ---------------------------------------------------------------- fixtures

/// One file in three languages: a base, and the function each side appends.
struct Fixture {
    file: &'static str,
    base: &'static str,
    ours_add: &'static str,
    theirs_add: &'static str,
    /// An expression inside `base` that a real-conflict test edits on both sides.
    edit_line: &'static str,
}

const TS: Fixture = Fixture {
    file: "math.ts",
    base: "export function add(a: number, b: number): number {\n  return a + b;\n}\n",
    ours_add: "\nexport function mul(a: number, b: number): number {\n  return a * b;\n}\n",
    theirs_add: "\nexport function div(a: number, b: number): number {\n  return a / b;\n}\n",
    edit_line: "a + b",
};

const PY: Fixture = Fixture {
    file: "shapes.py",
    base: "def area(w, h):\n    return w * h\n",
    ours_add: "\n\ndef perimeter(w, h):\n    return 2 * (w + h)\n",
    theirs_add: "\n\ndef diagonal(w, h):\n    return (w * w + h * h) ** 0.5\n",
    edit_line: "w * h",
};

const GO: Fixture = Fixture {
    file: "calc.go",
    base: "package calc\n\nfunc Add(a, b int) int {\n\treturn a + b\n}\n",
    ours_add: "\nfunc Sub(a, b int) int {\n\treturn a - b\n}\n",
    theirs_add: "\nfunc Mul(a, b int) int {\n\treturn a * b\n}\n",
    edit_line: "a + b",
};

impl Fixture {
    fn ours(&self) -> String {
        format!("{}{}", self.base, self.ours_add)
    }
    fn theirs(&self) -> String {
        format!("{}{}", self.base, self.theirs_add)
    }
    /// Same file with the shared expression changed to `edit_line + n`: both
    /// sides doing this with different `n` is a real conflict.
    fn edited(&self, text: &str, n: u32) -> String {
        text.replace(self.edit_line, &format!("{} + {n}", self.edit_line))
    }

    /// The merged file keeps the base and both added functions exactly once,
    /// with no conflict markers.
    fn assert_both_kept(&self, merged: &str) {
        assert!(!merged.contains("<<<<<<<"), "conflict markers:\n{merged}");
        assert!(!merged.contains(">>>>>>>"), "conflict markers:\n{merged}");
        for part in [self.base, self.ours_add.trim(), self.theirs_add.trim()] {
            assert_eq!(
                merged.matches(part.trim()).count(),
                1,
                "{part:?} should appear exactly once in:\n{merged}"
            );
        }
    }
}

// ---------------------------------------------------------------- sandbox

/// A temp dir with an isolated HOME and PATH that finds the built `yonk`
/// first, so `yonk setup` registers exactly the driver real users get
/// (`yonk merge ...` looked up on PATH). Removed on drop, even on failure.
struct Sandbox {
    root: PathBuf,
    path_var: OsString,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root =
            std::env::temp_dir().join(format!("yonk-workflows-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::write(
            root.join("home/jj-user.toml"),
            "[user]\nname = \"Yonk Test\"\nemail = \"test@example.invalid\"\n",
        )
        .unwrap();
        let bin_dir = Path::new(env!("CARGO_BIN_EXE_yonk")).parent().unwrap();
        let mut paths = vec![bin_dir.to_path_buf()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let path_var = std::env::join_paths(paths).unwrap();
        Sandbox { root, path_var }
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn cmd(&self, program: impl AsRef<std::ffi::OsStr>, dir: &Path) -> Command {
        let home = self.root.join("home");
        let mut c = Command::new(program);
        c.current_dir(dir)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("PATH", &self.path_var)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", home.join(".gitconfig"))
            .env("GIT_AUTHOR_NAME", "yonk-test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "yonk-test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .env("GIT_EDITOR", "true")
            .env("GIT_SEQUENCE_EDITOR", "true")
            .env("JJ_CONFIG", home.join("jj-user.toml"))
            .env_remove("JJ_USER")
            .env_remove("JJ_EMAIL")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG_COUNT");
        c
    }

    fn git(&self, dir: &Path, args: &[&str]) -> Output {
        self.cmd("git", dir).args(args).output().expect("git runs")
    }

    fn ok(&self, dir: &Path, args: &[&str]) -> String {
        let out = self.git(dir, args);
        assert!(out.status.success(), "git {args:?} failed:\n{}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// `yonk setup` in `dir`: local git config plus the `.gitattributes` block.
    fn yonk_setup(&self, dir: &Path) {
        let out = self
            .cmd(env!("CARGO_BIN_EXE_yonk"), dir)
            .arg("setup")
            .output()
            .expect("yonk runs");
        assert!(out.status.success(), "yonk setup failed:\n{}", text(&out));
    }

    fn init(&self, name: &str) -> PathBuf {
        let dir = self.dir(name);
        std::fs::create_dir_all(&dir).unwrap();
        self.ok(&dir, &["init", "-q", "-b", "main"]);
        dir
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn read(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap()
}

fn write(dir: &Path, file: &str, body: &str) {
    std::fs::write(dir.join(file), body).unwrap();
}

/// A repo whose base commit holds `fx.base` (and, with Yonk, the
/// `.gitattributes` that `yonk setup` writes, committed like a real user would),
/// then `main` adds `fx.ours_add` and `feature` adds `fx.theirs_add`.
fn diverged(sb: &Sandbox, fx: &Fixture, with_yonk: bool) -> PathBuf {
    let dir = sb.init("repo");
    if with_yonk {
        sb.yonk_setup(&dir);
    }
    write(&dir, fx.file, fx.base);
    sb.ok(&dir, &["add", "-A"]);
    sb.ok(&dir, &["commit", "-q", "-m", "base"]);
    sb.ok(&dir, &["checkout", "-q", "-b", "feature"]);
    write(&dir, fx.file, &fx.theirs());
    sb.ok(&dir, &["commit", "-q", "-am", "feature: add function"]);
    sb.ok(&dir, &["checkout", "-q", "main"]);
    write(&dir, fx.file, &fx.ours());
    sb.ok(&dir, &["commit", "-q", "-am", "main: add function"]);
    dir
}

fn assert_clean_tree(sb: &Sandbox, dir: &Path) {
    let status = sb.ok(dir, &["status", "--porcelain"]);
    assert!(status.is_empty(), "working tree not clean:\n{status}");
}

fn git_path_exists(sb: &Sandbox, dir: &Path, name: &str) -> bool {
    let p = sb.ok(dir, &["rev-parse", "--git-path", name]);
    dir.join(p.trim()).exists()
}

// ---------------------------------------------------------------- git rebase

fn rebase(fx: &Fixture, with_yonk: bool) -> (Sandbox, PathBuf, Output) {
    let sb = Sandbox::new(&format!("rebase-{with_yonk}"));
    let dir = diverged(&sb, fx, with_yonk);
    sb.ok(&dir, &["checkout", "-q", "feature"]);
    let out = sb.git(&dir, &["rebase", "main"]);
    (sb, dir, out)
}

#[test]
fn rebase_conflicts_without_yonk() {
    let (sb, dir, out) = rebase(&TS, false);
    assert!(!out.status.success(), "plain rebase should conflict");
    assert!(read(&dir, TS.file).contains("<<<<<<<"));
    assert!(git_path_exists(&sb, &dir, "rebase-merge"));
}

#[test]
fn rebase_succeeds_with_yonk() {
    let (sb, dir, out) = rebase(&TS, true);
    assert!(
        out.status.success(),
        "rebase with yonk failed:\n{}",
        text(&out)
    );
    TS.assert_both_kept(&read(&dir, TS.file));
    // feature is now one commit on top of main: linear history, no rebase left.
    let log = sb.ok(&dir, &["log", "--format=%s", "main..feature"]);
    assert_eq!(log.trim(), "feature: add function");
    assert_eq!(
        sb.ok(&dir, &["rev-parse", "feature~1"]),
        sb.ok(&dir, &["rev-parse", "main"])
    );
    assert!(!git_path_exists(&sb, &dir, "rebase-merge"));
    assert_clean_tree(&sb, &dir);
}

#[test]
fn rebase_with_yonk_still_stops_on_a_real_conflict() {
    let sb = Sandbox::new("rebase-real");
    let dir = diverged(&sb, &TS, true);
    write(&dir, TS.file, &TS.edited(&TS.ours(), 1));
    sb.ok(&dir, &["commit", "-q", "-am", "main: edit add"]);
    sb.ok(&dir, &["checkout", "-q", "feature"]);
    write(&dir, TS.file, &TS.edited(&TS.theirs(), 2));
    sb.ok(&dir, &["commit", "-q", "-am", "feature: edit add"]);
    let out = sb.git(&dir, &["rebase", "main"]);
    assert!(!out.status.success(), "real conflict must stop the rebase");
    let merged = read(&dir, TS.file);
    assert!(merged.contains("<<<<<<<"), "{merged}");
    assert!(git_path_exists(&sb, &dir, "rebase-merge"));
}

// ---------------------------------------------------------------- git cherry-pick

fn cherry_pick(fx: &Fixture, with_yonk: bool) -> (Sandbox, PathBuf, Output) {
    let sb = Sandbox::new(&format!("cherry-pick-{with_yonk}"));
    let dir = diverged(&sb, fx, with_yonk);
    let out = sb.git(&dir, &["cherry-pick", "feature"]);
    (sb, dir, out)
}

#[test]
fn cherry_pick_conflicts_without_yonk() {
    let (sb, dir, out) = cherry_pick(&PY, false);
    assert!(!out.status.success(), "plain cherry-pick should conflict");
    assert!(read(&dir, PY.file).contains("<<<<<<<"));
    assert!(git_path_exists(&sb, &dir, "CHERRY_PICK_HEAD"));
}

#[test]
fn cherry_pick_succeeds_with_yonk() {
    let (sb, dir, out) = cherry_pick(&PY, true);
    assert!(
        out.status.success(),
        "cherry-pick with yonk failed:\n{}",
        text(&out)
    );
    PY.assert_both_kept(&read(&dir, PY.file));
    let subject = sb.ok(&dir, &["log", "-1", "--format=%s"]);
    assert_eq!(subject.trim(), "feature: add function");
    assert!(!git_path_exists(&sb, &dir, "CHERRY_PICK_HEAD"));
    assert_clean_tree(&sb, &dir);
}

// ---------------------------------------------------------------- git pull --rebase

/// A bare `origin` holding the base, and two clones: `a` pushes `ours_add`,
/// then `b` (with its own unpushed `theirs_add`) runs `git pull --rebase`.
fn pull_rebase(fx: &Fixture, with_yonk: bool) -> (Sandbox, PathBuf, Output) {
    let sb = Sandbox::new(&format!("pull-rebase-{with_yonk}"));
    let seed = sb.init("seed");
    if with_yonk {
        sb.yonk_setup(&seed);
    }
    write(&seed, fx.file, fx.base);
    sb.ok(&seed, &["add", "-A"]);
    sb.ok(&seed, &["commit", "-q", "-m", "base"]);
    let root = sb.dir("");
    sb.ok(&root, &["clone", "-q", "--bare", "seed", "origin.git"]);
    sb.ok(&root, &["clone", "-q", "origin.git", "a"]);
    sb.ok(&root, &["clone", "-q", "origin.git", "b"]);
    let (a, b) = (sb.dir("a"), sb.dir("b"));

    write(&a, fx.file, &fx.ours());
    sb.ok(&a, &["commit", "-q", "-am", "a: add function"]);
    sb.ok(&a, &["push", "-q", "origin", "main"]);

    if with_yonk {
        // Git config isn't cloned; `.gitattributes` is. Register the driver.
        sb.yonk_setup(&b);
    }
    write(&b, fx.file, &fx.theirs());
    sb.ok(&b, &["commit", "-q", "-am", "b: add function"]);
    let out = sb.git(&b, &["pull", "--rebase", "origin", "main"]);
    (sb, b, out)
}

#[test]
fn pull_rebase_conflicts_without_yonk() {
    let (sb, b, out) = pull_rebase(&GO, false);
    assert!(!out.status.success(), "plain pull --rebase should conflict");
    assert!(read(&b, GO.file).contains("<<<<<<<"));
    assert!(git_path_exists(&sb, &b, "rebase-merge"));
}

#[test]
fn pull_rebase_succeeds_with_yonk() {
    let (sb, b, out) = pull_rebase(&GO, true);
    assert!(
        out.status.success(),
        "pull --rebase with yonk failed:\n{}",
        text(&out)
    );
    GO.assert_both_kept(&read(&b, GO.file));
    let log = sb.ok(&b, &["log", "--format=%s"]);
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        ["b: add function", "a: add function", "base"]
    );
    assert!(!git_path_exists(&sb, &b, "rebase-merge"));
    assert_clean_tree(&sb, &b);
}

// ---------------------------------------------------------------- git stash pop

/// Uncommitted `ours_add` is stashed, `theirs_add` is committed, then the
/// stash is popped back on top.
fn stash_pop(fx: &Fixture, with_yonk: bool) -> (Sandbox, PathBuf, Output) {
    let sb = Sandbox::new(&format!("stash-pop-{with_yonk}"));
    let dir = sb.init("repo");
    if with_yonk {
        sb.yonk_setup(&dir);
    }
    write(&dir, fx.file, fx.base);
    sb.ok(&dir, &["add", "-A"]);
    sb.ok(&dir, &["commit", "-q", "-m", "base"]);
    write(&dir, fx.file, &fx.ours());
    sb.ok(&dir, &["stash", "-q"]);
    assert_eq!(read(&dir, fx.file), fx.base);
    write(&dir, fx.file, &fx.theirs());
    sb.ok(&dir, &["commit", "-q", "-am", "add function"]);
    let out = sb.git(&dir, &["stash", "pop"]);
    (sb, dir, out)
}

#[test]
fn stash_pop_conflicts_without_yonk() {
    let (sb, dir, out) = stash_pop(&TS, false);
    assert!(!out.status.success(), "plain stash pop should conflict");
    assert!(read(&dir, TS.file).contains("<<<<<<<"));
    // On conflict git keeps the stash.
    assert_eq!(sb.ok(&dir, &["stash", "list"]).lines().count(), 1);
}

#[test]
fn stash_pop_succeeds_with_yonk() {
    let (sb, dir, out) = stash_pop(&TS, true);
    assert!(
        out.status.success(),
        "stash pop with yonk failed:\n{}",
        text(&out)
    );
    TS.assert_both_kept(&read(&dir, TS.file));
    // Popped and dropped; the change is back as an unstaged modification.
    assert_eq!(sb.ok(&dir, &["stash", "list"]), "");
    let status = sb.ok(&dir, &["status", "--porcelain"]);
    assert_eq!(status.trim_end(), format!(" M {}", TS.file));
}

#[test]
fn stash_pop_with_yonk_still_stops_on_a_real_conflict() {
    let sb = Sandbox::new("stash-pop-real");
    let dir = sb.init("repo");
    sb.yonk_setup(&dir);
    write(&dir, TS.file, TS.base);
    sb.ok(&dir, &["add", "-A"]);
    sb.ok(&dir, &["commit", "-q", "-m", "base"]);
    write(&dir, TS.file, &TS.edited(TS.base, 1));
    sb.ok(&dir, &["stash", "-q"]);
    write(&dir, TS.file, &TS.edited(TS.base, 2));
    sb.ok(&dir, &["commit", "-q", "-am", "edit add"]);
    let out = sb.git(&dir, &["stash", "pop"]);
    assert!(!out.status.success(), "real conflict must stop stash pop");
    assert!(read(&dir, TS.file).contains("<<<<<<<"));
    assert_eq!(sb.ok(&dir, &["stash", "list"]).lines().count(), 1);
}

// ---------------------------------------------------------------- jj rebase

fn find_jj() -> Option<OsString> {
    let jj = std::env::var_os("YONK_TEST_JJ")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "jj".into());
    let ok = Command::new(&jj)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    ok.then_some(jj)
}

/// `Some(jj)`, or `None` after printing a skip note; panics only when
/// `YONK_TEST_JJ_REQUIRED` asks for jj and it is missing.
fn jj_or_skip() -> Option<OsString> {
    let jj = find_jj();
    if jj.is_none() {
        let required =
            std::env::var_os("YONK_TEST_JJ_REQUIRED").is_some_and(|v| !v.is_empty() && v != "0");
        assert!(
            !required,
            "jj not found but YONK_TEST_JJ_REQUIRED is set (YONK_TEST_JJ={:?})",
            std::env::var_os("YONK_TEST_JJ")
        );
        eprintln!("skipping: jj is not installed (set YONK_TEST_JJ to a jj binary)");
    }
    jj
}

struct Jj<'a> {
    sb: &'a Sandbox,
    bin: OsString,
    repo: PathBuf,
}

impl Jj<'_> {
    fn run(&self, args: &[&str]) -> Output {
        self.sb
            .cmd(&self.bin, &self.repo)
            .args(args)
            .output()
            .expect("jj runs")
    }
    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(out.status.success(), "jj {args:?} failed:\n{}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
    /// Change ids of conflicted commits in `revset`.
    fn conflicts(&self, revset: &str) -> String {
        self.ok(&[
            "log",
            "--no-graph",
            "-r",
            &format!("conflicts() & ({revset})"),
            "-T",
            "change_id",
        ])
    }
}

/// base -> `left` (adds `ours_add`) and base -> `right` (adds `theirs_add`),
/// then `jj rebase -r right -d left`, which leaves `right` conflicted.
fn jj_rebased<'a>(sb: &'a Sandbox, bin: OsString, fx: &Fixture, edit: bool) -> Jj<'a> {
    let init = sb
        .cmd(&bin, &sb.root)
        .args(["git", "init", "repo"])
        .output()
        .expect("jj runs");
    assert!(init.status.success(), "jj git init:\n{}", text(&init));
    let jj = Jj {
        sb,
        bin,
        repo: sb.dir("repo"),
    };
    let (ours, theirs) = if edit {
        (fx.edited(&fx.ours(), 1), fx.edited(&fx.theirs(), 2))
    } else {
        (fx.ours(), fx.theirs())
    };
    write(&jj.repo, fx.file, fx.base);
    jj.ok(&["describe", "-m", "base"]);
    jj.ok(&["bookmark", "create", "base", "-r", "@"]);
    jj.ok(&["new", "base", "-m", "left"]);
    write(&jj.repo, fx.file, &ours);
    jj.ok(&["bookmark", "create", "left", "-r", "@"]);
    jj.ok(&["new", "base", "-m", "right"]);
    write(&jj.repo, fx.file, &theirs);
    jj.ok(&["bookmark", "create", "right", "-r", "@"]);
    // `-d` is spelled `-o/--onto` in newer jj but still accepted there.
    jj.ok(&["rebase", "-r", "right", "-d", "left"]);
    // jj's own line merge conflicts; @ is the rebased `right`.
    assert!(
        !jj.conflicts("@").trim().is_empty(),
        "jj's line merge should conflict"
    );
    jj
}

fn jj_setup(jj: &Jj) {
    let setup = jj
        .sb
        .cmd(env!("CARGO_BIN_EXE_yonk"), &jj.repo)
        .args(["setup", "--jj"])
        .output()
        .expect("yonk runs");
    assert!(setup.status.success(), "yonk setup --jj:\n{}", text(&setup));
}

#[test]
fn jj_rebase_then_resolve_with_yonk() {
    let Some(bin) = jj_or_skip() else { return };
    let sb = Sandbox::new("jj-rebase");
    let jj = jj_rebased(&sb, bin, &PY, false);
    jj_setup(&jj);
    jj.ok(&["resolve", "--tool", "yonk", PY.file]);
    PY.assert_both_kept(&read(&jj.repo, PY.file));
    assert_eq!(jj.conflicts("all()").trim(), "", "conflicts remain");
    // `right` sits on `left` now, and nothing else moved.
    let parent = jj.ok(&["log", "--no-graph", "-r", "@-", "-T", "description"]);
    assert_eq!(parent.trim(), "left");
}

#[test]
fn jj_rebase_with_yonk_still_reports_a_real_conflict() {
    let Some(bin) = jj_or_skip() else { return };
    let sb = Sandbox::new("jj-rebase-real");
    let jj = jj_rebased(&sb, bin, &PY, true);
    jj_setup(&jj);
    // Yonk exits 1 (a `merge-conflict-exit-codes` entry): jj keeps the markers
    // Yonk wrote and the commit stays conflicted.
    let _ = jj.run(&["resolve", "--tool", "yonk", PY.file]);
    assert!(
        !jj.conflicts("@").trim().is_empty(),
        "a real conflict must stay a conflict"
    );
}
