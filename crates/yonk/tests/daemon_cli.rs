//! `yonk daemon` end to end: a real daemon on a fixture repo answers
//! `yonk verify --list` exactly as the cold path does, rebuilds after edits
//! and branch switches, and anything wrong with it falls back to a cold run.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime};

fn fixture(lang: &str) -> PathBuf {
    test_support::manifest_dir()
        .join("../yonk-core/src/verify/fixtures")
        .join(lang)
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dest = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &dest);
        } else {
            std::fs::copy(entry.path(), dest).unwrap();
        }
    }
}

fn git(dir: &Path, args: &[&str]) {
    let st = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c"])
        .arg("commit.gpgsign=false")
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .expect("git is installed");
    assert!(st.success(), "git {args:?} failed");
}

/// Set every worktree file's mtime an hour back, so the daemon's snapshot
/// is not racy and its map can be reused.
fn backdate(dir: &Path) {
    let past = SystemTime::now() - Duration::from_secs(3600);
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if entry.file_name() == ".git" {
            continue;
        }
        if path.is_dir() {
            backdate(&path);
        } else {
            let f = std::fs::File::options().write(true).open(&path).unwrap();
            f.set_modified(past).unwrap();
        }
    }
}

struct Repo {
    dir: PathBuf,
    daemon: Option<Child>,
}

/// One `--list` answer: stdout lines, the summary line, and how it was served.
#[derive(Debug)]
struct Answer {
    ids: Vec<String>,
    summary: String,
    served: Option<String>,
    /// The flaky warnings (`yonk verify: flaky: ...` lines), in order.
    flaky: Vec<String>,
}

