//! `yonk run -- <test command>` (bead yonk-5ns.18): compact test output.
//!
//! The recorded outputs in `tests/fixtures/run/` are real runs of cargo test,
//! pytest, go test (plain and `-v`), jest, vitest and `node --test`, one
//! passing and one failing each (absolute paths rewritten to `/work`). Each
//! test replays a fixture through `sh -c 'cat <file>; exit <code>'`, so the
//! whole binary is exercised: capture, recognition, output and exit code.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

fn fixture(name: &str) -> PathBuf {
    test_support::manifest_dir()
        .join("tests/fixtures/run")
        .join(name)
}

/// `yonk [args] run [run_args] -- sh -c 'cat <fixture>; exit <code>'`.
fn replay(name: &str, code: i32, run_args: &[&str]) -> Output {
    let script = format!("cat \"$0\"; exit {code}");
    let file = fixture(name);
    Command::new(env!("CARGO_BIN_EXE_yonk"))
        .arg("run")
        .args(run_args)
        .args(["--", "sh", "-c", &script])
        .arg(&file)
        .env_remove("YONK_AGENT")
        .output()
        .expect("run yonk")
}

fn json(name: &str, code: i32) -> Value {
    let o = replay(name, code, &["--json"]);
    assert_eq!(o.status.code(), Some(code), "{name}: exit code");
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!(
            "{name}: not JSON ({e}): {}",
            String::from_utf8_lossy(&o.stdout)
        )
    })
}

/// fixture, exit code, runner, passed, failed, skipped, failing tests and a
/// line each must show.
type Row = (
    &'static str,
    i32,
    &'static str,
    u64,
    u64,
    u64,
    &'static [(&'static str, &'static str)],
);

const ROWS: &[Row] = &[
    ("cargo-pass.txt", 0, "cargo", 301, 0, 1, &[]),
    (
        "cargo-fail.txt",
        101,
        "cargo",
        300,
        1,
        1,
        &[("tests::adds_negative", "left: -4")],
    ),
    ("pytest-pass.txt", 0, "pytest", 42, 0, 1, &[]),
    (
        "pytest-fail.txt",
        1,
        "pytest",
        40,
        2,
        1,
        &[
            (
                "test_calc.py::test_negative",
                "E       AssertionError: negative sums",
            ),
            (
                "test_calc.py::TestCart::test_total",
                "E       assert 3 == 4",
            ),
        ],
    ),
    ("go-pass.txt", 0, "go", 0, 0, 0, &[]),
    (
        "go-fail.txt",
        1,
        "go",
        0,
        2,
        0,
        &[
            (
                "TestAddNegative",
                "calc_test.go:15: Add(-2, -2) = -4, want -5",
            ),
            ("TestTable/two", "calc_test.go:23: got 4, want 5"),
        ],
    ),
    (
        "go-v-fail.txt",
        1,
        "go",
        2,
        2,
        1,
        &[
            (
                "TestAddNegative",
                "calc_test.go:15: Add(-2, -2) = -4, want -5",
            ),
            ("TestTable/two", "calc_test.go:23: got 4, want 5"),
        ],
    ),
    ("jest-pass.txt", 0, "jest", 6, 0, 1, &[]),
    (
        "jest-fail.txt",
        1,
        "jest",
        11,
        1,
        2,
        &[("add › adds negatives", "Received: -4")],
    ),
    ("vitest-pass.txt", 0, "vitest", 6, 0, 1, &[]),
    (
        "vitest-fail.txt",
        1,
        "vitest",
        11,
        1,
        2,
        &[(
            "calc.test.mjs > add > adds negatives",
            "AssertionError: expected -4 to be -5 // Object.is equality",
        )],
    ),
    ("node-pass.txt", 0, "node", 6, 0, 1, &[]),
    (
        "node-fail.txt",
        1,
        "node",
        5,
        1,
        1,
        &[("adds negatives", "-4 !== -5")],
    ),
];

#[test]
fn recognizers() {
    for &(file, code, runner, passed, failed, skipped, failures) in ROWS {
        let doc = json(file, code);
        assert_eq!(doc["schema"], "yonk/run", "{file}");
        assert_eq!(doc["runner"], runner, "{file}");
        assert_eq!(doc["exit_code"], code, "{file}");
        let n = |k: &str| doc[k].as_u64();
        assert_eq!(
            (n("passed"), n("failed"), n("skipped")),
            (Some(passed), Some(failed), Some(skipped)),
            "{file}"
        );
        let got = doc["failures"].as_array().unwrap();
        let names: Vec<&str> = got.iter().map(|f| f["name"].as_str().unwrap()).collect();
        let want: Vec<&str> = failures.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, want, "{file}");
        for (f, (name, line)) in got.iter().zip(failures) {
            let lines: Vec<&str> = f["lines"]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| l.as_str().unwrap())
                .collect();
            assert!(
                lines.iter().any(|l| l.contains(line)),
                "{file}: {name} lacks {line:?}: {lines:?}"
            );
            assert!(lines.len() <= 8, "{file}: {name}: {lines:?}");
        }
        // A recognized run with its failures named needs no tail.
        assert_eq!(doc["tail"].as_array().unwrap().len(), 0, "{file}");

        // The text form: the summary first, then each failure.
        let o = replay(file, code, &[]);
        let text = String::from_utf8_lossy(&o.stdout);
        let first = text.lines().next().unwrap_or("");
        let packages = match &doc["packages"] {
            Value::Null => String::new(),
            p => format!("  (packages: {} ok, {} failed)", p["ok"], p["failed"]),
        };
        assert_eq!(
            first,
            format!(
                "exit {code}  {runner}  {passed} passed, {failed} failed, {skipped} skipped{packages}"
            ),
            "{file}"
        );
        for (name, _) in failures {
            assert!(text.contains(&format!("FAIL {name}\n")), "{file}: {text}");
        }
    }
}

