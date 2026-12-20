//! `yonk verify` end to end: the built binary against fixture repos per
//! language (the `yonk-core` entity-to-test map fixtures, copied into temp
//! git repos). Runners are replaced by shims on `PATH` that record their
//! arguments, so no toolchain or network is needed; Go also runs for real
//! when `go` is installed.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

struct Repo {
    dir: PathBuf,
    bin: PathBuf,
    log: PathBuf,
}

fn fixture(lang: &str) -> PathBuf {
    let core = test_support::manifest_dir()
        .join("../yonk-core/src/verify/fixtures")
        .join(lang);
    if core.is_dir() {
        return core;
    }
    // CLI-only fixtures, e.g. `go/collide`.
    test_support::manifest_dir()
        .join("tests/fixtures")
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

impl Repo {
    /// A git repo on branch `main` holding fixture `lang`, committed.
    fn new(lang: &str, name: &str) -> Repo {
        let base =
            std::env::temp_dir().join(format!("yonk-verify-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("repo");
        copy_dir(&fixture(lang), &dir);
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "init"]);
        let bin = base.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let log = base.join("runner.log");
        Repo { dir, bin, log }
    }

    /// Put a fake `program` first on PATH: it logs `program cwd args` and
    /// exits with `$FAKE_EXIT` (default 0).
    #[cfg(unix)]
    fn shim(&self, program: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = self.bin.join(program);
        let script = format!(
            "#!/bin/sh\necho \"{program} $(pwd) $*\" >> '{}'\nexit ${{FAKE_EXIT:-0}}\n",
            self.log.display()
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn runner_log(&self) -> Vec<String> {
        let dir = self.dir.canonicalize().unwrap();
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(|l| l.replace(&dir.display().to_string(), "<repo>"))
            .collect()
    }

    fn yonk_env(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let path = format!(
            "{}:{}",
            self.bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
        cmd.arg("verify")
            .args(args)
            .current_dir(&self.dir)
            .env("PATH", path)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE");
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.output().unwrap()
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.yonk_env(args, &[])
    }

    fn list(&self) -> Vec<String> {
        let out = self.yonk(&["--list"]);
        assert!(out.status.success(), "{}", stderr(&out));
        assert!(stderr(&out).contains("ran nothing: list only"));
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn json(&self) -> Value {
        let out = self.yonk(&["--json"]);
        assert!(out.status.success(), "{}", stderr(&out));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// Replace `from` with `to` in repo file `path`.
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
        if let Some(base) = self.dir.parent() {
            let _ = std::fs::remove_dir_all(base);
        }
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn typescript_lists_runs_and_reports_affected_tests() {
    let repo = Repo::new("ts", "ts");
    // Nothing changed yet.
    assert!(repo.list().is_empty());
    assert_eq!(repo.json()["mode"], "none");

    repo.edit("src/math.ts", "let r = 0;", "let r = 0 * 1;");
    assert_eq!(repo.list(), ["tests/fmt.spec.ts"]);

    let json = repo.json();
    assert_eq!(json["mode"], "selected");
    assert_eq!(json["head"], "worktree");
    assert_eq!(json["selected"], 1);
    assert_eq!(json["total_tests"], 6);
    assert_eq!(json["tests"][0]["framework"], "vitest");
    assert_eq!(json["tests"][0]["id"], "tests/fmt.spec.ts");
    assert_eq!(
        json["changed_entities"],
        serde_json::json!([{ "path": "src/math.ts", "entity": "mul" }])
    );

    #[cfg(unix)]
    {
        repo.shim("npx");
        let out = repo.yonk(&[]);
        assert!(out.status.success(), "{}", stderr(&out));
        assert_eq!(
            repo.runner_log(),
            ["npx <repo> --no-install vitest run tests/fmt.spec.ts"]
        );
        // A failing runner fails verify.
        let out = repo.yonk_env(&[], &[("FAKE_EXIT", "3")]);
        assert_eq!(out.status.code(), Some(1));
    }

    // An untracked new test is selected too.
    repo.write(
        "tests/new.test.ts",
        "import { add } from '../src/math';\ntest('n', () => add(1, 1));\n",
    );
    assert_eq!(repo.list(), ["tests/fmt.spec.ts", "tests/new.test.ts"]);
}

#[test]
fn typescript_types_only_change_runs_the_vitest_typecheck_file() {
    let repo = Repo::new("ts_projects", "ts-projects");
    // A signature change: only types notice it. The typecheck file is
    // selected with the runtime test, and both run in the Vitest package.
    repo.edit(
        "packages/lib/src/purry.ts",
        "x: number): number {\n  return fn(x);",
        "x: number): number | undefined {\n  return fn(x);",
    );
    assert_eq!(
        repo.list(),
        [
            "packages/lib/src/purry.test-d.ts",
            "packages/lib/src/purry.test.ts"
        ]
    );
    #[cfg(unix)]
    {
        repo.shim("npx");
        let out = repo.yonk(&[]);
        assert!(out.status.success(), "{}", stderr(&out));
        assert_eq!(
            repo.runner_log(),
            ["npx <repo>/packages/lib --no-install vitest run src/purry.test-d.ts src/purry.test.ts"]
        );
    }
}

#[test]
fn python_selects_through_reexports_and_conftest() {
    let repo = Repo::new("py", "py");
    repo.edit("app/core.py", "return \"shape\"", "return 'shape'");
    assert_eq!(repo.list(), ["tests/test_shape.py"]);
    repo.edit("app/core.py", "return PI * r * r", "return PI * r ** 2");
    assert_eq!(repo.list(), ["tests/test_area.py", "tests/test_shape.py"]);
    let json = repo.json();
    assert_eq!(json["mode"], "selected");
    assert!(json["tests"]
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["framework"] == "pytest"));

    #[cfg(unix)]
    {
        repo.shim("pytest");
        let out = repo.yonk(&[]);
        assert!(out.status.success(), "{}", stderr(&out));
        assert_eq!(
            repo.runner_log(),
            ["pytest <repo> tests/test_area.py tests/test_shape.py"]
        );
    }
}

#[test]
fn go_selects_packages_and_runs_go_test() {
    let repo = Repo::new("go", "go");
    repo.edit(
        "geom/scale.go",
        "return p.Scale(2)",
        "return p.Scale(1 + 1)",
    );
    assert_eq!(repo.list(), ["./render"]);
    let why = repo.yonk(&["--why", "./render"]);
    assert!(why.status.success(), "{}", stderr(&why));
    assert!(String::from_utf8(why.stdout)
        .unwrap()
        .contains("render/show_test.go:"));
    let json = repo.json();
    assert_eq!(json["tests"][0]["path"], "render/show_test.go");
    assert_eq!(json["tests"][0]["framework"], "go-test");

    #[cfg(unix)]
    {
        repo.shim("go");
        let out = repo.yonk(&[]);
        assert!(out.status.success(), "{}", stderr(&out));
        // `render` has an unselected test file: only the selected file's
        // functions run (bead yonk-85m.12).
        assert_eq!(
            repo.runner_log(),
            ["go <repo> test ./render -run ^(TestShow)$"]
        );
        std::fs::remove_file(repo.bin.join("go")).unwrap();
    }

    // For real, when Go is installed: a broken `Add` fails `geom`'s test.
    let has_go = Command::new("go")
        .arg("version")
        .output()
        .is_ok_and(|o| o.status.success());
    if has_go {
        let env = [("GOFLAGS", "-mod=mod"), ("GOPROXY", "off")];
        let out = repo.yonk_env(&[], &env);
        assert!(out.status.success(), "{}", stderr(&out));
        repo.edit("geom/geom.go", "a.X + b.X", "a.X - b.X");
        let out = repo.yonk_env(&[], &env);
        assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
        assert!(stderr(&out).contains("go test ./geom"), "{}", stderr(&out));
    }
}

#[test]
fn uncertainty_selects_the_full_suite() {
    let repo = Repo::new("ts", "full");
    // Code that reaches no test.
    repo.edit("src/greet.ts", "return 'other';", "return 'other!';");
    let json = repo.json();
    assert_eq!(json["mode"], "full");
    assert_eq!(json["reason"], "changed code reaches no test");
    assert_eq!(json["selected"], 6);
    git(&repo.dir, &["checkout", "-q", "--", "."]);

    // Config the map doesn't know.
    repo.edit("package.json", "^1.0.0", "^1.1.0");
    let json = repo.json();
    assert_eq!(json["mode"], "full");
    assert!(json["reason"].as_str().unwrap().contains("package.json"));
    assert_eq!(json["unmapped"], serde_json::json!(["package.json"]));
    assert_eq!(repo.list().len(), 6);
    #[cfg(unix)]
    {
        repo.shim("npx");
        assert!(repo.yonk(&[]).status.success());
        assert_eq!(repo.runner_log(), ["npx <repo> --no-install vitest run"]);
    }
    git(&repo.dir, &["checkout", "-q", "--", "."]);

    // A deleted source file.
    std::fs::remove_file(repo.dir.join("src/greet.ts")).unwrap();
    assert_eq!(repo.json()["mode"], "full");
    git(&repo.dir, &["checkout", "-q", "--", "."]);

    // Committed changes count too, against the merge base with main.
    git(&repo.dir, &["checkout", "-q", "-b", "feature"]);
    repo.edit("src/format.ts", "toUpperCase()", "toUpperCase() + ''");
    git(&repo.dir, &["commit", "-q", "-am", "shout"]);
    assert_eq!(repo.list(), ["tests/shout.test.ts"]);
    // Against itself, nothing changed.
    let out = repo.yonk(&["--base", "HEAD", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["mode"], "none");
}

#[test]
fn docs_only_changes_run_nothing() {
    let repo = Repo::new("py", "docs");
    repo.write("README.md", "# docs\n");
    let json = repo.json();
    assert_eq!(json["mode"], "none");
    assert_eq!(json["selected"], 0);
    #[cfg(unix)]
    {
        repo.shim("pytest");
        assert!(repo.yonk(&[]).status.success());
        assert!(repo.runner_log().is_empty());
    }
}

/// Bead yonk-3jnx: a change to `.gitignore` (at the root or nested) can't
/// change a test result, so it runs nothing instead of the full suite.
#[test]
fn gitignore_only_changes_run_nothing() {
    let repo = Repo::new("py", "gitignore");
    repo.write(".gitignore", "build/\n.venv/\n");
    repo.write("app/.gitignore", "*.log\n");
    let json = repo.json();
    assert_eq!(json["mode"], "none", "{json}");
    assert_eq!(json["selected"], 0);
    assert_eq!(json["unmapped"], serde_json::json!([]), "{json}");
    #[cfg(unix)]
    {
        repo.shim("pytest");
        assert!(repo.yonk(&[]).status.success());
        assert!(repo.runner_log().is_empty());
    }
}

/// Bead yonk-7n6r: dev tooling (`noxfile.py`, `benchmarks/`) that reaches
/// no test runs nothing instead of the full suite, unless a test names it;
/// shipped code that reaches no test still runs everything.
#[test]
fn unreachable_dev_tooling_runs_nothing() {
    let repo = Repo::new("py", "tooling");
    repo.write(
        "noxfile.py",
        "def tests(session):\n    session.run('pytest')\n",
    );
    repo.write("benchmarks/utils.py", "def timeit(f):\n    return f()\n");
    repo.write(
        "benchmarks/bench_core.py",
        "from benchmarks.utils import timeit\n\ndef bench():\n    return timeit(lambda: 1)\n",
    );
    repo.write("app/orphan.py", "def orphan():\n    return 1\n");
    git(&repo.dir, &["add", "-A"]);
    git(&repo.dir, &["commit", "-q", "-m", "tooling"]);

    // Each tooling change alone, and both together: nothing runs.
    for edits in [
        &[(
            "noxfile.py",
            "session.run('pytest')",
            "session.run('pytest', '-q')",
        )][..],
        &[("benchmarks/utils.py", "return f()", "return f() or 0")][..],
        &[
            (
                "noxfile.py",
                "session.run('pytest')",
                "session.run('pytest', '-x')",
            ),
            ("benchmarks/utils.py", "return f()", "return (f())"),
        ][..],
    ] {
        for (path, from, to) in edits {
            repo.edit(path, from, to);
        }
        let json = repo.json();
        assert_eq!(json["mode"], "none", "{edits:?}: {json}");
        assert_eq!(json["selected"], 0, "{edits:?}");
        assert!(
            json["reason"]
                .as_str()
                .unwrap()
                .starts_with("changed dev tooling reaches no test"),
            "{json}"
        );
        #[cfg(unix)]
        {
            repo.shim("pytest");
            let out = repo.yonk(&[]);
            assert!(out.status.success(), "{}", stderr(&out));
            assert!(repo.runner_log().is_empty(), "{edits:?}");
        }
        git(&repo.dir, &["checkout", "-q", "--", "."]);
    }

    // Tooling mixed with shipped code that reaches no test: full suite.
    repo.edit(
        "noxfile.py",
        "session.run('pytest')",
        "session.run('pytest', '-q')",
    );
    repo.edit("app/orphan.py", "return 1", "return 2");
    let json = repo.json();
    assert_eq!(json["mode"], "full");
    assert_eq!(json["reason"], "changed code reaches no test");
    git(&repo.dir, &["checkout", "-q", "--", "."]);

    // A deleted tooling file is unmapped: full suite.
    std::fs::remove_file(repo.dir.join("benchmarks/utils.py")).unwrap();
    assert_eq!(repo.json()["mode"], "full");
    git(&repo.dir, &["checkout", "-q", "--", "."]);

    // A conftest under a tooling dir is test setup (docs doctests): full.
    repo.write(
        "docs/conftest.py",
        "def pytest_configure(config):\n    pass\n",
    );
    git(&repo.dir, &["add", "-A"]);
    git(&repo.dir, &["commit", "-q", "-m", "docs conftest"]);
    repo.edit("docs/conftest.py", "pass", "return None");
    assert_eq!(repo.json()["mode"], "full");
    git(&repo.dir, &["checkout", "-q", "--", "."]);
    git(&repo.dir, &["reset", "-q", "--hard", "HEAD~1"]);

    // Any other code (a test, a conftest, a test helper, an untracked file)
    // that names the tooling might load it in a way the graph can't see:
    // full suite. Shelling out to `nox` counts as naming the noxfile.
    let untracked = "tests/helpers/run.py";
    repo.write(
        untracked,
        "import subprocess\nsubprocess.run(['nox', '-s', 'lint'])\n",
    );
    repo.edit(
        "noxfile.py",
        "session.run('pytest')",
        "session.run('pytest', '-q')",
    );
    assert_eq!(repo.json()["mode"], "full");
    std::fs::remove_file(repo.dir.join(untracked)).unwrap();
    git(&repo.dir, &["checkout", "-q", "--", "."]);
    for reader in [
        "tests/test_bench_smoke.py",
        "tests/conftest.py",
        "tests/helpers.py",
    ] {
        let old = std::fs::read_to_string(repo.dir.join(reader)).unwrap_or_default();
        repo.write(
            reader,
            &format!("{old}\nBENCH = 'benchmarks/bench_core.py'\n"),
        );
        git(&repo.dir, &["add", "-A"]);
        git(&repo.dir, &["commit", "-q", "-m", "name the benchmarks"]);
        repo.edit("benchmarks/utils.py", "return f()", "return f() or 0");
        let json = repo.json();
        assert_eq!(json["mode"], "full", "{reader}: {json}");
        assert_eq!(json["reason"], "changed code reaches no test", "{reader}");
        git(&repo.dir, &["checkout", "-q", "--", "."]);
        git(&repo.dir, &["reset", "-q", "--hard", "HEAD~1"]);
    }
}

/// Bead yonk-7go5: a file that merely mentions the tooling (packaging's
/// `tasks/asv_summary.py` prints "All benchmarks:") doesn't force the full
/// suite when its whole top-level directory is tooling no test reaches. It
/// does when a test reaches that directory, when the file is test code or a
/// root file, or when other code names the directory or the file in turn.
#[test]
fn tooling_mentioned_only_by_other_tooling_runs_nothing() {
    let repo = Repo::new("py", "tooldir");
    repo.write("benchmarks/utils.py", "def timeit(f):\n    return f()\n");
    repo.write(
        "tasks/asv_summary.py",
        "def summary(text):\n    return text.partition('All benchmarks:')[2]\n",
    );
    repo.write("tasks/paths.py", "ROOT = '.'\n");
    git(&repo.dir, &["add", "-A"]);
    git(&repo.dir, &["commit", "-q", "-m", "tooling"]);
    let bench_edit = || repo.edit("benchmarks/utils.py", "return f()", "return f() or 0");

    bench_edit();
    let json = repo.json();
    assert_eq!(json["mode"], "none", "{json}");
    assert_eq!(
        json["reason"],
        "changed dev tooling reaches no test: benchmarks/utils.py"
    );
    #[cfg(unix)]
    {
        repo.shim("pytest");
        let out = repo.yonk(&[]);
        assert!(out.status.success(), "{}", stderr(&out));
        assert!(repo.runner_log().is_empty());
    }
    git(&repo.dir, &["checkout", "-q", "--", "."]);

    // Each case adds one file, commits it, edits the benchmark and expects
    // the full suite.
    for (path, text) in [
        // A test reaches the mentioning file's directory.
        (
            "tests/test_tasks.py",
            "from tasks.paths import ROOT\n\ndef test_root():\n    assert ROOT\n",
        ),
        // Test code naming the tooling is never exempt, even unreached.
        ("tests/tools/bench.py", "B = 'benchmarks'\n"),
        ("tools/testing/bench.py", "B = 'benchmarks'\n"),
        // A root file naming it (may be a shipped single-module package).
        ("run_bench.py", "B = 'benchmarks'\n"),
        // A conftest in the directory is test setup.
        ("tasks/conftest.py", "B = 'benchmarks'\n"),
        // Shipped code names the directory that names the tooling.
        ("app/ops.py", "import tasks\n"),
        // ... or the mentioning file by its stem.
        ("app/ops.py", "RUN = 'python asv_summary.py'\n"),
        // ... or a second file in the directory that names the tooling.
        ("tasks/bench_report.py", "B = 'benchmarks'\n"),
        // A test the map finds by another naming scheme sits in it.
        (
            "tasks/report_test.py",
            "from benchmarks.utils import timeit\n",
        ),
        // Runner config names the directory, or collects doctests.
        (
            "package.json",
            "{\"scripts\": {\"pretest\": \"python tasks/paths.py\"}}\n",
        ),
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\naddopts = \"-p tasks.paths\"\n",
        ),
        ("setup.cfg", "[tool:pytest]\naddopts = --doctest-modules\n"),
    ] {
        repo.write(path, text);
        if path == "tasks/bench_report.py" {
            repo.write("app/ops.py", "RUN = 'bench_report'\n");
        }
        git(&repo.dir, &["add", "-A"]);
        git(&repo.dir, &["commit", "-q", "-m", "add"]);
        bench_edit();
        let json = repo.json();
        assert_eq!(json["mode"], "full", "{path}: {json}");
        git(&repo.dir, &["checkout", "-q", "--", "."]);
        git(&repo.dir, &["reset", "-q", "--hard", "HEAD~1"]);
    }

    // A chain of tooling directories, each named only by the next: exempt.
    repo.write("scripts/ci.py", "from tasks import asv_summary\n");
    git(&repo.dir, &["add", "-A"]);
    git(&repo.dir, &["commit", "-q", "-m", "chain"]);
    bench_edit();
    assert_eq!(repo.json()["mode"], "none");
    git(&repo.dir, &["checkout", "-q", "--", "."]);

    // Linter-only config naming the directory changes nothing.
    repo.write(
        "pyproject.toml",
        "[tool.ruff.lint.per-file-ignores]\n\"tasks/*.py\" = [\"T20\"]\n",
    );
    git(&repo.dir, &["add", "-A"]);
    git(&repo.dir, &["commit", "-q", "-m", "lint"]);
    bench_edit();
    assert_eq!(repo.json()["mode"], "none");
    git(&repo.dir, &["checkout", "-q", "--", "."]);

    // A chain longer than the cap runs the full suite.
    for (i, prev) in ["scripts", "d1", "d2", "d3"].iter().enumerate() {
        repo.write(&format!("d{}/x{i}.py", i + 1), &format!("P = '{prev}'\n"));
    }
    git(&repo.dir, &["add", "-A"]);
    git(&repo.dir, &["commit", "-q", "-m", "long chain"]);
    bench_edit();
    assert_eq!(repo.json()["mode"], "full");
    git(&repo.dir, &["checkout", "-q", "--", "."]);
}

/// Bead yonk-prwr: runner config that runs the original tooling from a test
/// run (a `pretest` hook running `nox`, a Makefile `test` target running
/// `benchmarks/`, `testpaths` listing `docs`) forces the full suite, as do
/// doctests; config that merely mentions the tooling (a `docs` extra, a
/// `bench` script, `.PHONY: docs`) still runs nothing.
#[test]
fn runner_config_running_the_tooling_runs_everything() {
    let repo = Repo::new("py", "runnercfg");
    repo.write(
        "noxfile.py",
        "def tests(session):\n    session.run('pytest')\n",
    );
    repo.write("benchmarks/utils.py", "def timeit(f):\n    return f()\n");
    repo.write("docs/conf.py", "project = 'p'\n");
    git(&repo.dir, &["add", "-A"]);
    git(&repo.dir, &["commit", "-q", "-m", "tooling"]);
    let edits: [(&str, &str, &str); 3] = [
        (
            "noxfile.py",
            "session.run('pytest')",
            "session.run('pytest', '-q')",
        ),
        ("benchmarks/utils.py", "return f()", "return f() or 0"),
        ("docs/conf.py", "'p'", "'q'"),
    ];

    // (config file, text, which edits must run the full suite)
    let cases: &[(&str, &str, [bool; 3])] = &[
        (
            "package.json",
            "{\"scripts\": {\"pretest\": \"nox -s prep\", \"test\": \"jest\"}}\n",
            [true, false, false],
        ),
        (
            "package.json",
            "{\"scripts\": {\"test\": \"npm run prep && jest\", \"prep\": \"node benchmarks/utils.js\"}}\n",
            [false, true, false],
        ),
        (
            "Makefile",
            "test: bench\n\tpytest\nbench:\n\tpython benchmarks/run.py\n",
            [false, true, false],
        ),
        (
            "justfile",
            "test:\n    nox -s tests\n",
            [true, false, false],
        ),
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\ntestpaths = [\"tests\", \"docs\"]\n",
            [false, false, true],
        ),
        (
            "tox.ini",
            "[testenv]\ncommands = python benchmarks/run.py\n",
            [false, true, false],
        ),
        // Doctests collect from the tooling itself.
        (
            "setup.cfg",
            "[tool:pytest]\naddopts = --doctest-modules\n",
            [true, true, true],
        ),
        // Mentions no test run reaches.
        (
            "package.json",
            "{\"name\": \"docs\", \"files\": [\"docs\"], \"devDependencies\": {\"nox\": \"1\"}, \"scripts\": {\"test\": \"jest\", \"docs\": \"typedoc docs\", \"bench\": \"node benchmarks/run.js\"}}\n",
            [false, false, false],
        ),
        (
            "Makefile",
            ".PHONY: test docs bench\nDOCS = docs\ntest:\n\tpytest\ndocs:\n\tsphinx-build $(DOCS)\nbench:\n\tnox -s bench\n",
            [false, false, false],
        ),
        (
            "pyproject.toml",
            "[project]\nname = \"p\"\n[project.optional-dependencies]\ndocs = [\"sphinx\"]\nbench = [\"pytest-benchmark\"]\n[tool.pytest.ini_options]\naddopts = \"--benchmark-skip\"\n",
            [false, false, false],
        ),
    ];
    for (path, text, want_full) in cases {
        repo.write(path, text);
        git(&repo.dir, &["add", "-A"]);
        git(&repo.dir, &["commit", "-q", "-m", "config"]);
        for ((file, from, to), full) in edits.iter().zip(want_full) {
            repo.edit(file, from, to);
            let json = repo.json();
            let want = if *full { "full" } else { "none" };
            assert_eq!(json["mode"], want, "{path} {text:?}, edit {file}: {json}");
            git(&repo.dir, &["checkout", "-q", "--", "."]);
        }
        git(&repo.dir, &["reset", "-q", "--hard", "HEAD~1"]);
    }
}

#[test]
fn bad_base_is_an_error() {
    let repo = Repo::new("py", "badbase");
    let out = repo.yonk(&["--base", "no-such-ref", "--list"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains("unknown base ref"),
        "{}",
        stderr(&out)
    );
}

/// Flaky tracking (bead `yonk-i17j`): each run records its outcome; a test
/// that flips on reruns of the same code is reported next to the selection
/// (stderr and the JSON `flaky` field), still runs, and still fails verify.
#[cfg(unix)]
#[test]
fn flaky_tests_are_recorded_reported_and_still_run() {
    let repo = Repo::new("py", "flaky");
    repo.shim("pytest");
    repo.edit("app/core.py", "return PI * r * r", "return PI * r ** 2");
    assert_eq!(repo.list(), ["tests/test_area.py"]);
    let history = repo.dir.join(".git/yonk/flaky-history.json");
    assert!(!history.exists());

    // Fail, pass, fail on the same code: two flips, flaky by default.
    for (i, code) in ["1", "0", "1"].into_iter().enumerate() {
        let out = repo.yonk_env(&[], &[("FAKE_EXIT", code)]);
        let want = if code == "0" { 0 } else { 1 };
        assert_eq!(out.status.code(), Some(want), "run {i}: {}", stderr(&out));
        assert!(
            !stderr(&out).contains("flaky:"),
            "run {i}: {}",
            stderr(&out)
        );
    }
    assert!(history.is_file(), "outcomes are recorded");

    // Now every mode reports it, and nothing drops it from the selection.
    let json = repo.json();
    assert_eq!(json["selected"], 1);
    assert_eq!(json["tests"][0]["id"], "tests/test_area.py");
    assert_eq!(
        json["flaky"],
        serde_json::json!([{ "id": "tests/test_area.py", "score": 1.0, "flips": 2, "reruns": 2 }])
    );
    let out = repo.yonk(&["--list"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "tests/test_area.py\n");
    let err = stderr(&out);
    assert!(
        err.contains("yonk verify: flaky: tests/test_area.py (flipped 2 of 2 unchanged reruns, score 1.00) (still run; a failure still counts)"),
        "{err}"
    );
    assert!(err.ends_with("ran nothing: list only\n"), "{err}");

    // A run warns, runs the flaky test, and its failure still fails verify.
    std::fs::remove_file(&repo.log).unwrap();
    let out = repo.yonk_env(&[], &[("FAKE_EXIT", "1")]);
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(err.contains("flaky: tests/test_area.py"), "{err}");
    assert!(
        err.contains("a failing run includes known flaky tests (tests/test_area.py)"),
        "{err}"
    );
    assert_eq!(repo.runner_log(), ["pytest <repo> tests/test_area.py"]);

    // A test that fails after a relevant change is not flaky for it: a new
    // fingerprint starts with no reruns.
    let other = Repo::new("py", "flaky-change");
    other.shim("pytest");
    other.edit("app/core.py", "return PI * r * r", "return PI * r ** 2");
    for (from, to, code) in [
        ("", "", "0"),
        ("r ** 2", "r ** 2 + 0", "1"),
        ("r ** 2 + 0", "r ** 2 + 0 + 0", "0"),
    ] {
        if !from.is_empty() {
            other.edit("app/core.py", from, to);
        }
        let out = other.yonk_env(&[], &[("FAKE_EXIT", code)]);
        assert!(!stderr(&out).contains("flaky:"), "{}", stderr(&out));
    }
    assert_eq!(other.json()["flaky"], serde_json::json!([]));
}

/// Go `-run` commands (bead `yonk-wl62`): the flaky history is kept per
/// selected test function (`./render#TestShow`), not per package, so a
/// subset run never shares a history with whole-package runs.
#[cfg(unix)]
#[test]
fn go_run_flaky_history_is_per_test_function() {
    let repo = Repo::new("go", "go-flaky");
    repo.shim("go");
    repo.edit(
        "geom/scale.go",
        "return p.Scale(2)",
        "return p.Scale(1 + 1)",
    );
    assert_eq!(repo.list(), ["./render"]);
    for (i, code) in ["1", "0", "1"].into_iter().enumerate() {
        let out = repo.yonk_env(&[], &[("FAKE_EXIT", code)]);
        let want = if code == "0" { 0 } else { 1 };
        assert_eq!(out.status.code(), Some(want), "run {i}: {}", stderr(&out));
    }
    assert_eq!(
        repo.runner_log(),
        ["go <repo> test ./render -run ^(TestShow)$"; 3]
    );
    let history: Value = serde_json::from_str(
        &std::fs::read_to_string(repo.dir.join(".git/yonk/flaky-history.json")).unwrap(),
    )
    .unwrap();
    let ids: Vec<&String> = history["tests"].as_object().unwrap().keys().collect();
    assert_eq!(ids, ["./render#TestShow"], "no package-level runs");

    let json = repo.json();
    assert_eq!(json["tests"][0]["id"], "./render");
    assert_eq!(
        json["flaky"],
        serde_json::json!([{ "id": "./render#TestShow", "score": 1.0, "flips": 2, "reruns": 2 }])
    );
    let out = repo.yonk_env(&[], &[("FAKE_EXIT", "1")]);
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(err.contains("flaky: ./render#TestShow"), "{err}");
    assert!(
        err.contains("a failing run includes known flaky tests (./render#TestShow)"),
        "{err}"
    );
}

#[test]
fn why_explains_selection_without_running_tests() {
    let repo = Repo::new("ts", "why");
    #[cfg(unix)]
    repo.shim("vitest");
    let test = "tests/fmt.spec.ts";
    let out = repo.yonk(&["--why", test]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(out.stdout, b"tests/fmt.spec.ts: not selected\n");

    repo.edit("src/math.ts", "let r = 0;", "let r = 1;");
    let out = repo.yonk(&["--why", test]);
    assert!(out.status.success(), "{}", stderr(&out));
    let chain = String::from_utf8(out.stdout).unwrap();
    assert!(chain.starts_with("src/math.ts:mul -> "), "{chain}");
    assert!(chain.contains(" -> tests/fmt.spec.ts:"), "{chain}");

    let out = repo.yonk(&["--why", test, "--json"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["why"], test);
    let paths = report["explanations"].as_array().unwrap();
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0]["test"]["path"], test);
    assert_eq!(paths[0]["hops"][0]["entity"], "mul");

    repo.edit("src/math.ts", "let r = 1;", "let r = 0;");
    repo.write("config.xyz", "changed");
    let out = repo.yonk(&["--why", test]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(String::from_utf8(out.stdout).unwrap().contains("mode full"));
    assert!(!repo.yonk(&["--why", "missing"]).status.success());
    assert!(!repo.yonk(&["--why", test, "--list"]).status.success());
    assert!(repo.runner_log().is_empty());
}

/// Colliding Go `-run` groups (bead `yonk-uqt1`): `./q` has a `TestC` that
/// is not selected, so `./p` and `./q` cannot share one `-run` command. Both
/// commands run (concurrently) and either failing fails verify.
#[cfg(unix)]
#[test]
fn go_colliding_run_groups_run_and_fail_together() {
    let repo = Repo::new("go/collide", "go-collide");
    repo.shim("go");
    repo.edit(
        "p/c_test.go",
        "TestC(t *testing.T) {}",
        "TestC(t *testing.T) { _ = 1 }",
    );
    repo.edit(
        "q/a_test.go",
        "TestA1(t *testing.T) {}",
        "TestA1(t *testing.T) { _ = 1 }",
    );
    let out = repo.yonk(&[]);
    assert!(out.status.success(), "{}", stderr(&out));
    let mut log = repo.runner_log();
    log.sort();
    assert_eq!(
        log,
        [
            "go <repo> test ./p -run ^(TestC)$",
            "go <repo> test ./q -run ^(TestA1|TestA2)$",
        ]
    );
    let out = repo.yonk_env(&[], &[("FAKE_EXIT", "1")]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(repo.runner_log().len(), 4);
}
