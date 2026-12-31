//! Turns a failed test run's output into the tests that can be run again, so
//! the queue can rerun only those instead of the whole suite.
//!
//! The answer is the complete list or a [`CantTell`], never part of one: a
//! rerun of part of the failures can pass while the batch is still broken.
//! What the output can't show stays with the caller: whether the run was
//! stopped (pass `timed_out`), whether `lines` is the whole output (a log
//! that lost its start may have lost a runner's failures), and the targets
//! `cargo test` without `--no-fail-fast` never ran.
//!
//! Test output is untrusted. Every string returned is data for one argument
//! of a runner, never text for a shell: none is empty, starts with `-` or
//! holds a control character. A runner may still read it as a pattern
//! (`go test -run` takes a regexp: quote it; give jest `--runTestsByPath`).
//!
//! ```
//! use yonk_core::queue::failing::{failing, Rerun};
//!
//! let output = "=== short test summary info ===\n\
//!     FAILED t.py::test_x[a b] - assert 1 == 2\n\
//!     1 failed, 2 passed in 0.01s\n";
//! let lines: Vec<&str> = output.lines().collect();
//! assert_eq!(
//!     failing(&lines, false),
//!     Ok(vec![Rerun::Pytest("t.py::test_x[a b]".into())])
//! );
//! ```

use crate::test_output::{counts, number, pytest_summary, rule_title};
use std::{collections::HashSet, fmt};

/// Most tests worth running again; more is no longer cheap.
pub const MAX_TESTS: usize = 200;
/// The same for whole test files.
pub const MAX_FILES: usize = 50;

/// One thing to run again.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Rerun {
    /// A pytest node id, `path::Class::test[param]`.
    Pytest(String),
    /// A test file pytest failed to collect.
    PytestFile(String),
    /// A jest test file, as jest printed it.
    Jest(String),
    /// A vitest test file.
    Vitest(String),
    /// A top-level Go test of a package.
    Go { package: String, test: String },
    /// A libtest name and the `cargo test` arguments that select its target,
    /// such as `["-p", "a", "--test", "it"]`.
    Cargo { target: Vec<String>, test: String },
}

impl Rerun {
    fn is_file(&self) -> bool {
        matches!(
            self,
            Rerun::PytestFile(_) | Rerun::Jest(_) | Rerun::Vitest(_)
        )
    }

    fn arguments(&self) -> Vec<&str> {
        match self {
            Rerun::Pytest(s) | Rerun::PytestFile(s) | Rerun::Jest(s) | Rerun::Vitest(s) => {
                vec![s]
            }
            Rerun::Go { package, test } => vec![package, test],
            // The target's flags were checked when they were read.
            Rerun::Cargo { test, .. } => vec![test],
        }
    }
}

/// Why the output does not give the complete list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CantTell {
    /// The run was stopped by a time limit.
    TimedOut,
    /// The runner stopped before running every test.
    Stopped,
    /// A run has no summary, or not a whole one.
    Cut,
    /// No runner we can rerun tests of printed a summary.
    Unrecognized,
    /// A run failed outside the runners we can rerun tests of.
    Unsupported,
    /// The runs that can be read name no failing test.
    NoFailure,
    /// Fewer names than the summary counts.
    Missing,
    /// A failure that no test, file or target can be named for.
    Unattributed,
    /// A name that is not safe or not clear enough to run.
    BadName,
    /// More than [`MAX_TESTS`] tests or [`MAX_FILES`] files.
    TooMany,
}

impl fmt::Display for CantTell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CantTell::TimedOut => f.write_str("the run was stopped by a timeout"),
            CantTell::Stopped => f.write_str("the runner stopped before running every test"),
            CantTell::Cut => f.write_str("a test run has no whole summary"),
            CantTell::Unrecognized => f.write_str("the test runner was not recognized"),
            CantTell::Unsupported => f.write_str("tests of this runner can't be run one by one"),
            CantTell::NoFailure => f.write_str("the output names no failing test"),
            CantTell::Missing => f.write_str("fewer tests are named than failed"),
            CantTell::Unattributed => {
                f.write_str("a failure belongs to no test, file or target we can name")
            }
            CantTell::BadName => f.write_str("a test name is not safe to run"),
            CantTell::TooMany => {
                write!(f, "more than {MAX_TESTS} tests or {MAX_FILES} files failed")
            }
        }
    }
}