impl Repo {
    fn new(lang: &str, name: &str) -> Repo {
        let base =
            std::env::temp_dir().join(format!("yonk-daemon-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("repo");
        copy_dir(&fixture(lang), &dir);
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "init"]);
        Repo { dir, daemon: None }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
        cmd.args(args)
            .current_dir(&self.dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("YONK_NO_DAEMON");
        cmd
    }

    fn sock(&self) -> PathBuf {
        self.dir.join(".git/yonk/daemon.sock")
    }

    fn start(&mut self) {
        let child = self
            .cmd(&["daemon", "--idle-timeout", "120"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        self.daemon = Some(child);
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if self.status() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("daemon did not come up");
    }

    fn status(&self) -> bool {
        self.cmd(&["daemon", "--status"])
            .output()
            .unwrap()
            .status
            .success()
    }

    fn stop(&mut self) {
        let out = self.cmd(&["daemon", "--stop"]).output().unwrap();
        assert!(out.status.success());
        if let Some(mut child) = self.daemon.take() {
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                if child.try_wait().unwrap().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("daemon did not exit on --stop");
        }
    }

    fn answer(&self, cold: bool) -> Answer {
        let mut cmd = self.cmd(&["verify", "--list"]);
        if cold {
            cmd.env("YONK_NO_DAEMON", "1");
        }
        let out: Output = cmd.output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{err}");
        assert!(err.contains("ran nothing: list only"), "{err}");
        Answer {
            ids: String::from_utf8(out.stdout)
                .unwrap()
                .lines()
                .map(str::to_string)
                .collect(),
            summary: err.lines().next().unwrap_or_default().to_string(),
            served: err
                .lines()
                .find_map(|l| l.strip_prefix("yonk verify: answered by yonk daemon (map "))
                .map(|s| s.trim_end_matches(')').to_string()),
            flaky: err
                .lines()
                .filter(|l| l.starts_with("yonk verify: flaky: "))
                .map(str::to_string)
                .collect(),
        }
    }

    /// The daemon's answer, asserted equal to the cold one. Returns the ids
    /// and whether the daemon reused its map.
    fn warm_matches_cold(&self) -> (Vec<String>, String) {
        let warm = self.answer(false);
        let cold = self.answer(true);
        assert_eq!(cold.served, None);
        let served = warm.served.clone().expect("the daemon answered");
        assert_eq!(warm.ids, cold.ids);
        assert_eq!(warm.summary, cold.summary);
        assert_eq!(warm.flaky, cold.flaky);
        (warm.ids, served)
    }

    fn edit(&self, path: &str, from: &str, to: &str) {
        let full = self.dir.join(path);
        let text = std::fs::read_to_string(&full).unwrap();
        assert!(text.contains(from), "{path} lacks {from:?}");
        std::fs::write(full, text.replacen(from, to, 1)).unwrap();
    }

    fn write(&self, path: &str, text: &str) {
        let full = self.dir.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        if let Some(mut child) = self.daemon.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(base) = self.dir.parent() {
            let _ = std::fs::remove_dir_all(base);
        }
    }
}

#[test]
fn answers_match_the_cold_path() {
    for lang in ["ts", "py", "go"] {
        let mut repo = Repo::new(lang, &format!("match-{lang}"));
        repo.start();
        // Unchanged worktree.
        assert!(repo.warm_matches_cold().0.is_empty(), "{lang}");
        match lang {
            "ts" => {
                repo.edit("src/math.ts", "let r = 0;", "let r = 0 * 1;");
                assert_eq!(repo.warm_matches_cold().0, ["tests/fmt.spec.ts"]);
                repo.write(
                    "tests/new.test.ts",
                    "import { add } from '../src/math';\ntest('n', () => add(1, 1));\n",
                );
                assert_eq!(
                    repo.warm_matches_cold().0,
                    ["tests/fmt.spec.ts", "tests/new.test.ts"]
                );
                // Config the map doesn't know: full suite, both ways.
                repo.edit("package.json", "^1.0.0", "^1.1.0");
                assert_eq!(repo.warm_matches_cold().0.len(), 7);
            }
            "py" => {
                repo.edit("app/core.py", "return PI * r * r", "return PI * r ** 2");
                assert_eq!(repo.warm_matches_cold().0, ["tests/test_area.py"]);
                repo.write("README.md", "# docs\n");
                repo.warm_matches_cold();
            }
            _ => {
                repo.edit(
                    "geom/scale.go",
                    "return p.Scale(2)",
                    "return p.Scale(1 + 1)",
                );
                assert_eq!(repo.warm_matches_cold().0, ["./render"]);
            }
        }
        repo.stop();
        assert!(!repo.status());
        assert!(!repo.sock().exists());
    }
}

#[test]
fn reuses_its_map_and_rebuilds_after_edits_and_branch_switches() {
    let mut repo = Repo::new("ts", "branch");
    // A branch that adds a test of `add` and changes `mul`.
    git(&repo.dir, &["checkout", "-q", "-b", "other"]);
    repo.write(
        "tests/extra.test.ts",
        "import { add } from '../src/math';\ntest('x', () => add(2, 2));\n",
    );
    git(&repo.dir, &["add", "-A"]);
    git(&repo.dir, &["commit", "-q", "-m", "extra"]);
    git(&repo.dir, &["checkout", "-q", "main"]);
    repo.edit("src/math.ts", "let r = 0;", "let r = 0 * 1;");
    backdate(&repo.dir);
    repo.start();

    let (ids, _) = repo.warm_matches_cold();
    assert_eq!(ids, ["tests/fmt.spec.ts"]);
    // Nothing changed since: the warm map is reused.
    let (again, served) = repo.warm_matches_cold();
    assert_eq!(again, ids);
    assert_eq!(served, "reused");

    // An edit (same size) invalidates it.
    repo.edit("src/math.ts", "a + b", "b + a");
    let (ids, served) = repo.warm_matches_cold();
    assert_eq!(served, "rebuilt");
    assert_eq!(
        ids,
        [
            "tests/add.test.ts",
            "tests/calc.test.ts",
            "tests/fmt.spec.ts"
        ]
    );
    git(&repo.dir, &["checkout", "-q", "--", "."]);

    // Switch branch: the stale map must not answer.
    backdate(&repo.dir);
    assert_eq!(repo.warm_matches_cold().0, Vec::<String>::new());
    assert_eq!(repo.warm_matches_cold().1, "reused");
    git(&repo.dir, &["checkout", "-q", "other"]);
    let (ids, served) = repo.warm_matches_cold();
    assert_eq!(served, "rebuilt");
    assert!(ids.contains(&"tests/extra.test.ts".to_string()), "{ids:?}");

    // And back: the new test is gone again.
    backdate(&repo.dir);
    assert_eq!(repo.warm_matches_cold().1, "rebuilt");
    assert_eq!(repo.warm_matches_cold().1, "reused");
    git(&repo.dir, &["checkout", "-q", "main"]);
    let (ids, served) = repo.warm_matches_cold();
    assert_eq!(served, "rebuilt");
    assert!(ids.is_empty(), "{ids:?}");
}

#[test]
fn a_missing_or_dead_daemon_falls_back_to_a_cold_run() {
    let mut repo = Repo::new("py", "fallback");
    repo.edit("app/core.py", "return PI * r * r", "return PI * r ** 2");
    let cold = repo.answer(true);
    // No daemon at all.
    let none = repo.answer(false);
    assert_eq!(none.served, None);
    assert_eq!(none.ids, cold.ids);
    // A leftover socket file nobody listens on.
    std::fs::create_dir_all(repo.sock().parent().unwrap()).unwrap();
    std::fs::write(repo.sock(), "").unwrap();
    let dead = repo.answer(false);
    assert_eq!(dead.served, None);
    assert_eq!(dead.ids, cold.ids);
    // A new daemon replaces the leftover and serves.
    repo.start();
    assert_eq!(repo.answer(false).ids, cold.ids);
    assert!(repo.answer(false).served.is_some());
    // A second daemon refuses to start over a live one.
    let out = repo.cmd(&["daemon"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("already running"));
    // Removing the socket makes the daemon exit; verify goes cold.
    std::fs::remove_file(repo.sock()).unwrap();
    let mut child = repo.daemon.take().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "daemon outlived its socket");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(repo.answer(false).served, None);
}

#[test]
fn detach_starts_a_background_daemon() {
    let mut repo = Repo::new("go", "detach");
    let out = repo
        .cmd(&["daemon", "--detach", "--idle-timeout", "60"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(repo.status());
    assert!(repo.answer(false).served.is_some());
    repo.stop();
    // It answers the stop before it exits, which takes a while on a busy machine.
    let deadline = Instant::now() + Duration::from_secs(10);
    while repo.status() {
        assert!(Instant::now() < deadline, "daemon outlived its stop");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A flaky history where `ids` each flipped twice in three unchanged runs.
fn flaky_history(ids: &[&str]) -> String {
    let runs = r#"{"last_seen":3,"runs":[{"outcome":"fail","fingerprint":"f"},{"outcome":"pass","fingerprint":"f"},{"outcome":"fail","fingerprint":"f"}]}"#;
    let tests: Vec<String> = ids.iter().map(|id| format!("{id:?}:{runs}")).collect();
    format!(
        r#"{{"version":1,"clock":3,"tests":{{{}}}}}"#,
        tests.join(",")
    )
}

/// Bead `yonk-6z6q`: the warm `--list` path reports the per-function
/// flakiness of Go `-run` commands (`./render#TestShow`) exactly as the
/// cold path does, and nothing for functions or packages it doesn't run.
#[test]
fn warm_list_reports_per_function_go_flakiness() {
    let mut repo = Repo::new("go", "flaky-go");
    repo.edit(
        "geom/scale.go",
        "return p.Scale(2)",
        "return p.Scale(1 + 1)",
    );
    repo.write(
        ".git/yonk/flaky-history.json",
        &flaky_history(&["./render#TestShow", "./render#TestOther", "./geom"]),
    );
    repo.start();
    let warm = repo.answer(false);
    assert!(warm.served.is_some(), "the daemon answered");
    assert_eq!(warm.ids, ["./render"]);
    assert_eq!(
        warm.flaky,
        ["yonk verify: flaky: ./render#TestShow (flipped 2 of 2 unchanged reruns, score 1.00) (still run; a failure still counts)"]
    );
    let (_, served) = repo.warm_matches_cold();
    assert!(!served.is_empty());

    // A package-level flaky id still reports through the daemon.
    repo.write(
        ".git/yonk/flaky-history.json",
        &flaky_history(&["./render", "./render#TestShow"]),
    );
    let warm = repo.answer(false);
    assert!(warm.served.is_some(), "the daemon answered");
    assert_eq!(warm.flaky.len(), 2, "{:?}", warm.flaky);
    assert!(
        warm.flaky[0].contains("flaky: ./render "),
        "{:?}",
        warm.flaky
    );
    assert!(
        warm.flaky[1].contains("flaky: ./render#TestShow "),
        "{:?}",
        warm.flaky
    );
    repo.warm_matches_cold();
    repo.stop();
}
