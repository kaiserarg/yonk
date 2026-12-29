//! `yonk verify --learn` end to end (bead `yonk-z9wn5.2`): the built binary
//! against fixture repos, with shims on `PATH` for the test runners. Go and
//! pytest also run for real when they are installed.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};
use test_support::TempDir;

/// In the shims' output and environment: must never be in a report.
const MARKER: &str = "s3cret-marker";

struct Repo {
    dir: PathBuf,
    base: TempDir,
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
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c"])
        .arg("commit.gpgsign=false")
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .expect("git is installed");
    assert!(status.success(), "git {args:?} failed");
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

impl Repo {
    /// The `yonk-core` entity-to-test map fixture `lang`, committed on `main`.
    fn new(lang: &str) -> Repo {
        let base = TempDir::new("verify-learn");
        let dir = base.join("repo");
        let fixtures = test_support::manifest_dir().join("../yonk-core/src/verify/fixtures");
        copy_dir(&fixtures.join(lang), &dir);
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "init"]);
        std::fs::create_dir_all(base.join("bin")).unwrap();
        Repo { dir, base }
    }

    /// The Python fixture with an edit that selects `tests/test_area.py` only,
    /// and a pytest shim.
    fn python() -> Repo {
        let repo = Repo::new("py");
        repo.edit("app/core.py", "return PI * r * r", "return PI * r ** 2");
        // `$SELECTED` and `$REST` say how each half ends: `ok`, a failing
        // test file, or an exit status without a summary. `$WHOLE` is for the
        // whole suite, by default as its halves. `$FOUND` is what it collects.
        repo.shim(
            "pytest",
            r#"case "$*" in
  *--collect-only*)
    for f in ${FOUND:-tests/test_area.py tests/test_ring.py}; do echo "$f::test_x"; done
    exit 0;;
  *--ignore*) how="${REST:-ok}";;
  *tests/*) how="${SELECTED:-ok}";;
  *) how="${WHOLE:-${REST:-${SELECTED:-ok}}}";;
esac
echo "source code: $MARKER"
case "$how" in
  ok) exit 0;;
  [0-9]*) exit "$how";;
esac
echo "=========== short test summary info ==========="
echo "FAILED $how::test_x - AssertionError: $MARKER"
exit 1"#,
        );
        repo
    }

    /// A fake `program` that logs `program args`, then runs `body`. The report
    /// rounds to milliseconds, so a runner that ends at once could count as 0
    /// seconds: the sleep gives every run a time that can't round to 0.
    fn shim(&self, program: &str, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = self.base.join("bin").join(program);
        let log = self.base.join("runner.log");
        let script = format!(
            "#!/bin/sh\necho \"{program} $*\" >> '{}'\nsleep 0.005\n{body}\n",
            log.display()
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// The commands run so far, and forget them.
    fn log(&self) -> Vec<String> {
        let path = self.base.join("runner.log");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(path);
        text.lines().map(str::to_string).collect()
    }

    fn edit(&self, path: &str, from: &str, to: &str) {
        let full = self.dir.join(path);
        let text = std::fs::read_to_string(&full).unwrap();
        assert!(text.contains(from), "{path} lacks {from:?}");
        std::fs::write(full, text.replacen(from, to, 1)).unwrap();
    }

    fn yonk(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let path = std::env::var("PATH").unwrap_or_default();
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .arg("verify")
            .args(args)
            .current_dir(&self.dir)
            .env("PATH", format!("{}:{path}", self.base.join("bin").display()))
            .env("MARKER", MARKER)
            .env_remove("GITHUB_STEP_SUMMARY")
            .env_remove("PYTEST_ADDOPTS")
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    /// Run `--learn --report`: the exit status, the report (checked against
    /// its schema) and the Markdown.
    fn learn(&self, env: &[(&str, &str)]) -> (Option<i32>, Value, String) {
        let file = self.base.join("report.json");
        let _ = std::fs::remove_file(&file);
        let out = self.yonk(&["--learn", "--report", file.to_str().unwrap()], env);
        let text = std::fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("no report: {e}\n{}", stderr(&out)));
        assert!(!text.contains(MARKER), "{text}");
        let report: Value = serde_json::from_str(&text).unwrap();
        check_schema(&report);
        (out.status.code(), report, stdout(&out))
    }
}

/// Validate against `schemas/files/verify-learn.schema.json`, with the
/// keywords of `json_schemas.rs` that it uses.
fn check_schema(report: &Value) {
    let path = test_support::manifest_dir().join("../../schemas/files/verify-learn.schema.json");
    let schema: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut errors = Vec::new();
    validate(&schema, &schema, report, "$", &mut errors);
    assert!(errors.is_empty(), "{errors:?}\n{report:#}");
}

fn validate(root: &Value, schema: &Value, value: &Value, at: &str, errors: &mut Vec<String>) {
    for (keyword, want) in schema.as_object().unwrap() {
        let ok = match keyword.as_str() {
            "$schema" | "$defs" | "title" | "description" | "schema_version" => true,
            "$ref" => {
                let name = want.as_str().unwrap().strip_prefix("#/$defs/").unwrap();
                validate(root, &root["$defs"][name], value, at, errors);
                true
            }
            "type" => {
                let is = |t: &Value| match t.as_str().unwrap() {
                    "object" => value.is_object(),
                    "array" => value.is_array(),
                    "string" => value.is_string(),
                    "null" => value.is_null(),
                    "integer" => value.is_u64() || value.is_i64(),
                    "number" => value.is_number(),
                    t => panic!("unsupported type {t}"),
                };
                want.as_array().map_or_else(|| is(want), |ts| ts.iter().any(is))
            }
            "const" => value == want,
            "enum" => want.as_array().unwrap().contains(value),
            "minimum" => value.as_f64() >= want.as_f64(),
            "required" => want
                .as_array()
                .unwrap()
                .iter()
                .all(|k| value.get(k.as_str().unwrap()).is_some()),
            "properties" => {
                for (key, v) in value.as_object().unwrap() {
                    if let Some(s) = want.get(key) {
                        validate(root, s, v, &format!("{at}.{key}"), errors);
                    }
                }
                true
            }
            "additionalProperties" => {
                assert_eq!(want, &json!(false));
                let known = schema["properties"].as_object().unwrap();
                value.as_object().unwrap().keys().all(|k| known.contains_key(k))
            }
            "items" => {
                for v in value.as_array().unwrap() {
                    validate(root, want, v, &format!("{at}[]"), errors);
                }
                true
            }
            k => panic!("unsupported keyword {k}"),
        };
        if !ok {
            errors.push(format!("{at}: {keyword} {want} does not allow {value}"));
        }
    }
}

fn miss(id: Option<&str>, runner: &str) -> Value {
    json!([{ "id": id, "runner": runner, "dir": "." }])
}

fn seconds(report: &Value, part: &str) -> f64 {
    report[format!("{part}_seconds")].as_f64().unwrap()
}

const SELECTED: &str = "pytest tests/test_area.py";
const COLLECT: &str = "pytest --collect-only --verbosity=-1";
const WHOLE: &str = "pytest -rfE";
const REST: &str = "pytest -rfE --ignore=tests/test_area.py";

#[test]
fn all_pass_runs_the_selection_then_the_rest() {
    let repo = Repo::python();
    let (code, report, text) = repo.learn(&[]);
    assert_eq!(code, Some(0));
    assert_eq!(repo.log(), [COLLECT, SELECTED, REST]);
    assert_eq!(seconds(&report, "rerun"), 0.0);
    assert_eq!(report["mode"], "selected");
    assert_eq!(report["selected"], 1);
    assert_eq!(report["total_tests"], 4);
    assert_eq!(report["head"].as_str().unwrap().len(), 40);
    assert_eq!(report["missed"], json!([]));
    assert_eq!(report["flaky"], json!([]));
    assert_eq!(seconds(&report, "unattributed"), 0.0);
    assert!(text.contains("The full suite passed"), "{text}");
    assert!(text.contains("would have missed no failure"), "{text}");
    // The shims take a few milliseconds, less than Yonk itself, so its own
    // time is a loss, and it says so.
    if seconds(&report, "yonk") > seconds(&report, "skipped") {
        assert_eq!(seconds(&report, "saved"), 0.0);
        assert!(seconds(&report, "slower") > 0.0);
        assert!(text.contains("would have been slower"), "{text}");
    }
    // pytest finds nothing without the selected files: no failure.
    let (code, report, _) = repo.learn(&[("REST", "5")]);
    assert_eq!((code, &report["missed"]), (Some(0), &json!([])));
}

#[test]
fn skipped_time_is_a_saving() {
    let repo = Repo::python();
    // Longer than the plan can take, and only outside the selection.
    repo.shim("pytest", r#"case "$*" in *--collect-only*) echo tests/test_area.py::test_x;; *--ignore*) sleep 4;; esac"#);
    let (code, report, text) = repo.learn(&[]);
    assert_eq!(code, Some(0));
    assert!(seconds(&report, "skipped") >= 4.0, "{report:#}");
    assert!(seconds(&report, "selected") < seconds(&report, "skipped"));
    let saved = seconds(&report, "skipped") - seconds(&report, "yonk");
    assert!((seconds(&report, "saved") - saved.max(0.0)).abs() < 0.002);
    assert!(saved < 0.0 || text.contains("would have saved about"), "{text}");
}

#[test]
fn a_failure_inside_the_selection_is_not_a_miss() {
    let repo = Repo::python();
    let (code, report, text) = repo.learn(&[("SELECTED", "tests/test_area.py")]);
    assert_eq!(code, Some(1));
    // The rest runs all the same, and then the whole suite has the last word.
    assert_eq!(repo.log(), [COLLECT, SELECTED, REST, WHOLE]);
    assert!(seconds(&report, "rerun") > 0.0);
    assert_eq!(report["missed"], json!([]));
    assert!(text.contains("The full suite **failed**"), "{text}");
}

#[test]
fn the_whole_suite_decides_when_a_part_of_it_fails() {
    let repo = Repo::python();
    // A test that needs the others to have run, in either half.
    // Outside the selection it stays a miss: it could be intermittent.
    let ring = "tests/test_ring.py";
    for (half, missed) in [
        (("SELECTED", "tests/test_area.py"), json!([])),
        (("REST", ring), miss(Some(ring), "pytest")),
    ] {
        let (code, report, text) = repo.learn(&[half, ("WHOLE", "ok")]);
        assert_eq!(code, Some(0), "{text}");
        assert_eq!(repo.log(), [COLLECT, SELECTED, REST, WHOLE]);
        assert_eq!(report["missed"], missed);
        assert!(seconds(&report, "rerun") > 0.0);
        assert!(text.contains("The full suite passed"), "{text}");
        assert!(text.contains("**passed as a whole**"), "{text}");
        let outside = half.0 == "REST";
        assert_eq!(text.contains("would have missed no failure"), !outside, "{text}");
        assert_eq!(text.contains("seen when a part"), outside, "{text}");
    }
    // A failure only the whole suite shows is outside the selection too.
    let env = [("SELECTED", "1"), ("WHOLE", "tests/test_ring.py")];
    let (code, report, _) = repo.learn(&env);
    assert_eq!(code, Some(1));
    assert_eq!(report["missed"], miss(Some("tests/test_ring.py"), "pytest"));
}

/// The selection passes by itself, so `yonk verify` would have been green, but
/// with the other tests the selected one fails too.
#[test]
fn a_selected_test_that_fails_only_with_the_others_is_missed() {
    let repo = Repo::python();
    let (area, ring) = ("tests/test_area.py", "tests/test_ring.py");
    let entry = |id: &str| json!({ "id": id, "runner": "pytest", "dir": "." });
    let env = [("REST", ring), ("SELECTED", "ok"), ("WHOLE", area)];
    let (code, report, text) = repo.learn(&env);
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(repo.log(), [COLLECT, SELECTED, REST, WHOLE]);
    assert_eq!(report["missed"], json!([entry(area), entry(ring)]));
    assert_eq!(report["flaky"], json!([]));
    assert!(text.contains("- `tests/test_area.py` (pytest)"), "{text}");

    // Pass, then fail on the same code: the other one is now known flaky,
    // which must not hide this one.
    for env in [&[][..], &[("REST", ring)]] {
        repo.learn(env);
    }
    let (code, report, text) = repo.learn(&env);
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(report["missed"], json!([entry(area)]));
    assert_eq!(report["flaky"], json!([entry(ring)]));
    assert!(text.contains("- `tests/test_area.py` (pytest)"), "{text}");

    // If the selection fails by itself, it has shown the failure.
    let (code, report, _) = repo.learn(&[("SELECTED", area), ("WHOLE", area)]);
    assert_eq!(code, Some(1));
    assert_eq!(report["missed"], json!([]));
}

#[test]
fn a_possible_miss_stays_when_the_whole_suite_passes() {
    let repo = Repo::python();
    let (code, report, text) = repo.learn(&[("REST", "3"), ("WHOLE", "ok")]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(repo.log(), [COLLECT, SELECTED, REST, WHOLE]);
    assert_eq!(report["missed"], miss(None, "pytest"));
    assert!(text.contains("possible miss"), "{text}");
    assert!(!text.contains("would have missed no failure"), "{text}");
}

#[test]
fn a_selected_file_pytest_would_not_run_keeps_the_suite_whole() {
    let repo = Repo::python();
    // Deselected or outside `testpaths`: running it by name fails.
    let env = [("FOUND", "tests/test_ring.py"), ("SELECTED", "5"), ("WHOLE", "ok")];
    let (code, report, text) = repo.learn(&env);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(repo.log(), [COLLECT, WHOLE]);
    assert!(seconds(&report, "unattributed") > 0.0);
    for part in ["selected", "skipped", "saved"] {
        assert_eq!(seconds(&report, part), 0.0, "{part}");
    }
    assert!(text.contains("The full suite passed"), "{text}");
}

/// The exit status is that of a plain `pytest`, whatever its configuration
/// leaves out.
#[test]
fn pytest_configuration_is_respected_for_real() {
    let has_pytest = Command::new("pytest").arg("--version").output();
    if !has_pytest.is_ok_and(|o| o.status.success()) {
        eprintln!("skipped: pytest is not installed");
        return;
    }
    let core = "def f():\n    return 1\n";
    let uses = "import os, sys\nsys.path.insert(0, os.getcwd())\nimport pytest\nfrom core import f\n\n";
    let slow = format!("{uses}@pytest.mark.slow\ndef test_f():\n    assert f() == 3\n");
    let fails = format!("{uses}def test_f():\n    assert f() == 3\n");
    let passes = format!("{uses}def test_f():\n    assert f() == 2\n");
    let markers = "[pytest]\nmarkers = slow\n";
    for (name, ini, selected, text, unattributed) in [
        ("deselected", "addopts = -q -m \"not slow\"\n", "tests/test_core.py", &slow, true),
        ("outside testpaths", "testpaths = tests\n", "integration/test_core.py", &fails, true),
        ("split", "addopts = -v --color=yes\n", "tests/test_core.py", &passes, false),
        ("failing", "", "tests/test_core.py", &fails, false),
    ] {
        let base = TempDir::new("verify-learn-pytest");
        let repo = Repo { dir: base.join("repo"), base };
        for dir in ["tests", "integration"] {
            std::fs::create_dir_all(repo.dir.join(dir)).unwrap();
        }
        let write = |path: &str, text: &str| std::fs::write(repo.dir.join(path), text).unwrap();
        write("core.py", core);
        write("pytest.ini", &format!("{markers}{ini}"));
        write(selected, text);
        write("tests/test_other.py", "def test_other():\n    pass\n");
        write(".gitignore", "__pycache__\n.pytest_cache\n");
        git(&repo.dir, &["init", "-q", "-b", "main"]);
        git(&repo.dir, &["add", "-A"]);
        git(&repo.dir, &["commit", "-q", "-m", "init"]);
        repo.edit("core.py", "return 1", "return 2");
        let mut plain = Command::new("pytest");
        let plain = plain.current_dir(&repo.dir).env_remove("PYTEST_ADDOPTS").output();
        let want = plain.unwrap().status.code();
        assert_eq!(want, Some(i32::from(name == "failing")), "{name}");
        let (code, report, text) = repo.learn(&[]);
        assert_eq!(code, want, "{name}: {text}");
        assert_eq!(report["mode"], "selected", "{name}: {report:#}");
        assert_eq!(report["selected"], 1, "{name}");
        assert_eq!(report["missed"], json!([]), "{name}");
        assert_eq!(seconds(&report, "unattributed") > 0.0, unattributed, "{name}");
        let verdict = if want == Some(0) { "suite passed" } else { "suite **failed**" };
        assert!(text.contains(verdict), "{name}: {text}");
    }
}

#[test]
fn a_failure_outside_the_selection_is_missed() {
    let repo = Repo::python();
    let (code, report, text) = repo.learn(&[("REST", "tests/test_ring.py")]);
    assert_eq!(code, Some(1));
    assert_eq!(report["missed"], miss(Some("tests/test_ring.py"), "pytest"));
    assert_eq!(report["flaky"], json!([]));
    assert!(text.contains("- `tests/test_ring.py` (pytest)"), "{text}");
}

#[test]
fn a_known_flaky_failure_is_not_a_miss_but_still_fails() {
    let repo = Repo::python();
    let flip = [("REST", "tests/test_ring.py")];
    // Fail, pass, fail on the same code makes it flaky, for the next run.
    for env in [&flip[..], &[], &flip] {
        let (code, report, _) = repo.learn(env);
        assert_eq!(code, Some(if env.is_empty() { 0 } else { 1 }));
        assert_eq!(report["flaky"], json!([]));
    }
    let (code, report, text) = repo.learn(&flip);
    assert_eq!(code, Some(1));
    assert_eq!(report["missed"], json!([]));
    assert_eq!(report["flaky"], miss(Some("tests/test_ring.py"), "pytest"));
    assert!(text.contains("known to be flaky"), "{text}");
    // Still listed when the whole suite then passes.
    let (code, report, text) = repo.learn(&[flip[0], ("WHOLE", "ok")]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(report["missed"], json!([]));
    assert_eq!(report["flaky"], miss(Some("tests/test_ring.py"), "pytest"));
    assert!(!text.contains("would have missed no failure"), "{text}");
}

#[test]
fn a_failure_without_a_test_is_a_possible_miss() {
    let repo = Repo::python();
    // An internal error of pytest, and one that says it is dying of a signal.
    for status in ["3", "1", "139"] {
        let (code, report, text) = repo.learn(&[("REST", status)]);
        assert_eq!(code, Some(1), "{status}");
        assert_eq!(report["missed"], miss(None, "pytest"), "{status}");
        assert!(text.contains("possible miss"), "{text}");
    }
}

#[test]
fn a_missing_runner_is_reported_as_a_failure() {
    let repo = Repo::python();
    // A PATH with git only.
    let bin = repo.base.join("only-git");
    std::fs::create_dir_all(&bin).unwrap();
    let find = Command::new("sh").args(["-c", "command -v git"]).output();
    let git = stdout(&find.unwrap());
    std::os::unix::fs::symlink(git.trim(), bin.join("git")).unwrap();
    let (code, report, _) = repo.learn(&[("PATH", bin.to_str().unwrap())]);
    assert_eq!(code, Some(1));
    assert_eq!(report["missed"], miss(None, "pytest"));
    assert!(repo.log().is_empty());
}

#[test]
fn a_full_plan_saves_nothing() {
    let repo = Repo::python();
    std::fs::write(repo.dir.join("pyproject.toml"), "[project]\nname = \"x\"\n").unwrap();
    for (env, want) in [(&[][..], 0), (&[("SELECTED", "tests/test_ring.py")][..], 1)] {
        let (code, report, _) = repo.learn(env);
        assert_eq!(code, Some(want));
        assert_eq!(repo.log(), ["pytest "]);
        assert_eq!(report["mode"], "full");
        assert_eq!(report["selected"], report["total_tests"]);
        assert!(report["reason"].as_str().unwrap().contains("pyproject.toml"));
        assert_eq!(seconds(&report, "skipped"), 0.0);
        assert_eq!(seconds(&report, "saved"), 0.0);
        assert_eq!(seconds(&report, "slower"), seconds(&report, "yonk"));
        // It would have run every test.
        assert_eq!(report["missed"], json!([]));
    }
}

#[test]
fn a_docs_change_would_have_skipped_everything() {
    let repo = Repo::python();
    git(&repo.dir, &["checkout", "-q", "--", "."]);
    std::fs::write(repo.dir.join("README.md"), "hi\n").unwrap();
    let (code, report, _) = repo.learn(&[("REST", "tests/test_ring.py")]);
    assert_eq!(code, Some(1));
    assert_eq!(repo.log(), ["pytest -rfE"]);
    assert_eq!(report["mode"], "none");
    assert_eq!(report["selected"], 0);
    assert_eq!(seconds(&report, "selected"), 0.0);
    assert_eq!(report["missed"], miss(Some("tests/test_ring.py"), "pytest"));
}

#[test]
fn a_coverage_gate_keeps_the_suite_whole() {
    let repo = Repo::python();
    let config = "[tool.coverage.report]\nfail_under = 90\n";
    std::fs::write(repo.dir.join("pyproject.toml"), config).unwrap();
    git(&repo.dir, &["add", "pyproject.toml"]);
    git(&repo.dir, &["commit", "-q", "-m", "gate"]);
    // Which half fails is known from the test's name.
    for (failing, missed) in [
        ("tests/test_area.py", json!([])),
        ("tests/test_ring.py", miss(Some("tests/test_ring.py"), "pytest")),
        ("1", miss(None, "pytest")),
    ] {
        let (code, report, _) = repo.learn(&[("REST", failing)]);
        assert_eq!(code, Some(1));
        assert_eq!(repo.log(), [WHOLE]);
        assert_eq!(report["mode"], "selected");
        assert_eq!(report["missed"], missed, "{failing}");
        assert!(seconds(&report, "unattributed") > 0.0);
        for part in ["selected", "skipped", "saved"] {
            assert_eq!(seconds(&report, part), 0.0, "{part}");
        }
    }
}

#[test]
fn dry_run_runs_nothing_and_other_modes_are_refused() {
    let repo = Repo::python();
    let out = repo.yonk(&["--learn", "--dry-run"], &[]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "tests/test_area.py\n");
    assert!(stderr(&out).contains("ran nothing"), "{}", stderr(&out));
    for args in [
        &["--learn", "--list"][..],
        &["--learn", "--json"],
        &["--learn", "--history", "3"],
        &["--report", "x.json"],
    ] {
        assert!(!repo.yonk(args, &[]).status.success(), "{args:?}");
    }
    assert!(repo.log().is_empty());
}

#[test]
fn the_step_summary_is_appended_to() {
    let repo = Repo::python();
    let summary = repo.base.join("summary.md");
    std::fs::write(&summary, "before\n").unwrap();
    let env = [("GITHUB_STEP_SUMMARY", summary.to_str().unwrap())];
    let (_, _, text) = repo.learn(&env);
    let written = std::fs::read_to_string(&summary).unwrap();
    let markdown = &text[text.find("### yonk verify --learn").unwrap()..];
    assert_eq!(written, format!("before\n{markdown}"));

    // One that can't be written is only a warning; a report is an error.
    let nowhere = repo.base.join("no/such/dir");
    let nowhere = nowhere.to_str().unwrap();
    let out = repo.yonk(&["--learn"], &[("GITHUB_STEP_SUMMARY", nowhere)]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stderr(&out).contains("GITHUB_STEP_SUMMARY"));
    let out = repo.yonk(&["--learn", "--report", nowhere], &[]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("writing the report"));
}

/// The TypeScript fixture on `runner` (`jest` or `vitest`), with an edit that
/// selects `tests/fmt.spec.ts` only and a test file the map doesn't know. The
/// `npx` shim lists the files of `$FOUND`, and its result file has
/// `tests/own.jest.js` with `$STATUS`. Run by name, `tests/fmt.spec.ts` fails
/// unless it is in `$FOUND`, as for a file the configuration excludes.
fn javascript(runner: &str) -> Repo {
    let repo = Repo::new("ts");
    for entry in std::fs::read_dir(&repo.dir).unwrap() {
        let path = entry.unwrap().path();
        if path.to_string_lossy().contains("vitest.config") {
            std::fs::remove_file(path).unwrap();
        }
    }
    let package = json!({ "name": "x", "devDependencies": { runner: "*" } });
    std::fs::write(repo.dir.join("package.json"), package.to_string()).unwrap();
    std::fs::write(repo.dir.join("tests/own.jest.js"), "").unwrap();
    git(&repo.dir, &["add", "-A"]);
    git(&repo.dir, &["commit", "-q", "-m", runner]);
    repo.edit("src/math.ts", "let r = 0;", "let r = 0 * 1;");
    repo.shim(
        "npx",
        r#"out=
for a in "$@"; do case "$a" in
  --listTests)
    sep=; printf '['
    for f in $FOUND; do printf '%s"%s"' "$sep" "$PWD/$f"; sep=,; done
    echo ']'; exit 0;;
  --filesOnly)
    sep=; echo '['
    for f in $FOUND; do echo "$sep{\"file\": \"$PWD/$f\"}"; sep=,; done
    echo ']'; exit 0;;
  --outputFile=*|--outputFile.json=*) out="${a#*=}";;
esac; done
if [ -z "$out" ]; then
  case "$FOUND" in *fmt.spec.ts*) exit 0;; *) echo "No tests found"; exit 1;; esac
fi
echo "{\"testResults\":[{\"name\":\"$PWD/tests/own.jest.js\",\"status\":\"$STATUS\",\"message\":\"$MARKER\"}]}" > "$out"
[ "$STATUS" = passed ]"#,
    );
    repo
}

const JS_FILES: &str = "tests/fmt.spec.ts tests/own.jest.js";

#[test]
fn jest_and_vitest_split_what_they_find_themselves() {
    for (runner, selected) in [
        ("jest", "npx --no-install jest --runTestsByPath tests/fmt.spec.ts"),
        ("vitest", "npx --no-install vitest run tests/fmt.spec.ts"),
    ] {
        let repo = javascript(runner);
        let own = repo.dir.canonicalize().unwrap().join("tests/own.jest.js");
        let rest_end = match runner {
            "jest" => format!(" --runTestsByPath {}", own.display()),
            _ => " --exclude tests/fmt.spec.ts --passWithNoTests".into(),
        };
        for (status, code, missed) in [
            ("passed", 0, json!([])),
            ("failed", 1, miss(Some("tests/own.jest.js"), runner)),
        ] {
            let (got, report, _) = repo.learn(&[("STATUS", status), ("FOUND", JS_FILES)]);
            assert_eq!(report["mode"], "selected", "{report:#}");
            assert_eq!(got, Some(code));
            assert_eq!(report["missed"], missed);
            assert_eq!(seconds(&report, "unattributed"), 0.0);
            let log = repo.log();
            // The listing, the two parts, and the whole after a failure.
            assert_eq!(log.len(), 3 + code as usize, "{log:?}");
            assert_eq!(log[1], selected);
            assert!(log[2].ends_with(&rest_end), "{log:?}");
        }
    }
}

#[test]
fn a_selected_file_jest_or_vitest_excludes_keeps_the_suite_whole() {
    for runner in ["jest", "vitest"] {
        let repo = javascript(runner);
        let env = [("STATUS", "passed"), ("FOUND", "tests/own.jest.js")];
        let (code, report, text) = repo.learn(&env);
        assert_eq!(code, Some(0), "{runner}: {text}");
        assert_eq!(report["mode"], "selected", "{report:#}");
        assert_eq!(report["missed"], json!([]));
        assert!(seconds(&report, "unattributed") > 0.0);
        assert_eq!(seconds(&report, "saved"), 0.0);
        assert!(text.contains("The full suite passed"), "{text}");
        let log = repo.log();
        assert_eq!(log.len(), 2, "{log:?}");
        assert!(!log[1].contains("fmt.spec.ts"), "{log:?}");
    }
}

#[test]
fn go_splits_packages_and_functions_for_real() {
    let has_go = Command::new("go").arg("version").output();
    if !has_go.is_ok_and(|o| o.status.success()) {
        eprintln!("skipped: go is not installed");
        return;
    }
    let env = [("GOFLAGS", "-mod=mod"), ("GOPROXY", "off")];
    let repo = Repo::new("go");
    // Selects one function of `./render`, which has other test files.
    repo.edit("geom/scale.go", "return p.Scale(2)", "return p.Scale(1 + 1)");
    let (code, report, text) = repo.learn(&env);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(report["mode"], "selected");
    assert_eq!(report["missed"], json!([]));
    assert_eq!(seconds(&report, "unattributed"), 0.0);
    assert!(seconds(&report, "skipped") > 0.0);

    // A failing test the map can't connect to the edit.
    let broken = "package geom\n\nimport \"testing\"\n\nfunc TestBroken(t *testing.T) { t.Fatal(\"s3cret-marker\") }\n";
    std::fs::write(repo.dir.join("geom/broken_test.go"), broken).unwrap();
    git(&repo.dir, &["add", "geom/broken_test.go"]);
    git(&repo.dir, &["commit", "-q", "-m", "broken"]);
    let (code, report, text) = repo.learn(&env);
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(report["missed"], miss(Some("./geom"), "go"), "{text}");
}