impl std::error::Error for CantTell {}

/// What one runner's lines gave: whether it saw a whole run, and the failures.
type Found = Result<(bool, Vec<Rerun>), CantTell>;

/// Everything to run again after a failed run that printed `lines`, stripped
/// of ANSI codes. `timed_out` says that the caller stopped the run.
pub fn failing(lines: &[&str], timed_out: bool) -> Result<Vec<Rerun>, CantTell> {
    if timed_out || lines.iter().any(|l| says_timeout(l)) {
        return Err(CantTell::TimedOut);
    }
    if lines.iter().any(|l| node_failed(l)) {
        return Err(CantTell::Unsupported);
    }
    let mut seen = false;
    let mut all = Vec::new();
    for runner in [cargo, pytest, jest, vitest, go] {
        let (ran, found) = runner(lines)?;
        seen |= ran;
        all.extend(found);
    }
    let mut once = HashSet::new();
    all.retain(|r| once.insert(r.clone()));
    if all.is_empty() {
        return Err(if seen {
            CantTell::NoFailure
        } else {
            CantTell::Unrecognized
        });
    }
    if !all.iter().flat_map(Rerun::arguments).all(safe) {
        return Err(CantTell::BadName);
    }
    let files = all.iter().filter(|r| r.is_file()).count();
    if files > MAX_FILES || all.len() - files > MAX_TESTS {
        return Err(CantTell::TooMany);
    }
    Ok(all)
}

/// Whether a string can be one argument of a runner.
fn safe(s: &str) -> bool {
    // U+FFFD stands for bytes we could not read, so the name is not the name.
    let bad = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{fffd}');
    !s.is_empty() && !s.starts_with('-') && !s.contains(bad)
}

/// A runner's own sign that it killed the run.
fn says_timeout(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("panic: test timed out after")
        || (t.starts_with("++++") && t.ends_with("++++") && t.contains(" Timeout "))
}

/// `node --test` failures, which we have no way to run one by one.
fn node_failed(line: &str) -> bool {
    let failed = |n: &str| number(n.trim()).is_some_and(|n| n > 0);
    let excused = |r: &str| r.contains(" # TODO") || r.contains(" # SKIP");
    line.strip_prefix("# fail ").is_some_and(failed)
        || line.strip_prefix("# cancelled ").is_some_and(failed)
        || line
            .trim_start()
            .strip_prefix("not ok ")
            .is_some_and(|r| !excused(r))
}

// --- cargo test --------------------------------------------------------------

/// One binary at a time: `running N tests`, the `failures:` list, `test
/// result:`, then cargo's `to rerun pass` line, which names the target.
fn cargo(lines: &[&str]) -> Found {
    let mut found = Vec::new();
    let mut seen = false;
    // A binary that has started and printed no result.
    let mut open = false;
    let mut start = 0;
    // The failures of the last result, waiting for their target.
    let mut waiting: Option<Vec<&str>> = None;
    let mut targets = 0u64;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if t.starts_with("error: could not compile") {
            return Err(CantTell::Unattributed);
        }
        if cargo_start(t) {
            if waiting.is_some() {
                return Err(CantTell::Unattributed);
            }
            open = true;
        } else if let Some(result) = t.strip_prefix("test result: ") {
            if waiting.is_some() {
                return Err(CantTell::Unattributed);
            }
            seen = true;
            open = false;
            let failed = counts(result, &["failed"])[0];
            if failed > 0 {
                let names = cargo_names(&lines[start..i]);
                let unique: HashSet<&str> = names.iter().copied().collect();
                if (unique.len() as u64) < failed {
                    return Err(CantTell::Missing);
                }
                waiting = Some(names);
            } else if !result.starts_with("ok") {
                return Err(CantTell::Unattributed);
            }
            start = i + 1;
        } else if let Some(args) = ["error: test failed", "error: doctest failed"]
            .iter()
            .find_map(|p| t.strip_prefix(p))
        {
            let names = waiting.take().ok_or(CantTell::Unattributed)?;
            let target = args
                .strip_prefix(", to rerun pass `")
                .and_then(|a| a.strip_suffix('`'))
                .and_then(cargo_target)
                .ok_or(CantTell::Unattributed)?;
            targets += 1;
            found.extend(names.iter().map(|n| Rerun::Cargo {
                target: target.clone(),
                test: (*n).to_string(),
            }));
        } else if let Some(n) = t
            .strip_prefix("error: ")
            .and_then(|r| r.strip_suffix(" targets failed:"))
        {
            if number(n) != Some(targets) {
                return Err(CantTell::Unattributed);
            }
        }
    }
    if waiting.is_some() {
        return Err(CantTell::Unattributed);
    }
    if open {
        return Err(CantTell::Cut);
    }
    Ok((seen, found))
}