/// Plain `go test` names no passing test, so its summary counts the
/// packages (`ok` / `FAIL` lines) instead; `-v` names every test, so it
/// doesn't (bead yonk-shue).
#[test]
fn go_package_counts_without_verbose() {
    for (file, code, packages) in [
        (
            "go-pass.txt",
            0,
            serde_json::json!({ "ok": 1, "failed": 0 }),
        ),
        (
            "go-fail.txt",
            1,
            serde_json::json!({ "ok": 0, "failed": 1 }),
        ),
        ("go-v-fail.txt", 1, Value::Null),
    ] {
        assert_eq!(json(file, code)["packages"], packages, "{file}");
    }
    let o = replay("go-pass.txt", 0, &[]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert_eq!(
        text.lines().next(),
        Some("exit 0  go  0 passed, 0 failed, 0 skipped  (packages: 1 ok, 0 failed)"),
        "{text}"
    );
    // Other runners have no package counts.
    assert_eq!(json("cargo-pass.txt", 0)["packages"], Value::Null);
}

#[test]
fn exit_code_passthrough() {
    for code in [0, 1, 3, 101, 255] {
        let o = Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(["run", "--", "sh", "-c", &format!("echo out; exit {code}")])
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(code));
        let text = String::from_utf8_lossy(&o.stdout);
        assert!(text.starts_with(&format!("exit {code}  unknown")), "{text}");
    }
    // A recorded failing run keeps its code in both forms.
    assert_eq!(replay("cargo-fail.txt", 101, &[]).status.code(), Some(101));
    // Killed by a signal: 128 + the signal, never 0.
    let o = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["run", "--", "sh", "-c", "kill -9 $$"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(137));
    // A command that cannot start is yonk's error (2), not a pass.
    let o = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["run", "--json", "--", "/nonexistent/yonk-run-test"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    let doc: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(doc["schema"], "yonk/error");
}

#[test]
fn unknown_runner_tail() {
    let script =
        "i=0; while [ $i -lt 100 ]; do echo \"line $i\"; i=$((i+1)); done; echo boom >&2; exit 4";
    let o = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["run", "--", "sh", "-c", script])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(4));
    let text = String::from_utf8_lossy(&o.stdout);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "exit 4  unknown  101 lines of output");
    assert_eq!(lines[1], "--- last 40 of 101 lines");
    assert_eq!(lines.len(), 42, "{text}");
    assert_eq!(lines[2], "line 61");
    // stderr is captured too, so the error at the end is never lost.
    assert_eq!(lines[41], "boom");

    // --tail changes how much; JSON carries the same lines.
    let o = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["run", "--json", "--tail", "3", "--", "sh", "-c", script])
        .output()
        .unwrap();
    let doc: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(doc["runner"], "unknown");
    assert_eq!(doc["passed"], Value::Null);
    assert_eq!(
        doc["tail"],
        serde_json::json!(["line 98", "line 99", "boom"])
    );
    assert_eq!(doc["output_lines"], 101);

    // A known runner that failed without naming a test (a compile error)
    // also keeps the tail: a failure is never hidden.
    let script = "echo 'error[E0425]: cannot find value `x`'; echo 'error: could not compile `cr`'; echo 'test result: FAILED. 0 passed; 0 failed;'; exit 101";
    let o = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["run", "--", "sh", "-c", script])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(101));
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("error[E0425]"), "{text}");
}

#[test]
fn token_cut() {
    let raw = std::fs::metadata(fixture("cargo-fail.txt")).unwrap().len();
    let o = replay("cargo-fail.txt", 101, &[]);
    let out = o.stdout.len() as u64;
    assert!(
        out * 10 < raw,
        "{out} bytes of output is not under 10% of the {raw} raw bytes:\n{}",
        String::from_utf8_lossy(&o.stdout)
    );
    // And it still says what failed.
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("FAIL tests::adds_negative"), "{text}");
    assert!(text.contains("negative sums"), "{text}");
}

#[test]
fn budget_pages_the_output() {
    let o = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["--budget", "10", "run", "--", "sh", "-c"])
        .arg("i=0; while [ $i -lt 30 ]; do echo \"line $i\"; i=$((i+1)); done; exit 5")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(5));
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("... truncated,"), "{text}");
    assert!(text.contains("--cursor "), "{text}");
}