/// `running 3 tests`, or cargo's line before a binary starts.
fn cargo_start(t: &str) -> bool {
    let running = t.strip_prefix("running ").is_some_and(|r| {
        r.strip_suffix(" tests")
            .or_else(|| r.strip_suffix(" test"))
            .is_some_and(|n| number(n).is_some())
    });
    running
        || t.starts_with("Running unittests ")
        || (t.starts_with("Running ") && t.contains(".rs (") && t.ends_with(')'))
        || t.starts_with("Doc-tests ")
}

/// The indented names under the last `failures:` of a binary's output.
fn cargo_names<'a>(lines: &[&'a str]) -> Vec<&'a str> {
    let Some(at) = lines.iter().rposition(|l| l.trim_end() == "failures:") else {
        return Vec::new();
    };
    lines[at + 1..]
        .iter()
        .map_while(|l| l.strip_prefix("    "))
        .collect()
}

/// `-p a --test it` as arguments, if it is a target selection and no more.
fn cargo_target(args: &str) -> Option<Vec<String>> {
    let words: Vec<&str> = args.split(' ').collect();
    let mut rest = words.as_slice();
    if let ["-p", package, tail @ ..] = rest {
        if !safe(package) {
            return None;
        }
        rest = tail;
    }
    let ok = match rest {
        ["--lib" | "--doc"] => true,
        ["--bin" | "--test" | "--example" | "--bench", name] => safe(name),
        _ => false,
    };
    ok.then(|| words.iter().map(|w| w.to_string()).collect())
}

// --- pytest ------------------------------------------------------------------

/// Each run ends with its summary line and names its failures in the `short
/// test summary info` section before it.
fn pytest(lines: &[&str]) -> Found {
    let mut found = Vec::new();
    let mut seen = false;
    let mut start = 0;
    for (end, line) in lines.iter().enumerate() {
        if !pytest_summary(line) {
            continue;
        }
        seen = true;
        pytest_run(&lines[start..end], line, &mut found)?;
        start = end + 1;
    }
    let unfinished = lines[start..].iter().any(|l| {
        matches!(
            rule_title(l, '='),
            Some("test session starts" | "FAILURES" | "ERRORS" | "short test summary info")
        )
    });
    if unfinished {
        return Err(CantTell::Cut);
    }
    Ok((seen, found))
}

fn pytest_run(run: &[&str], summary: &str, found: &mut Vec<Rerun>) -> Result<(), CantTell> {
    let sessions = run
        .iter()
        .filter(|l| rule_title(l, '=') == Some("test session starts"))
        .count();
    if sessions > 1 {
        return Err(CantTell::Cut);
    }
    let banner = |l: &&str| l.starts_with("!!!");
    if run
        .iter()
        .filter(|l| banner(l))
        .any(|l| l.contains("stopping after") || l.contains("KeyboardInterrupt"))
    {
        return Err(CantTell::Stopped);
    }
    if run.iter().any(|l| l.starts_with("INTERNALERROR>")) {
        return Err(CantTell::Unattributed);
    }
    let c = counts(
        summary.trim().trim_matches('='),
        &["failed", "error", "errors"],
    );
    let failed = c[0].saturating_add(c[1]).saturating_add(c[2]);
    let section = run
        .iter()
        .rposition(|l| rule_title(l, '=') == Some("short test summary info"));
    let mut named = HashSet::new();
    for line in section.map_or(&[][..], |at| &run[at + 1..]) {
        let (rest, error) = if let Some(rest) = line.strip_prefix("FAILED ") {
            (rest, false)
        } else if let Some(rest) = line.strip_prefix("ERROR ") {
            (rest, true)
        } else {
            continue;
        };
        let rerun = pytest_id(rest, error).ok_or(CantTell::BadName)?;
        named.insert((error, rerun.clone()));
        found.push(rerun);
    }
    if (named.len() as u64) < failed {
        return Err(CantTell::Missing);
    }
    Ok(())
}

/// The id at the start of `path::test[a - b] - message`. A parameter may hold
/// spaces, brackets and ` - `, so it ends where its brackets close. An `ERROR`
/// line without `::` is a file that failed to collect.
fn pytest_id(rest: &str, error: bool) -> Option<Rerun> {
    if rest.starts_with(char::is_whitespace) {
        return None;
    }
    let message = rest.find(" - ").unwrap_or(rest.len());
    let Some(colons) = rest.find("::").filter(|&at| at < message) else {
        let file = &rest[..message];
        let python = file.ends_with(".py");
        return (error && python).then(|| Rerun::PytestFile(file.to_string()));
    };
    let Some(open) = rest[colons..message.max(colons)].find('[') else {
        return Some(Rerun::Pytest(rest[..message].to_string()));
    };
    let mut depth = 0usize;
    for (at, c) in rest
        .char_indices()
        .skip_while(|(at, _)| *at < colons + open)
    {
        match c {
            '[' => depth += 1,
            ']' => {
                depth = depth.checked_sub(1)?;
                let after = &rest[at + 1..];
                // A message starts with a word (`assert`, `KeyError:`); else
                // the ` - ` may still be part of the parameter.
                let ends = after.is_empty()
                    || after
                        .strip_prefix(" - ")
                        .is_some_and(|m| m.starts_with(|c: char| c.is_alphabetic() || c == '_'));
                if depth == 0 && ends {
                    return Some(Rerun::Pytest(rest[..=at].to_string()));
                }
                if depth == 0 && after.starts_with(" - ") {
                    return None;
                }
            }
            _ => {}
        }
    }
    None
}

// --- jest and vitest ---------------------------------------------------------

/// Whether a name is one JavaScript or TypeScript file, without spaces (a
/// project's display name in front of the path would read as part of it).
fn script_file(name: &str) -> bool {
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    matches!(
        ext,
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts"
    ) && !name.contains(char::is_whitespace)
}

/// `FAIL path` lines, then `Test Suites:` and `Tests:`.
fn jest(lines: &[&str]) -> Found {
    let mut found = Vec::new();
    let mut seen = false;
    // Files with a `FAIL` line since the last run's summary.
    let mut files: Vec<&str> = Vec::new();
    // The failed-suite count, between the two summary lines.
    let mut suites = None;
    for line in lines {
        let total = line.trim_end().ends_with("total");
        if let Some(rest) = line.strip_prefix("FAIL ") {
            // `FAIL src/a.test.js (5.2 s)`.
            let rest = rest.trim();
            let file = match rest.rsplit_once(" (") {
                Some((file, time)) if time.ends_with("s)") => file,
                _ => rest,
            };
            if !script_file(file) {
                return Err(CantTell::BadName);
            }
            if !files.contains(&file) {
                files.push(file);
            }
        } else if total && line.starts_with("Test Suites:") {
            if line.contains(" of ") {
                return Err(CantTell::Stopped);
            }
            suites = Some(counts(line, &["failed"])[0]);
        } else if total && line.starts_with("Tests:") {
            let failed_suites = suites.take().ok_or(CantTell::Cut)?;
            let failed = counts(line, &["failed"])[0];
            if (files.len() as u64) < failed_suites || (failed > 0 && failed_suites == 0) {
                return Err(CantTell::Missing);
            }
            if files.len() as u64 > failed_suites {
                return Err(CantTell::Unattributed);
            }
            seen = true;
            found.extend(files.drain(..).map(|f| Rerun::Jest(f.to_string())));
        }
    }
    if suites.is_some() || !files.is_empty() {
        return Err(CantTell::Cut);
    }
    Ok((seen, found))
}

/// ` FAIL  file > suite > test` blocks, then `Test Files` and `Tests`.
fn vitest(lines: &[&str]) -> Found {
    let mut found = Vec::new();
    let mut seen = false;
    let mut files: Vec<&str> = Vec::new();
    let mut failed_files = None;
    // A run that printed its header and no summary yet.
    let mut open = false;
    for line in lines {
        let t = line.trim();
        if t.starts_with("RUN  v") {
            if open || !files.is_empty() {
                return Err(CantTell::Cut);
            }
            open = true;
        } else if let Some(rest) = line.strip_prefix(' ').and_then(|l| {
            // jest's lines start at the margin, vitest's after a space.
            l.trim_start().strip_prefix("FAIL ")
        }) {
            let rest = rest.trim();
            // `|project| file > test`.
            let rest = rest
                .strip_prefix('|')
                .and_then(|r| r.split_once('|'))
                .map_or(rest, |(_, r)| r.trim_start());
            let file = rest.split(" > ").next().unwrap_or(rest);
            let file = file.split(" [ ").next().unwrap_or(file).trim();
            if !script_file(file) {
                return Err(CantTell::BadName);
            }
            if !files.contains(&file) {
                files.push(file);
            }
        } else if t.starts_with("Test Files ") {
            failed_files = Some(counts(t, &["failed"])[0]);
        } else if t.starts_with("Tests ") && failed_files.is_some() {
            if !(t.ends_with(')') || t.ends_with(" no tests")) {
                return Err(CantTell::Cut);
            }
            let want = failed_files.take().unwrap_or(0);
            let failed = counts(t, &["failed"])[0];
            if (files.len() as u64) < want || (failed > 0 && want == 0) {
                return Err(CantTell::Missing);
            }
            if files.len() as u64 > want {
                return Err(CantTell::Unattributed);
            }
            seen = true;
            open = false;
            found.extend(files.drain(..).map(|f| Rerun::Vitest(f.to_string())));
        } else if seen && t.starts_with("Errors ") && counts(t, &["error", "errors"]) != [0, 0] {
            // An unhandled error fails no file.
            return Err(CantTell::Unattributed);
        }
    }
    if open || failed_files.is_some() || !files.is_empty() {
        return Err(CantTell::Cut);
    }
    Ok((seen, found))
}

// --- go test -----------------------------------------------------------------

/// `--- FAIL: TestX` lines, then their package's `FAIL\tpkg` line. Go counts
/// nothing, so every failed package must name a test.
fn go(lines: &[&str]) -> Found {
    let mut found = Vec::new();
    let mut seen = false;
    let mut panicked = false;
    // Failed and started tests whose package has not ended.
    let mut tests: Vec<&str> = Vec::new();
    let mut running = false;
    for line in lines {
        let t = line.trim_start();
        let passed = line.starts_with("ok  \t");
        if let Some(rest) = line.strip_prefix("FAIL\t") {
            let package = rest.split('\t').next().unwrap_or(rest);
            if package.contains(' ') || tests.is_empty() {
                return Err(CantTell::Unattributed);
            }
            seen = true;
            running = false;
            found.extend(tests.drain(..).map(|test| Rerun::Go {
                package: package.to_string(),
                test: test.to_string(),
            }));
        } else if passed {
            if !tests.is_empty() {
                return Err(CantTell::Unattributed);
            }
            seen = true;
            running = false;
        } else if let Some(rest) = t.strip_prefix("--- FAIL: ") {
            let name = rest.split(" (").next().unwrap_or(rest);
            let top = name.split('/').next().unwrap_or(name);
            let kind = ["Test", "Example", "Fuzz"];
            if !kind.iter().any(|k| top.starts_with(k)) || top.contains(char::is_whitespace) {
                return Err(CantTell::BadName);
            }
            if !tests.contains(&top) {
                tests.push(top);
            }
        } else if line.starts_with("=== RUN ") {
            running = true;
        } else if line.starts_with("panic: ") || line.starts_with("fatal error: ") {
            panicked = true;
        }
    }
    // A crash ends its package's run, so later tests never ran.
    if panicked && (seen || running || !tests.is_empty()) {
        return Err(CantTell::Stopped);
    }
    if running || !tests.is_empty() {
        return Err(CantTell::Cut);
    }
    Ok((seen, found))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const CARGO: &str = include_str!("../../../yonk/tests/fixtures/run/cargo-fail.txt");
    const PYTEST: &str = include_str!("../../../yonk/tests/fixtures/run/pytest-fail.txt");
    const GO: &str = include_str!("../../../yonk/tests/fixtures/run/go-fail.txt");
    const GO_V: &str = include_str!("../../../yonk/tests/fixtures/run/go-v-fail.txt");
    const JEST: &str = include_str!("../../../yonk/tests/fixtures/run/jest-fail.txt");
    const VITEST: &str = include_str!("../../../yonk/tests/fixtures/run/vitest-fail.txt");
    const NODE: &str = include_str!("../../../yonk/tests/fixtures/run/node-fail.txt");

    fn run(output: &str) -> Result<Vec<Rerun>, CantTell> {
        failing(&output.lines().collect::<Vec<_>>(), false)
    }

    fn py(id: &str) -> Rerun {
        Rerun::Pytest(id.into())
    }

    fn go_test(package: &str, test: &str) -> Rerun {
        Rerun::Go {
            package: package.into(),
            test: test.into(),
        }
    }

    fn cargo_test(target: &str, test: &str) -> Rerun {
        Rerun::Cargo {
            target: target.split(' ').map(String::from).collect(),
            test: test.into(),
        }
    }

    /// pytest 9.1, `pytest test_p.py` (tail).
    const PARAMS: &str = "\
=========================== short test summary info ============================
FAILED test_p.py::test_param[a b] - AssertionError: m[1] - n
FAILED test_p.py::test_param[x[0]] - AssertionError: m[1] - n
FAILED test_p.py::test_param[p - q] - AssertionError: m[1] - n
FAILED test_p.py::test_param[-n] - AssertionError: m[1] - n
============================== 4 failed in 0.03s ===============================
";

    /// pytest 9.1, `pytest -q` with a file that does not import.
    const COLLECT: &str = "\
=========================== short test summary info ============================
ERROR test_broken.py
!!!!!!!!!!!!!!!!!!!! Interrupted: 1 error during collection !!!!!!!!!!!!!!!!!!!!
1 error in 0.08s
";

    /// pytest-xdist, `-n 2 -v`.
    const XDIST: &str = "\
created: 2/2 workers
2 workers [3 items]

[gw0] [ 33%] FAILED t.py::test_a
[gw1] [ 66%] PASSED t.py::test_b
[gw1] [100%] FAILED t.py::test_c
=========================== short test summary info ============================
FAILED t.py::test_a - assert 0
FAILED t.py::test_c - assert 0
========================= 2 failed, 1 passed in 0.50s ==========================
";

    /// cargo 1.x, a workspace with `--no-fail-fast` (shortened).
    const WORKSPACE: &str = "
     Running unittests src/lib.rs (target/debug/build/b/1f/out/b-1f)

running 1 test
test t::u ... FAILED

failures:

---- t::u stdout ----
x

failures:
    t::u

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

error: test failed, to rerun pass `-p b --lib`
     Running tests/it.rs (target/debug/build/b/6e/out/it-6e)

running 1 test
test i ... FAILED

failures:
    i

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

error: test failed, to rerun pass `-p b --test it`
   Doc-tests a

running 1 test
test a/src/lib.rs - f (line 1) ... FAILED

failures:
    a/src/lib.rs - f (line 1)

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

error: doctest failed, to rerun pass `-p a --doc`
error: 3 targets failed:
    `-p b --lib`
    `-p b --test it`
    `-p a --doc`
";

    #[test]
    fn real_output_of_each_runner() {
        let rows: Vec<(&str, &str, Vec<Rerun>)> = vec![
            (
                "cargo",
                CARGO,
                vec![cargo_test("--lib", "tests::adds_negative")],
            ),
            (
                "cargo workspace",
                WORKSPACE,
                vec![
                    cargo_test("-p b --lib", "t::u"),
                    cargo_test("-p b --test it", "i"),
                    cargo_test("-p a --doc", "a/src/lib.rs - f (line 1)"),
                ],
            ),
            (
                "pytest",
                PYTEST,
                vec![
                    py("test_calc.py::test_negative"),
                    py("test_calc.py::TestCart::test_total"),
                ],
            ),
            (
                "parametrized",
                PARAMS,
                ["a b", "x[0]", "p - q", "-n"]
                    .map(|p| py(&format!("test_p.py::test_param[{p}]")))
                    .to_vec(),
            ),
            (
                "collection error",
                COLLECT,
                vec![Rerun::PytestFile("test_broken.py".into())],
            ),
            ("xdist", XDIST, vec![py("t.py::test_a"), py("t.py::test_c")]),
            (
                "go",
                GO,
                vec![
                    go_test("example.com/calc", "TestAddNegative"),
                    go_test("example.com/calc", "TestTable"),
                ],
            ),
            (
                "go -v",
                GO_V,
                vec![
                    go_test("example.com/calc", "TestAddNegative"),
                    go_test("example.com/calc", "TestTable"),
                ],
            ),
            ("jest", JEST, vec![Rerun::Jest("./calc.test.js".into())]),
            (
                "vitest",
                VITEST,
                vec![Rerun::Vitest("calc.test.mjs".into())],
            ),
        ];
        for (what, output, want) in rows {
            assert_eq!(run(output), Ok(want), "{what}");
        }
    }

    #[test]
    fn two_runners_in_one_log() {
        let both = format!("{PYTEST}{JEST}");
        let got = run(&both).unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(got[2], Rerun::Jest("./calc.test.js".into()));
        // Two runs of one runner add up.
        assert_eq!(run(&format!("{PYTEST}{XDIST}")).unwrap().len(), 4);
        assert_eq!(run(&format!("{GO}{VITEST}")).unwrap().len(), 3);
    }

    #[test]
    fn cant_tell() {
        use CantTell::*;
        let cut = |s: &str, at: &str| s[..s.find(at).unwrap()].to_string();
        let many = |n: usize| {
            let ids: String = (0..n).map(|i| format!("FAILED t.py::t{i}\n")).collect();
            format!("=== short test summary info ===\n{ids}=== {n} failed in 1s ===\n")
        };
        let summary = |line: &str| {
            format!("=== short test summary info ===\n{line}\n=== 1 failed in 1s ===\n")
        };
        let rows: Vec<(&str, String, CantTell)> = vec![
            ("empty", String::new(), Unrecognized),
            ("unknown runner", "3 specs, 1 failure\n".into(), Unrecognized),
            ("node", NODE.into(), Unsupported),
            ("node beside pytest", format!("{PYTEST}{NODE}"), Unsupported),
            (
                "green",
                "=== 3 passed in 1s ===\n".into(),
                NoFailure,
            ),
            ("one short of the count", PYTEST.replace("2 failed", "3 failed"), Missing),
            ("no ids at all", "=== 1 failed in 1s ===\n".into(), Missing),
            ("cargo short", CARGO.replace("1 failed", "2 failed"), Missing),
            ("cargo cut", cut(CARGO, "test result:"), Cut),
            ("cargo without target", cut(CARGO, "error: test failed"), Unattributed),
            (
                "cargo abort",
                format!("{CARGO}     Running tests/a.rs (target/a-1)\n\nrunning 1 test\nerror: test failed, to rerun pass `--test a`\n"),
                Unattributed,
            ),
            ("cargo build", "error: could not compile `a` (lib test)\n".into(), Unattributed),
            (
                "cargo odd target",
                CARGO.replace("`--lib`", "`--lib --config x=1`"),
                Unattributed,
            ),
            ("pytest cut", cut(PYTEST, "=== short"), Cut),
            ("pytest cut before the end", cut(PYTEST, "=================== 2 failed"), Cut),
            ("second run cut", format!("{PYTEST}{}", cut(PYTEST, "FAILED test_calc")), Cut),
            ("second runner cut", format!("{PYTEST}{}", cut(JEST, "Test Suites")), Cut),
            (
                "first runner cut",
                format!("{}{PYTEST}", cut(CARGO, "failures:")),
                Cut,
            ),
            ("jest cut", cut(JEST, "Tests:"), Cut),
            ("jest bail", JEST.replace("2 total", "1 of 2 total"), Stopped),
            (
                "jest project name",
                JEST.replace("FAIL ./", "FAIL web ./"),
                BadName,
            ),
            ("vitest cut", cut(VITEST, "      Tests  1"), Cut),
            (
                "vitest unhandled error",
                VITEST.replace("   Start at", "     Errors  1 error\n   Start at"),
                Unattributed,
            ),
            ("go cut", cut(GO, "FAIL\n"), Cut),
            ("go build", "FAIL\texample.com/a [build failed]\nFAIL\n".into(), Unattributed),
            ("go one package silent", format!("{GO}FAIL\texample.com/b\t0.1s\n"), Unattributed),
            ("go panic", format!("panic: boom [recovered]\n{GO}"), Stopped),
            (
                "go timeout",
                "panic: test timed out after 10m0s\nFAIL\ta\t600s\n".into(),
                TimedOut,
            ),
            (
                "pytest-timeout",
                format!("+++++++++ Timeout +++++++++\n{PYTEST}"),
                TimedOut,
            ),
            (
                "pytest -x",
                summary("FAILED t.py::a\n!!!!! stopping after 1 failures !!!!!"),
                Stopped,
            ),
            ("201 failures", many(201), TooMany),
            ("name starts with -", "--- FAIL: -run (0s)\nFAIL\ta\t1s\n".into(), BadName),
            ("package starts with -", "--- FAIL: TestA (0s)\nFAIL\t-exec=x\t1s\n".into(), BadName),
            ("id starts with -", summary("FAILED --co::a"), BadName),
            ("control character", summary("FAILED t.py::a\x1b[31m"), BadName),
            ("line break", summary("FAILED t.py::a\rb"), BadName),
            ("unclosed parameter", summary("FAILED t.py::a[ - x"), BadName),
            ("unclear parameter", summary("FAILED t.py::a[] - [] - assert 0"), BadName),
        ];
        for (what, output, want) in rows {
            assert_eq!(run(&output), Err(want), "{what}");
        }
        assert_eq!(run(&many(200)).map(|r| r.len()), Ok(200));
        assert_eq!(
            failing(&PYTEST.lines().collect::<Vec<_>>(), true),
            Err(TimedOut)
        );
    }

    #[test]
    fn at_most_fifty_files() {
        let jest = |n: usize| {
            let files: String = (0..n).map(|i| format!("FAIL a{i}.test.js\n")).collect();
            format!("{files}Test Suites: {n} failed, {n} total\nTests: {n} failed, {n} total\n")
        };
        assert_eq!(run(&jest(50)).map(|r| r.len()), Ok(50));
        assert_eq!(run(&jest(51)), Err(CantTell::TooMany));
    }

    proptest! {
        #[test]
        fn no_panic_on_random_bytes(bytes in prop::collection::vec(any::<u8>(), 0..2000)) {
            let text = String::from_utf8_lossy(&bytes);
            let _ = run(&text);
        }

        /// Pieces of real lines in random order reach the parsers' insides.
        #[test]
        fn no_panic_on_shuffled_output(
            picks in prop::collection::vec((any::<prop::sample::Index>(), 0usize..80), 0..60)
        ) {
            let all = format!("{CARGO}{PYTEST}{PARAMS}{GO_V}{JEST}{VITEST}{WORKSPACE}");
            let pool: Vec<&str> = all.lines().collect();
            let lines: Vec<&str> = picks
                .iter()
                .map(|(i, at)| {
                    let line = pool[i.index(pool.len())];
                    line.get(..*at).filter(|_| *at % 3 == 0).unwrap_or(line)
                })
                .collect();
            if let Ok(found) = failing(&lines, false) {
                assert!(found.iter().flat_map(Rerun::arguments).all(safe));
            }
        }
    }
}
