//! Recognizes test-runner output and names the failing tests, for `yonk run`
//! and the merge queue (beads yonk-5ns.18, yonk-1lp83.10).
//!
//! Each recognizer reads the command's whole output (stdout and stderr
//! interleaved by line, ANSI codes stripped) and, when it sees its runner's
//! summary, returns a [`Report`]: the counts and every failing test with its
//! first error lines. They look at the output, not the command line, so
//! `npm test` running jest or `make test` running `go test` is still
//! recognized. A runner that prints no summary we know gives `None`, and the
//! caller falls back to the tail of the output.
//!
//! Callers must strip ANSI codes first. `None` means "not recognized", never
//! "passed": judge success by the command's exit code.
//!
//! Pure functions over `&[&str]`: no I/O, no panics on any input.
//!
//! ```
//! use yonk_core::test_output::recognize;
//!
//! let output = "..F\nFAILED t.py::test_x - assert 1 == 2\n1 failed, 2 passed in 0.01s\n";
//! let lines: Vec<&str> = output.lines().collect();
//! let report = recognize(&lines, 8).expect("a pytest summary");
//! assert_eq!(report.runner, "pytest");
//! assert_eq!((report.passed, report.failed), (2, 1));
//! assert_eq!(report.failures[0].name, "t.py::test_x");
//! assert_eq!(report.failures[0].lines, ["assert 1 == 2"]);
//! ```

/// What one recognizer made of the output.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// `cargo`, `pytest`, `go`, `jest`, `vitest` or `node`.
    pub runner: &'static str,
    pub passed: u64,
    pub failed: u64,
    pub skipped: u64,
    pub failures: Vec<Failure>,
    /// Package results, for a runner that reports per package and, without
    /// `-v`, names no passing test (plain `go test`): there `passed` is 0
    /// however many tests ran, so the packages are the only pass count.
    pub packages: Option<Packages>,
}

/// Per-package results (`ok  \tpkg` and `FAIL\tpkg` lines of `go test`).
#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub struct Packages {
    pub ok: u64,
    pub failed: u64,
}

/// One failing test.
#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    pub name: String,
    /// Its first error lines (trimmed of their common indent), at most the
    /// caller's limit.
    pub lines: Vec<String>,
}

/// A recognizer: the output's lines and the error-line cap in; out, the index
/// of its last summary line and the report.
type Recognizer = fn(&[&str], usize) -> Option<(usize, Report)>;

/// Run every recognizer and keep one report. A test may print another
/// runner's summary (`1 passed in 0.01s` inside a jest run), so a report with
/// a failure beats one without, then the summary printed last wins. If the
/// best report has no failure but the output shows one, the answer is `None`:
/// the caller prints the tail instead of a false pass.
pub fn recognize(lines: &[&str], max_lines: usize) -> Option<Report> {
    let all: [Recognizer; 6] = [cargo, pytest, jest, vitest, go, node_tap];
    let mut best: Option<((bool, usize), Report)> = None;
    for (at, mut report) in all.iter().filter_map(|r| r(lines, max_lines)) {
        // jest prints `● Deprecation Warning` on green runs too, so its
        // blocks alone don't make a run red.
        if !report.failures.is_empty() && report.runner != "jest" {
            report.failed = report.failed.max(1);
        }
        let red = report.failed > 0 || report.packages.is_some_and(|p| p.failed > 0);
        if !best.as_ref().is_some_and(|(key, _)| *key >= (red, at)) {
            best = Some(((red, at), report));
        }
    }
    let ((red, _), report) = best?;
    (red || !lines.iter().any(|l| shows_failure(l))).then_some(report)
}

/// Whether a line is some runner's sign of a failure. (`go test` needs none:
/// its recognizer reads every failure line it prints.)
fn shows_failure(line: &str) -> bool {
    let t = line.trim();
    cargo_failed_test(t).is_some()
        || (line.starts_with("FAILED ") && line.contains("::"))
        || matches!(rule_title(line, '='), Some("FAILURES" | "ERRORS"))
        || ["FAIL ", "× ", "✕ "].iter().any(|m| t.starts_with(m))
        || t.strip_prefix("not ok ").is_some_and(|r| !tap_excused(r))
}

/// A count; one too large for `u64` saturates instead of reading as absent.
pub(crate) fn number(s: &str) -> Option<u64> {
    let digits = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| s.parse().unwrap_or(u64::MAX))
}

/// `N word` pairs in a summary such as `2 failed, 40 passed, 1 skipped in
/// 0.06s` or `1 failed | 11 passed | 2 skipped (14)`: the number before
/// each of `words` (first match each), 0 when absent.
pub(crate) fn counts(line: &str, words: &[&str]) -> Vec<u64> {
    let toks: Vec<&str> = line
        .split(|c: char| c.is_whitespace() || c == ',' || c == '|' || c == ';' || c == '(')
        .filter(|t| !t.is_empty())
        .collect();
    words
        .iter()
        .map(|w| {
            toks.windows(2)
                .find(|p| p[1].trim_end_matches([')', '.']) == *w)
                .and_then(|p| number(p[0]))
                .unwrap_or(0)
        })
        .collect()
}

/// Keep at most `max` non-blank lines, with their common indent removed.
fn first_lines<'a>(lines: impl IntoIterator<Item = &'a str>, max: usize) -> Vec<String> {
    let kept: Vec<&str> = lines
        .into_iter()
        .filter(|l| !l.trim().is_empty())
        .take(max)
        .collect();
    let indent = kept
        .iter()
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    kept.iter()
        .map(|l| l.get(indent..).unwrap_or(l).trim_end().to_string())
        .collect()
}

fn add_failure(failures: &mut Vec<Failure>, name: &str, lines: Vec<String>) {
    match failures.iter_mut().find(|f| f.name == name) {
        Some(f) if f.lines.is_empty() => f.lines = lines,
        Some(_) => {}
        None => failures.push(Failure {
            name: name.to_string(),
            lines,
        }),
    }
}

// --- cargo test --------------------------------------------------------------

/// `test result: FAILED. 300 passed; 1 failed; 1 ignored; ...` (one per test
/// binary, summed); failures from the `---- name stdout ----` blocks, and
/// any `test name ... FAILED` line without a block. A binary that aborted or
/// was cut off has no result line, so its `FAILED` lines are counted.
fn cargo(lines: &[&str], max: usize) -> Option<(usize, Report)> {
    let mut r = Report {
        runner: "cargo",
        ..Report::default()
    };
    let mut last = None;
    // `... FAILED` lines since the last result line.
    let mut pending = 0u64;
    let mut aborted = false;
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim();
        if let Some(rest) = t.strip_prefix("test result: ") {
            last = Some(i);
            let c = counts(rest, &["passed", "failed", "ignored"]);
            let failed = c[1].max(pending).max(rest.starts_with("FAILED").into());
            pending = 0;
            r.passed = r.passed.saturating_add(c[0]);
            r.failed = r.failed.saturating_add(failed);
            r.skipped = r.skipped.saturating_add(c[2]);
        } else if cargo_failed_test(t).is_some() {
            pending += 1;
        } else if t.starts_with("error: test failed") || t.starts_with("error: doctest failed") {
            aborted = true;
        }
    }
    let last = last?;
    r.failed = r.failed.saturating_add(pending).max(aborted.into());
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        if let Some(name) = t
            .strip_prefix("---- ")
            .and_then(|s| s.strip_suffix(" stdout ----"))
        {
            let end = (i + 1..lines.len())
                .find(|&j| {
                    let t = lines[j].trim();
                    t.starts_with("---- ") || t == "failures:" || t.starts_with("test result: ")
                })
                .unwrap_or(lines.len());
            let body = lines[i + 1..end]
                .iter()
                .copied()
                .filter(|l| !l.starts_with("note: run with `RUST_BACKTRACE"));
            add_failure(&mut r.failures, name, first_lines(body, max));
            i = end;
            continue;
        }
        if let Some(name) = cargo_failed_test(t) {
            add_failure(&mut r.failures, name, Vec::new());
        }
        i += 1;
    }
    Some((last, r))
}

/// The name in `test name ... FAILED`, without the ` - should panic` style
/// note its `---- name stdout ----` block leaves out.
fn cargo_failed_test(line: &str) -> Option<&str> {
    let name = line.strip_prefix("test ")?.strip_suffix(" ... FAILED")?;
    let note = [" - should panic", " - compile fail", " - compile"];
    Some(
        note.iter()
            .find_map(|n| name.strip_suffix(n))
            .unwrap_or(name),
    )
}

// --- pytest ------------------------------------------------------------------

/// Whether a line is pytest's final summary: `=== 2 failed, 40 passed in
/// 0.06s ===`, or the bare `2 failed, 40 passed in 0.06s` of `-q`. From a
/// minute up the time reads `75.03s (0:01:15)`.
pub(crate) fn pytest_summary(line: &str) -> bool {
    let t = line.trim().trim_matches('=').trim();
    let Some((head, tail)) = t.rsplit_once(" in ") else {
        return false;
    };
    let (secs, clock) = tail.split_once(' ').unwrap_or((tail, ""));
    let timed = secs.ends_with('s')
        && secs.starts_with(|c: char| c.is_ascii_digit())
        && (clock.is_empty() || (clock.starts_with('(') && clock.ends_with(')')));
    let first = head.split([',', ' ']).next().unwrap_or("");
    let worded = [
        "passed",
        "failed",
        "error",
        "errors",
        "skipped",
        "deselected",
    ]
    .iter()
    .any(|w| head.contains(w));
    timed && ((worded && number(first).is_some()) || head.starts_with("no tests ran"))
}

/// A pytest section rule such as `=== FAILURES ===` or `___ test_x ___`:
/// the title inside, if `line` is one. The `_ _ _ _` between two traceback
/// frames has no title.
pub(crate) fn rule_title(line: &str, ch: char) -> Option<&str> {
    let t = line.trim();
    if t.len() < 7 || !t.starts_with(ch) || !t.ends_with(ch) {
        return None;
    }
    let inner = t.trim_matches(ch).trim();
    inner.contains(|c| c != ch && c != ' ').then_some(inner)
}

/// The test a FAILURES / ERRORS block head names, and whether it is an error
/// outside the test's own body.
fn pytest_head(head: &str) -> (&str, bool) {
    [
        "ERROR at setup of ",
        "ERROR at teardown of ",
        "ERROR collecting ",
    ]
    .iter()
    .find_map(|p| head.strip_prefix(p))
    .map_or((head, false), |h| (h, true))
}

fn pytest(lines: &[&str], max: usize) -> Option<(usize, Report)> {
    let last = lines.iter().rposition(|l| pytest_summary(l))?;
    let c = counts(
        lines[last].trim().trim_matches('='),
        &["passed", "failed", "skipped", "error", "errors"],
    );
    let mut r = Report {
        runner: "pytest",
        passed: c[0],
        failed: c[1].saturating_add(c[3]).saturating_add(c[4]),
        skipped: c[2],
        failures: Vec::new(),
        packages: None,
    };
    // Full node ids from the short summary (`FAILED path::Cls::test - msg`),
    // each with whether it is an ERROR line. A captured log line pads its
    // level (`ERROR    root:t.py:4 boom`), so more whitespace means no id.
    let ids: Vec<(&str, &str, bool)> = lines
        .iter()
        .filter_map(|l| {
            let (rest, error) = match l.strip_prefix("FAILED ") {
                Some(rest) => (rest, false),
                None => (l.strip_prefix("ERROR ")?, true),
            };
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                return None;
            }
            let (id, msg) = rest.split_once(" - ").unwrap_or((rest, ""));
            Some((id, msg, error))
        })
        .collect();
    // Two files may each have a failing `test_x`: use each id for one block.
    let mut used = vec![false; ids.len()];
    let mut blocks = 0u64;
    // Blocks of the FAILURES / ERRORS sections.
    let mut in_section = false;
    let mut i = 0;
    while i < lines.len() {
        if let Some(title) = rule_title(lines[i], '=') {
            in_section = title == "FAILURES" || title == "ERRORS";
            i += 1;
            continue;
        }
        let head = in_section.then(|| rule_title(lines[i], '_')).flatten();
        let Some(head) = head else {
            i += 1;
            continue;
        };
        let end = (i + 1..lines.len())
            .find(|&j| rule_title(lines[j], '_').is_some() || rule_title(lines[j], '=').is_some())
            .unwrap_or(lines.len());
        let body = &lines[i + 1..end];
        // The `E   ...` lines say what failed; the `path:line: Error` line
        // says where. Without them, the block's first lines.
        let mut picked: Vec<&str> = body
            .iter()
            .copied()
            .filter(|l| l.starts_with("E ") || l.trim() == "E")
            .collect();
        if let Some(loc) = body.iter().rev().find(|l| is_location(l)) {
            picked.push(loc);
        }
        if picked.is_empty() {
            picked = body.to_vec();
        }
        blocks += 1;
        let (test, error) = pytest_head(head);
        // `TestCart.test_x[1.5]` is `TestCart::test_x[1.5]` in the id.
        let (path, param) = test.split_at(test.find('[').unwrap_or(test.len()));
        let dotted = format!("{}{param}", path.replace('.', "::"));
        let names = |id: &str| {
            [test, &dotted].iter().any(|n| {
                id.strip_suffix(n)
                    .is_some_and(|p| p.is_empty() || p.ends_with("::"))
            })
        };
        let matching = |k: &usize| ids[*k].2 == error && names(ids[*k].0);
        let id = (0..ids.len())
            .find(|k| !used[*k] && matching(k))
            .or_else(|| (0..ids.len()).find(matching));
        if let Some(k) = id {
            used[k] = true;
        }
        let name = id.map_or(test, |k| ids[k].0);
        add_failure(&mut r.failures, name, first_lines(picked, max));
        i = end;
    }
    r.failed = r.failed.max(blocks).max(ids.len() as u64);
    for (id, msg, _) in ids {
        add_failure(&mut r.failures, id, first_lines([msg], max));
    }
    Some((last, r))
}

/// `test_calc.py:12: AssertionError`.
fn is_location(line: &str) -> bool {
    let mut parts = line.splitn(3, ':');
    let (Some(file), Some(num), Some(_)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !file.contains(' ') && file.contains('.') && num.parse::<u64>().is_ok()
}

// --- go test -----------------------------------------------------------------

/// `--- FAIL: TestX (0.00s)` (possibly indented for subtests), `ok  \tpkg`,
/// `FAIL\tpkg`. Log lines come after the FAIL line (plain mode) or between
/// `=== RUN   TestX` and it (`-v`); both are collected. Tests come before
/// their package's line, and two packages may share a test name.
fn go(lines: &[&str], max: usize) -> Option<(usize, Report)> {
    let marker = |l: &str, kind: &str| -> Option<String> {
        let rest = l.trim_start().strip_prefix(kind)?;
        Some(rest.split(" (").next().unwrap_or(rest).trim().to_string())
    };
    let pkg_line = |l: &str| l.starts_with("ok  \t") || l.starts_with("FAIL\t");
    let last = lines.iter().rposition(|l| {
        pkg_line(l)
            || ["--- FAIL: ", "--- PASS: ", "--- SKIP: ", "=== RUN "]
                .iter()
                .any(|k| marker(l, k).is_some())
    })?;
    // Without `-v` go prints no `=== RUN` and no `--- PASS:` lines, so the
    // per-package `ok` / `FAIL` lines are the only sign of what passed.
    let verbose = lines.iter().any(|l| marker(l, "=== RUN ").is_some());
    let mut packages = Packages::default();
    // A package failed without a failing test (`[build failed]`, `os.Exit`).
    let mut unexplained = false;
    let mut r = Report {
        runner: "go",
        ..Report::default()
    };
    // `-v` logs, by the test that was running when they were printed.
    let mut logs: Vec<(String, Vec<&str>)> = Vec::new();
    let mut current: Option<String> = None;
    // Each failure with its package's number.
    let mut fails: Vec<(usize, String, Vec<&str>)> = Vec::new();
    let mut package = 0;
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        let t = l.trim_start();
        if pkg_line(l) {
            if l.starts_with("FAIL\t") {
                packages.failed += 1;
                unexplained |= !fails.last().is_some_and(|(p, ..)| *p == package);
            } else {
                packages.ok += 1;
            }
            package += 1;
            logs.clear();
            current = None;
        } else if let Some(name) = ["=== RUN ", "=== CONT ", "=== PAUSE ", "=== NAME "]
            .iter()
            .find_map(|k| marker(l, k))
        {
            current = Some(name);
        } else if marker(l, "--- PASS: ").is_some() {
            r.passed += 1;
        } else if marker(l, "--- SKIP: ").is_some() {
            r.skipped += 1;
        } else if let Some(name) = marker(l, "--- FAIL: ") {
            let indent = l.len() - t.len();
            let mut body: Vec<&str> = logs
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            let mut j = i + 1;
            while j < lines.len() {
                let lj = lines[j];
                let tj = lj.trim_start();
                let deeper = lj.len() - tj.len() > indent && !tj.is_empty();
                if !deeper || tj.starts_with("--- ") {
                    break;
                }
                body.push(lj);
                j += 1;
            }
            fails.push((package, name, body));
            i = j;
            continue;
        } else if !t.starts_with("--- ") && l != "FAIL" && l != "PASS" {
            if let Some(name) = &current {
                match logs.iter_mut().find(|(n, _)| n == name) {
                    Some((_, v)) => v.push(l),
                    None => logs.push((name.clone(), vec![l])),
                }
            }
        }
        i += 1;
    }
    // A parent whose subtest failed adds nothing the subtest doesn't say.
    let names: Vec<(usize, String)> = fails.iter().map(|(p, n, _)| (*p, n.clone())).collect();
    for (package, name, body) in fails {
        let prefix = format!("{name}/");
        let folded = |(p, n): &(usize, String)| *p == package && n.starts_with(&prefix);
        if body.is_empty() && names.iter().any(folded) {
            continue;
        }
        // Not `failures.len()`: that has one entry per name.
        r.failed += 1;
        add_failure(&mut r.failures, &name, first_lines(body, max));
    }
    r.packages = (!verbose || unexplained).then_some(packages);
    Some((last, r))
}

// --- jest ----------------------------------------------------------------------

/// `Tests:       1 failed, 2 skipped, 11 passed, 14 total` after a `Test
/// Suites:` line; failures from the `● Suite › test` blocks. A suite that
/// failed to run has no failed test, only a failed suite.
fn jest(lines: &[&str], max: usize) -> Option<(usize, Report)> {
    let summary = |l: &str, key: &str| {
        let t = l.trim();
        t.starts_with(key) && t.ends_with("total")
    };
    let last = lines.iter().rposition(|l| summary(l, "Tests:"))?;
    let suites = lines[..last].iter().rfind(|l| summary(l, "Test Suites:"))?;
    let suites = counts(suites, &["failed"]);
    let c = counts(lines[last], &["passed", "failed", "skipped", "todo"]);
    let mut r = Report {
        runner: "jest",
        passed: c[0],
        failed: c[1].max(suites[0]),
        skipped: c[2].saturating_add(c[3]),
        failures: Vec::new(),
        packages: None,
    };
    let stop = |l: &str| {
        let t = l.trim_start();
        t.starts_with('●')
            || t.starts_with("Test Suites:")
            || t.starts_with("FAIL ")
            || t.starts_with("PASS ")
            || t.starts_with("Summary of all failing tests")
    };
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim_start();
        let Some(name) = t.strip_prefix('●').map(str::trim) else {
            i += 1;
            continue;
        };
        let end = (i + 1..lines.len())
            .find(|&j| stop(lines[j]))
            .unwrap_or(lines.len());
        // The message, then the `at` frame: skip the code frame between.
        let body: Vec<&str> = lines[i + 1..end]
            .iter()
            .copied()
            .filter(|l| !is_code_frame(l))
            .collect();
        if name != "Console" {
            add_failure(&mut r.failures, name, first_lines(body, max));
        }
        i = end;
    }
    Some((last, r))
}

/// A code-frame line (`   8 |   expect(...)`, `>  8 | ...`, `     | ^`).
fn is_code_frame(line: &str) -> bool {
    let t = line.trim_start().trim_start_matches('>').trim_start();
    let digits = t.trim_start_matches(|c: char| c.is_ascii_digit());
    digits.trim_start().starts_with('|')
}

// --- vitest ------------------------------------------------------------------

/// `Tests  1 failed | 11 passed | 2 skipped (14)` after a `Test Files` line;
/// failures from the ` FAIL  file > suite > test` blocks. A file that failed
/// to load and an unhandled error (`Errors  1 error`) fail no test.
fn vitest(lines: &[&str], max: usize) -> Option<(usize, Report)> {
    let files = lines
        .iter()
        .rposition(|l| l.trim_start().starts_with("Test Files "))?;
    // The line ends with the total, `(14)`; without it, it was cut off.
    let last = files
        + lines[files..].iter().position(|l| {
            let t = l.trim();
            t.starts_with("Tests ") && (t.ends_with(')') || t.ends_with(" no tests"))
        })?;
    let c = counts(lines[last], &["passed", "failed", "skipped", "todo"]);
    let errors = lines[files..]
        .iter()
        .filter(|l| l.trim_start().starts_with("Errors "))
        .flat_map(|l| counts(l, &["error", "errors"]))
        .max()
        .unwrap_or(0);
    let mut r = Report {
        runner: "vitest",
        passed: c[0],
        failed: c[1].max(counts(lines[files], &["failed"])[0]).max(errors),
        skipped: c[2].saturating_add(c[3]),
        failures: Vec::new(),
        packages: None,
    };
    let separator = |l: &str| l.contains("⎯⎯");
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        let Some(name) = t.strip_prefix("FAIL ").map(str::trim) else {
            i += 1;
            continue;
        };
        let end = (i + 1..lines.len())
            .find(|&j| separator(lines[j]) || lines[j].trim_start().starts_with("FAIL "))
            .unwrap_or(lines.len());
        let body: Vec<&str> = lines[i + 1..end]
            .iter()
            .copied()
            .filter(|l| !is_code_frame(l))
            .collect();
        add_failure(&mut r.failures, name, first_lines(body, max));
        i = end;
    }
    Some((last, r))
}

// --- node --test (TAP) -------------------------------------------------------

/// TAP with node's trailer (`# tests 7`, `# pass 5`, `# fail 1`, ...);
/// failures from `not ok N - name` and their YAML block (location, error,
/// expected, actual; not the stack). A parent that failed only because a
/// subtest did is left out: the subtest is listed.
fn node_tap(lines: &[&str], max: usize) -> Option<(usize, Report)> {
    let stat = |key: &str| {
        lines.iter().enumerate().rev().find_map(|(i, l)| {
            let n = l.strip_prefix("# ")?.strip_prefix(key)?.strip_prefix(' ')?;
            Some((i, number(n.trim())?))
        })
    };
    let count = |key: &str| stat(key).map_or(0, |(_, n)| n);
    stat("tests")?;
    let (_, pass) = stat("pass")?;
    // Without `# fail` the trailer was cut off.
    let (last, fail) = stat("fail")?;
    let mut r = Report {
        runner: "node",
        passed: pass,
        failed: fail.saturating_add(count("cancelled")),
        skipped: count("skipped").saturating_add(count("todo")),
        failures: Vec::new(),
        packages: None,
    };
    const DROP: &[&str] = &[
        "duration_ms:",
        "type:",
        "failureType:",
        "code:",
        "operator:",
    ];
    // Failed tests listed; node counts suites apart.
    let mut listed = 0u64;
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim_start();
        let Some(rest) = t.strip_prefix("not ok ") else {
            i += 1;
            continue;
        };
        let name = rest
            .split_once(" - ")
            .map_or(rest, |(_, n)| n)
            .split(" # ")
            .next()
            .unwrap_or(rest)
            .trim();
        let mut body = Vec::new();
        let (mut kind, mut failure) = ("", "");
        let mut j = i + 1;
        if lines.get(j).is_some_and(|l| l.trim() == "---") {
            j += 1;
            while j < lines.len() && lines[j].trim() != "..." {
                let tj = lines[j].trim_start();
                if tj.starts_with("stack:") {
                    // Skip the stack and its indented continuation.
                    let indent = lines[j].len() - tj.len();
                    j += 1;
                    while j < lines.len() && {
                        let l = lines[j];
                        l.len() - l.trim_start().len() > indent || l.trim().is_empty()
                    } {
                        j += 1;
                    }
                    continue;
                }
                // The first of each: an error message may contain them too.
                if let (Some(v), "") = (tj.strip_prefix("type: "), kind) {
                    kind = v.trim();
                }
                if let (Some(v), "") = (tj.strip_prefix("failureType: "), failure) {
                    failure = v.trim();
                }
                if !DROP.iter().any(|d| tj.starts_with(d)) && tj != "error: |-" {
                    body.push(lines[j]);
                }
                j += 1;
            }
        }
        if !tap_excused(rest) && failure != "'subtestsFailed'" {
            listed += u64::from(kind != "'suite'");
            add_failure(&mut r.failures, name, first_lines(body, max));
        }
        i = j;
    }
    r.failed = r.failed.max(listed);
    Some((last, r))
}

/// Whether a `not ok` entry doesn't fail the run: `not ok 3 - x # TODO`.
fn tap_excused(entry: &str) -> bool {
    entry.contains(" # TODO") || entry.contains(" # SKIP")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<&str> {
        s.lines().collect()
    }

    #[test]
    fn counts_reads_number_word_pairs() {
        assert_eq!(
            counts(
                "2 failed, 40 passed, 1 skipped in 0.06s",
                &["passed", "failed", "skipped"]
            ),
            [40, 2, 1]
        );
        assert_eq!(
            counts(
                "1 failed | 11 passed | 2 skipped (14)",
                &["passed", "skipped", "todo"]
            ),
            [11, 2, 0]
        );
        assert_eq!(
            counts("ok. 3 passed; 0 failed;", &["passed", "failed"]),
            [3, 0]
        );
    }

    #[test]
    fn garbage_is_not_recognized() {
        for text in [
            "",
            "hello\nworld",
            "=====\n_____",
            "not ok",
            "# tests x",
            "Tests: 3",
        ] {
            let l = lines(text);
            assert_eq!(recognize(&l, 8), None, "{text:?}");
        }
    }

    #[test]
    fn first_lines_trims_common_indent_and_caps() {
        let got = first_lines(["    a", "", "      b", "    c"], 2);
        assert_eq!(got, ["a", "  b"]);
    }

    #[test]
    fn go_parent_with_failing_subtest_is_folded() {
        let out = "--- FAIL: TestT (0.00s)\n    --- FAIL: TestT/two (0.00s)\n        x_test.go:3: bad\nFAIL\nFAIL\tm\t0.1s\n";
        let (at, r) = go(&lines(out), 8).unwrap();
        assert_eq!(at, 4);
        assert_eq!(r.failures.len(), 1);
        assert_eq!(r.failures[0].name, "TestT/two");
        assert_eq!(r.failures[0].lines, ["x_test.go:3: bad"]);
        assert_eq!(r.packages, Some(Packages { ok: 0, failed: 1 }));
    }

    #[test]
    fn pytest_quiet_summary_without_sections() {
        let out = "..F\nFAILED t.py::test_x - assert 1 == 2\n1 failed, 2 passed in 0.01s\n";
        let (at, r) = pytest(&lines(out), 8).unwrap();
        assert_eq!(at, 2);
        assert_eq!((r.passed, r.failed), (2, 1));
        assert_eq!(r.failures[0].name, "t.py::test_x");
        assert_eq!(r.failures[0].lines, ["assert 1 == 2"]);
    }

    /// Runs a count can't describe, and the shrunk cases of the bugs
    /// `mod property` found: (what, output, failed, failing tests), with
    /// `None` where the caller must print the tail.
    #[test]
    fn a_red_run_is_never_green() {
        type Row = (
            &'static str,
            &'static str,
            Option<(u64, &'static [&'static str])>,
        );
        let rows: &[Row] = &[
            // Which runner.
            ("pytest-like line in a jest run", "1 passed in 0.01s\nTest Suites: 1 failed, 1 total\nTests:       1 failed, 1 total\n", Some((1, &[]))),
            ("jest-like line in a go run", "Tests: 1 passed, 1 total\n--- FAIL: TestA (0.00s)\nFAIL\nFAIL\tm\t0.1s\n", Some((1, &["TestA"]))),
            ("jest cut before its summary", "FAIL ./a.test.js\n  ● a\n\n1 passed in 0.01s\n", None),
            ("pytest cut, noise from cargo", "=== FAILURES ===\ntest result: ok. 1 passed; 0 failed;\n", None),
            ("second jest run green", "FAIL ./a.test.js\n  ● a\n\nTest Suites: 1 failed, 1 total\nTests: 1 failed, 1 total\nTest Suites: 1 passed, 1 total\nTests: 1 passed, 1 total\n", None),
            ("jest warning on a green run", "● Deprecation Warning:\n\nTest Suites: 1 passed, 1 total\nTests: 1 passed, 1 total\n", Some((0, &["Deprecation Warning:"]))),
            // cargo.
            ("binary cut off after a green one", "test result: ok. 1 passed; 0 failed;\ntest a ... FAILED\n", Some((1, &["a"]))),
            ("binary aborted", "test result: ok. 1 passed; 0 failed;\nrunning 1 test\nerror: test failed, to rerun pass `--lib`\n", Some((1, &[]))),
            ("doctest aborted", "test result: ok. 1 passed; 0 failed;\nerror: doctest failed, to rerun pass `--doc`\n", Some((1, &[]))),
            ("result line cut", "test a ... FAILED\ntest b ... FAILED\ntest result: FAILED. 3 pas", Some((2, &["a", "b"]))),
            ("should panic", "test a - should panic ... FAILED\n---- a stdout ----\nnote: no panic\ntest result: FAILED. 0 passed; 1 failed;\n", Some((1, &["a"]))),
            ("compile_fail doctest", "test src/lib.rs - f (line 3) - compile fail ... FAILED\n---- src/lib.rs - f (line 3) stdout ----\nx\ntest result: FAILED. 0 passed; 1 failed;\n", Some((1, &["src/lib.rs - f (line 3)"]))),
            ("counts that overflow", "test result: FAILED. 0 passed; 18446744073709551615 failed;\ntest result: FAILED. 0 passed; 99999999999999999999 failed;\n", Some((u64::MAX, &[]))),
            // pytest.
            ("over a minute", "FAILED t.py::test_a - boom\n=== 1 failed in 75.03s (0:01:15) ===\n", Some((1, &["t.py::test_a"]))),
            ("captured log", "ERROR    root:t.py:4 boom\n=== 1 passed in 0.01s ===\n", Some((0, &[]))),
            ("collection error", "=== ERRORS ===\n___ ERROR collecting t.py ___\nE   boom\n=== short test summary info ===\nERROR t.py - boom\n=== 1 error in 0.01s ===\n", Some((1, &["t.py"]))),
            ("frame separator", "=== FAILURES ===\n___ test_a ___\nE   x\n_ _ _ _ _ _\nE   y\n=== 1 failed in 0.01s ===\n", Some((1, &["test_a"]))),
            ("noise then cut", "=== FAILURES ===\n___ test_a ___\n1 passed in 0.01s\n___ test_a ___\n", Some((2, &["test_a"]))),
            // go.
            ("build failed with -v", "=== RUN   TestA\n--- PASS: TestA (0.00s)\nok  \ta\t0.1s\nFAIL\tb [build failed]\nFAIL\n", Some((0, &[]))),
            ("same test in two packages", "--- FAIL: TestA (0.00s)\nFAIL\ta\t0.1s\n--- FAIL: TestA (0.00s)\nFAIL\tb\t0.1s\n", Some((2, &["TestA"]))),
            ("subtest of another package", "--- FAIL: TestA (0.00s)\nFAIL\ta\t0.1s\n--- FAIL: TestA (0.00s)\n    --- FAIL: TestA/x (0.00s)\nFAIL\tb\t0.1s\n", Some((2, &["TestA", "TestA/x"]))),
            // jest and vitest.
            ("jest suite failed to run", "FAIL ./a.test.js\n  ● Test suite failed to run\n\n    boom\n\nTest Suites: 1 failed, 1 total\nTests:       0 total\n", Some((1, &["Test suite failed to run"]))),
            ("vitest file failed to load", " FAIL  a.test.mjs [ a.test.mjs ]\nError: boom\n Test Files  1 failed (1)\n      Tests  no tests\n", Some((1, &["a.test.mjs [ a.test.mjs ]"]))),
            ("vitest unhandled errors", " Test Files  1 passed (1)\n      Tests  1 passed (1)\n     Errors  2 errors\n", Some((2, &[]))),
            ("vitest summary cut", " × a 8ms\n Test Files  1 failed (1)\n      Tests  1 fai", None),
            // node.
            ("node cut before # fail", "not ok 1 - a\n# tests 1\n# pass 0\n", None),
            ("node cut before # cancelled", "not ok 1 - a\nnot ok 2 - b\n# tests 2\n# pass 0\n# fail 1\n", Some((2, &["a", "b"]))),
            ("node hook failure", "not ok 1 - s\n  ---\n  type: 'suite'\n  failureType: 'hookFailed'\n  ...\n# tests 0\n# pass 0\n# fail 0\n", Some((1, &["s"]))),
            ("node todo", "not ok 1 - a # TODO later\n# tests 1\n# pass 0\n# fail 0\n# todo 1\n", Some((0, &[]))),
        ];
        for (what, out, want) in rows {
            let r = recognize(&lines(out), 8);
            let got = r.as_ref().map(|r| {
                let names: Vec<&str> = r.failures.iter().map(|f| f.name.as_str()).collect();
                (r.failed, names)
            });
            let want = want.map(|(n, names)| (n, names.to_vec()));
            assert_eq!(got, want, "{what}");
        }
        // The package count is what says the `-v` build failure is red.
        let build =
            "=== RUN   TestA\n--- PASS: TestA (0.00s)\nok  \ta\t0.1s\nFAIL\tb [build failed]\n";
        let r = recognize(&lines(build), 8).unwrap();
        assert_eq!(r.packages, Some(Packages { ok: 1, failed: 1 }));
        // `max = 0` keeps no line, not even the id's message.
        let r = recognize(&lines("FAILED t.py::a - boom\n1 failed in 0.1s\n"), 0).unwrap();
        assert!(r.failures[0].lines.is_empty());
    }
}

/// Whole outputs rendered from a model of the run, in the layouts recorded in
/// `crates/yonk/tests/fixtures/run/`: the report must say what the model says.
#[cfg(test)]
mod property {
    use super::*;
    use proptest::{
        prelude::*,
        sample::Index,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;

    /// At least 256 cases (well under a second each, debug build); a larger
    /// `PROPTEST_CASES` raises it.
    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    const RUNNERS: [&str; 6] = ["cargo", "pytest", "go", "jest", "vitest", "node"];

    /// What tests print: lines that look like some runner's summary. Left
    /// out, because no reader of the text could tell them from the real
    /// thing: a full summary of the same runner, and lines that look like a
    /// failure (they may make a green run red or `None`, never the reverse).
    const NOISE: [&str; 6] = [
        "1 passed",
        "ok",
        "0 failed",
        "1 passed in 0.01s",
        "Tests: 1 passed, 1 total",
        "# tests 1\n# pass 1",
    ];

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Outcome {
        Pass,
        Fail,
        Skip,
    }
    use Outcome::*;

    #[derive(Debug, Clone)]
    struct Test {
        /// From a small pool: unique in its package, repeated across them.
        name: &'static str,
        outcome: Outcome,
        noise: Option<&'static str>,
        /// Error lines, `boom 0`, `boom 1`, ...
        errors: usize,
        /// The runner's variant: cargo `should panic`, pytest setup error, go
        /// subtests, node `# TODO` instead of `# SKIP`.
        variant: bool,
        /// pytest only: a parametrized name.
        param: bool,
    }

    impl Test {
        fn noise(&self) -> impl Iterator<Item = &'static str> {
            self.noise.into_iter().flat_map(str::lines)
        }
        fn booms(&self) -> impl Iterator<Item = String> {
            (0..self.errors).map(|n| format!("boom {n}"))
        }
    }

    #[derive(Debug, Clone)]
    struct Model {
        runner: &'static str,
        packages: Vec<Vec<Test>>,
        /// `go test -v`; for node, one `describe` suite per package.
        nested: bool,
        /// pytest: a run of over a minute.
        long: bool,
    }

    impl Model {
        fn tests(&self) -> impl Iterator<Item = &Test> {
            self.packages.iter().flatten()
        }
        fn red(&self) -> bool {
            self.tests().any(|t| t.outcome == Fail)
        }
    }

    fn package() -> impl Strategy<Value = Vec<Test>> {
        let spec = (
            prop_oneof![2 => Just(Pass), 2 => Just(Fail), 1 => Just(Skip)],
            prop::option::of(prop::sample::select(&NOISE[..])),
            0usize..4,
            any::<bool>(),
            any::<bool>(),
        );
        (
            prop::sample::subsequence(vec!["a", "b", "c", "d", "e"], 0..=5),
            prop::collection::vec(spec, 5),
        )
            .prop_map(|(names, specs)| {
                let test = |(name, (outcome, noise, errors, variant, param))| Test {
                    name,
                    outcome,
                    noise,
                    errors,
                    variant,
                    param,
                };
                names.into_iter().zip(specs).map(test).collect()
            })
    }

    fn model() -> impl Strategy<Value = Model> {
        (
            prop::sample::select(&RUNNERS[..]),
            prop::collection::vec(package(), 1..=3),
            any::<bool>(),
            any::<bool>(),
        )
            .prop_map(|(runner, mut packages, nested, long)| {
                // jest and vitest fail a file without a test.
                if runner == "jest" || runner == "vitest" {
                    packages.retain(|p| !p.is_empty());
                }
                Model {
                    runner,
                    packages,
                    nested,
                    long,
                }
            })
    }

    /// A rendered run and what a report of it must say.
    #[derive(Debug, Default)]
    struct Run {
        text: String,
        /// Where each failure's first line ends (one per failing leaf test).
        shown: Vec<usize>,
        /// Where the final summary ends.
        end: usize,
        passed: u64,
        failed: u64,
        skipped: u64,
        /// Sorted, unique.
        names: Vec<String>,
        packages: Option<Packages>,
    }

    impl Run {
        fn line(&mut self, l: impl AsRef<str>) {
            self.text.push_str(l.as_ref());
            self.text.push('\n');
        }
        fn lines<S: AsRef<str>>(&mut self, indent: &str, ls: impl IntoIterator<Item = S>) {
            for l in ls {
                self.line(format!("{indent}{}", l.as_ref()));
            }
        }
        /// A line that is the first sign of a failure.
        fn failure(&mut self, l: impl AsRef<str>) {
            self.text.push_str(l.as_ref());
            self.shown.push(self.text.len());
            self.text.push('\n');
        }
        /// A summary line; the last one ends the summary.
        fn summary(&mut self, l: impl AsRef<str>) {
            self.text.push_str(l.as_ref());
            self.end = self.text.len();
            self.text.push('\n');
        }
        fn count(&mut self, t: &Test) {
            match t.outcome {
                Pass => self.passed += 1,
                Fail => self.failed += 1,
                Skip => self.skipped += 1,
            }
        }
        /// The text cut somewhere before the end of the final summary, and
        /// how many failures it still shows.
        fn cut(&self, cut: &Index) -> (&str, u64) {
            let mut at = cut.index(self.end.max(1)).min(self.end);
            while !self.text.is_char_boundary(at) {
                at -= 1;
            }
            let shown = self.shown.iter().filter(|&&s| s <= at).count();
            (&self.text[..at], shown as u64)
        }
    }

    fn render(m: &Model) -> Run {
        let mut r = Run::default();
        match m.runner {
            "cargo" => render_cargo(m, &mut r),
            "pytest" => render_pytest(m, &mut r),
            "go" => render_go(m, &mut r),
            "jest" => render_jest(m, &mut r),
            "vitest" => render_vitest(m, &mut r),
            _ => render_node(m, &mut r),
        }
        r.names.sort();
        r.names.dedup();
        r
    }

    /// `parts` without the zero counts, as jest, vitest and pytest print them.
    fn nonzero(parts: &[(u64, &str)], sep: &str) -> String {
        let shown = parts.iter().filter(|(n, _)| *n > 0);
        let words: Vec<String> = shown.map(|(n, w)| format!("{n} {w}")).collect();
        words.join(sep)
    }

    fn tally(tests: &[Test], outcome: Outcome) -> u64 {
        tests.iter().filter(|t| t.outcome == outcome).count() as u64
    }

    fn failing(tests: &[Test]) -> impl Iterator<Item = &Test> {
        tests.iter().filter(|t| t.outcome == Fail)
    }

    /// (failed, passed) packages.
    fn package_tally(m: &Model) -> (u64, u64) {
        let failed = m.packages.iter().filter(|p| tally(p, Fail) > 0).count();
        (failed as u64, (m.packages.len() - failed) as u64)
    }

    /// `cargo test --no-fail-fast`: one test binary per package.
    fn render_cargo(m: &Model, r: &mut Run) {
        for (i, tests) in m.packages.iter().enumerate() {
            r.line(format!(
                "     Running unittests src/lib.rs (/work/target/debug/deps/p{i}-5339a10ae38010bf)"
            ));
            let s = if tests.len() == 1 { "" } else { "s" };
            r.line(format!("\nrunning {} test{s}", tests.len()));
            for t in tests {
                r.count(t);
                let note = if t.variant { " - should panic" } else { "" };
                let head = format!("test tests::{}{note} ... ", t.name);
                match t.outcome {
                    Pass => r.line(head + "ok"),
                    Fail => r.failure(head + "FAILED"),
                    Skip => r.line(head + "ignored"),
                }
            }
            let failed = tally(tests, Fail);
            if failed > 0 {
                r.line("\nfailures:\n");
                for t in failing(tests) {
                    let name = format!("tests::{}", t.name);
                    r.line(format!("---- {name} stdout ----"));
                    r.lines("", t.noise());
                    if t.variant {
                        r.line("note: test did not panic as expected at src/lib.rs:9:8");
                    } else {
                        r.line(format!("\nthread '{name}' panicked at src/lib.rs:609:9:"));
                        r.lines("  ", t.booms());
                        r.line("note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace");
                    }
                    r.line("");
                    r.names.push(name);
                }
                r.line("\nfailures:");
                r.lines("    ", failing(tests).map(|t| format!("tests::{}", t.name)));
            }
            r.line("");
            r.summary(format!(
                "test result: {}. {} passed; {failed} failed; {} ignored; 0 measured; 0 filtered out; finished in 0.10s",
                if failed > 0 { "FAILED" } else { "ok" },
                tally(tests, Pass),
                tally(tests, Skip),
            ));
            r.line("");
            if failed > 0 {
                r.line("error: test failed, to rerun pass `--lib`");
            }
        }
    }

    /// A pytest section rule, 80 columns wide.
    fn rule(title: &str, ch: &str) -> String {
        let side = ch.repeat((78usize.saturating_sub(title.len()) / 2).max(1));
        format!("{side} {title} {side}")
    }

    /// One file per package; test `a` and `c` are methods of a class.
    fn render_pytest(m: &Model, r: &mut Run) {
        let id = |t: &Test, sep: &str| {
            let class = if matches!(t.name, "a" | "c") {
                format!("TestCart{sep}")
            } else {
                String::new()
            };
            let param = if t.param { "[1.5]" } else { "" };
            format!("{class}test_{}{param}", t.name)
        };
        r.line(rule("test session starts", "="));
        r.line("platform linux -- Python 3.13.18, pytest-9.1.1, pluggy-1.6.0");
        r.line(format!("collected {} items\n", m.tests().count()));
        for (i, tests) in m.packages.iter().enumerate() {
            let dots: String = tests
                .iter()
                .map(|t| match t.outcome {
                    Pass => '.',
                    Fail if t.variant => 'E',
                    Fail => 'F',
                    Skip => 's',
                })
                .collect();
            r.line(format!("test_p{i}.py {dots}    [100%]"));
            tests.iter().for_each(|t| r.count(t));
        }
        r.line("");
        let failed = |setup: bool| {
            let of = move |(i, p)| failing(p).map(move |t: &Test| (i, t));
            let all = m.packages.iter().map(Vec::as_slice).enumerate();
            all.flat_map(of).filter(move |(_, t)| t.variant == setup)
        };
        for (setup, title, prefix) in [
            (true, "ERRORS", "ERROR at setup of "),
            (false, "FAILURES", ""),
        ] {
            if failed(setup).next().is_some() {
                r.line(rule(title, "="));
            }
            for (i, t) in failed(setup) {
                r.failure(rule(&format!("{prefix}{}", id(t, ".")), "_"));
                r.line(format!("\n    def test_{}():\n>       check()\n", t.name));
                r.line(format!(
                    "test_p{i}.py:12: \n{}\n",
                    "_ ".repeat(40).trim_end()
                ));
                r.lines("E       ", t.booms());
                r.line(format!("\ntest_p{i}.py:12: AssertionError"));
                if t.noise.is_some() {
                    r.line(rule("Captured stdout call", "-"));
                    r.lines("", t.noise());
                    r.line(rule("Captured log call", "-"));
                    r.line(format!("ERROR    root:test_p{i}.py:4 logged"));
                }
            }
        }
        if m.red() {
            r.line(rule("short test summary info", "="));
        }
        for (setup, word) in [(false, "FAILED"), (true, "ERROR")] {
            for (i, t) in failed(setup) {
                let name = format!("test_p{i}.py::{}", id(t, "::"));
                let msg = t
                    .booms()
                    .next()
                    .map_or(String::new(), |b| format!(" - {b}"));
                r.line(format!("{word} {name}{msg}"));
                r.names.push(name);
            }
        }
        let errors = failed(true).count() as u64;
        let words = nonzero(
            &[
                (r.failed - errors, "failed"),
                (r.passed, "passed"),
                (r.skipped, "skipped"),
                (errors, if errors == 1 { "error" } else { "errors" }),
            ],
            ", ",
        );
        let words = if words.is_empty() {
            "no tests ran"
        } else {
            &words
        };
        let time = if m.long { "75.03s (0:01:15)" } else { "0.06s" };
        r.summary(rule(&format!("{words} in {time}"), "="));
    }

    /// `go test ./...`, plain or `-v`. A test with the variant flag has the
    /// subtests `one` (passes) and `two` (ends like its parent). Only leaf
    /// tests print: a parent with output of its own is a failure of its own.
    fn render_go(m: &Model, r: &mut Run) {
        // Without a `=== RUN` line, `-v` output is the plain output.
        let verbose = m.nested && m.tests().count() > 0;
        let (failed, ok) = package_tally(m);
        r.packages = (!verbose).then_some(Packages { ok, failed });
        for (i, tests) in m.packages.iter().enumerate() {
            let red = tally(tests, Fail) > 0;
            for t in tests.iter().filter(|_| verbose || red) {
                let name = format!("Test{}", t.name.to_uppercase());
                let subtests = t.variant && t.outcome != Skip;
                let word = match t.outcome {
                    Pass => "PASS",
                    Fail => "FAIL",
                    Skip => "SKIP",
                };
                let leaf = if subtests {
                    format!("{name}/two")
                } else {
                    name.clone()
                };
                if verbose {
                    r.line(format!("=== RUN   {name}"));
                    if subtests {
                        r.line(format!("=== RUN   {name}/one\n=== RUN   {leaf}"));
                    }
                }
                r.lines("", t.noise());
                let errors: Vec<String> =
                    t.booms().map(|b| format!("calc_test.go:15: {b}")).collect();
                if verbose {
                    r.lines("    ", &errors);
                    match t.outcome {
                        Pass => r.passed += if subtests { 3 } else { 1 },
                        Fail => r.passed += u64::from(subtests),
                        Skip => r.skipped += 1,
                    }
                }
                if t.outcome == Fail {
                    r.failed += 1;
                    r.names.push(leaf.clone());
                } else if !verbose {
                    continue;
                }
                let mut result = |l: String, is_leaf: bool| {
                    if is_leaf && t.outcome == Fail {
                        r.failure(l);
                    } else {
                        r.line(l);
                    }
                };
                result(format!("--- {word}: {name} (0.00s)"), !subtests);
                if subtests {
                    if verbose {
                        result(format!("    --- PASS: {name}/one (0.00s)"), false);
                    }
                    result(format!("    --- {word}: {leaf} (0.00s)"), true);
                }
                if !verbose {
                    r.lines(if subtests { "        " } else { "    " }, &errors);
                }
            }
            if red {
                r.line("FAIL");
                r.summary(format!("FAIL\texample.com/p{i}\t0.007s"));
            } else {
                if verbose {
                    r.line("PASS");
                }
                r.summary(format!("ok  \texample.com/p{i}\t0.006s"));
            }
        }
        if m.red() {
            r.line("FAIL");
        }
    }

    /// One test file per package.
    fn render_jest(m: &Model, r: &mut Run) {
        for (i, tests) in m.packages.iter().enumerate() {
            let word = if tally(tests, Fail) > 0 {
                "FAIL"
            } else {
                "PASS"
            };
            r.line(format!("{word} ./p{i}.test.js"));
            if tests.iter().any(|t| t.noise.is_some()) {
                r.line("  ● Console\n");
                for t in tests.iter().filter(|t| t.noise.is_some()) {
                    r.line("    console.log");
                    r.lines("      ", t.noise());
                    r.line(format!("\n      at Object.log (p{i}.test.js:3:11)\n"));
                }
            }
            for t in tests {
                r.count(t);
            }
            for t in failing(tests) {
                let name = format!("add › {}", t.name);
                r.failure(format!("  ● {name}"));
                r.line("\n    expect(received).toBe(expected) // Object.is equality\n");
                r.lines("    ", t.booms());
                r.line("\n    >  8 |     expect(add(-2, -2)).toBe(-5);\n         |                         ^");
                r.line(format!("\n      at Object.toBe (p{i}.test.js:8:25)\n"));
                r.names.push(name);
            }
        }
        let total = |parts: &[(u64, &str)]| {
            let n: u64 = parts.iter().map(|(n, _)| n).sum();
            nonzero(&[parts, &[(n, "total")]].concat(), ", ")
        };
        let or_zero = |s: String| if s.is_empty() { "0 total".into() } else { s };
        let (failed, ok) = package_tally(m);
        let suites = or_zero(total(&[(failed, "failed"), (ok, "passed")]));
        let tests = or_zero(total(&[
            (r.failed, "failed"),
            (r.skipped, "skipped"),
            (r.passed, "passed"),
        ]));
        r.line(format!("Test Suites: {suites}"));
        r.summary(format!("Tests:       {tests}"));
        r.line("Snapshots:   0 total\nTime:        0.777 s\nRan all test suites.");
    }

    /// One test file per package.
    fn render_vitest(m: &Model, r: &mut Run) {
        r.line("\n RUN  v5.1.2 /work/js\n");
        for (i, tests) in m.packages.iter().enumerate() {
            for t in tests.iter().filter(|t| t.noise.is_some()) {
                r.line(format!("stdout | p{i}.test.mjs > add > {}", t.name));
                r.lines("", t.noise());
                r.line("");
            }
            let failed = tally(tests, Fail);
            if failed > 0 {
                let n = tests.len();
                r.line(format!(
                    " ❯ p{i}.test.mjs ({n} tests | {failed} failed) 14ms"
                ));
                r.line(format!("   ❯ add ({n})"));
            }
            for t in tests {
                r.count(t);
                if t.outcome == Fail {
                    r.failure(format!("     × {} 8ms", t.name));
                }
            }
        }
        let bar = "⎯".repeat(7);
        if m.red() {
            r.line(format!("\n{bar} Failed Tests {} {bar}\n", r.failed));
        }
        let mut n = 0;
        for (i, tests) in m.packages.iter().enumerate() {
            for t in failing(tests) {
                n += 1;
                let name = format!("p{i}.test.mjs > add > {}", t.name);
                r.line(format!(
                    " FAIL  {name}\nAssertionError: expected -4 to be -5"
                ));
                r.lines("", t.booms());
                r.line(format!("\n ❯ p{i}.test.mjs:9:25\n      9|     expect(add(-2, -2)).toBe(-5);\n       |                         ^\n"));
                r.line(format!("{bar}{bar}[{n}/{}]⎯\n", r.failed));
                r.names.push(name);
            }
        }
        let state = |parts: &[(u64, &str)]| {
            let n: u64 = parts.iter().map(|(n, _)| n).sum();
            match n {
                0 => "no tests".to_string(),
                _ => format!("{} ({n})", nonzero(parts, " | ")),
            }
        };
        let (failed, ok) = package_tally(m);
        r.line(format!(
            "\n Test Files  {}",
            state(&[(failed, "failed"), (ok, "passed")])
        ));
        r.summary(format!(
            "      Tests  {}",
            state(&[
                (r.failed, "failed"),
                (r.passed, "passed"),
                (r.skipped, "skipped")
            ])
        ));
        r.line("   Start at  08:45:35\n   Duration  584ms (transform 46%, import 38%)\n");
    }

    /// Flat tests, or one `describe` suite per package.
    fn render_node(m: &Model, r: &mut Run) {
        let yaml =
            |r: &mut Run, pad: &str, kind: &str, failure: Option<&str>, errors: &[String]| {
                r.lines(pad, ["  ---", "  duration_ms: 0.86917"]);
                r.line(format!("{pad}  type: '{kind}'"));
                if let Some(f) = failure {
                    r.line(format!("{pad}  location: '/work/nd/calc.test.mjs:10:1'"));
                    r.line(format!("{pad}  failureType: '{f}'\n{pad}  error: |-"));
                    r.lines(&format!("{pad}    "), errors);
                    r.lines(pad, ["    ", "  code: 'ERR_ASSERTION'", "  stack: |-"]);
                    r.line(format!(
                        "{pad}    Test.run (node:internal/test_runner/test:1047:25)"
                    ));
                }
                r.line(format!("{pad}  ..."));
            };
        r.line("TAP version 13");
        let mut todo = 0;
        let mut top = 0;
        for (i, tests) in m.packages.iter().enumerate() {
            // node prints a test's own stdout as TAP comments.
            r.lines("# ", tests.iter().flat_map(Test::noise));
            let pad = if m.nested { "    " } else { "" };
            if m.nested {
                r.line(format!("# Subtest: p{i}"));
            }
            for (k, t) in tests.iter().enumerate() {
                r.count(t);
                top += 1;
                let n = if m.nested { k + 1 } else { top };
                r.line(format!("{pad}# Subtest: {}", t.name));
                let head = format!("{pad}ok {n} - {}", t.name);
                let not = format!("{pad}not ok {n} - {}", t.name);
                let errors: Vec<String> = t.booms().collect();
                match t.outcome {
                    Pass => r.line(head),
                    Fail => {
                        r.failure(&not);
                        r.names.push(t.name.to_string());
                    }
                    Skip if t.variant => {
                        todo += 1;
                        r.line(not + " # TODO later");
                    }
                    Skip => r.line(head + " # SKIP slow"),
                }
                let bad = t.outcome == Fail || (t.outcome == Skip && t.variant);
                yaml(r, pad, "test", bad.then_some("testCodeFailure"), &errors);
            }
            if m.nested {
                r.line(format!("    1..{}", tests.len()));
                let bad = tally(tests, Fail);
                let not = if bad > 0 { "not " } else { "" };
                r.line(format!("{not}ok {} - p{i}", i + 1));
                let error = [format!("{bad} subtests failed")];
                yaml(
                    r,
                    "",
                    "suite",
                    (bad > 0).then_some("subtestsFailed"),
                    &error,
                );
            }
        }
        let suites = if m.nested { m.packages.len() } else { 0 };
        r.line(format!("1..{}", if m.nested { suites } else { top }));
        r.line(format!("# tests {top}\n# suites {suites}"));
        r.line(format!("# pass {}\n# fail {}", r.passed, r.failed));
        r.line(format!("# cancelled 0\n# skipped {}", r.skipped - todo));
        r.line(format!("# todo {todo}"));
        r.summary("# duration_ms 198.024799");
    }

    fn report(text: &str, max: usize) -> Option<Report> {
        let lines: Vec<&str> = text.lines().collect();
        recognize(&lines, max)
    }

    fn red(r: &Report) -> bool {
        r.failed > 0 || r.packages.is_some_and(|p| p.failed > 0)
    }

    /// Lines no renderer prints: counts at and over the limit of `u64`,
    /// half-finished syntax, Unicode.
    const ODD: [&str; 16] = [
        "test result: FAILED. 18446744073709551615 passed; 18446744073709551615 failed; 18446744073709551615 ignored;",
        "=== 18446744073709551615 failed, 18446744073709551615 errors, 1 error in 1s (é) ===",
        "Tests: 18446744073709551615 failed, 18446744073709551615 skipped, 18446744073709551615 todo, 99999999999999999999 total",
        "      Tests  18446744073709551615 skipped | 18446744073709551615 todo (1)",
        "# fail 18446744073709551615",
        "# cancelled 18446744073709551615",
        "# skipped 18446744073709551615",
        "# todo 99999999999999999999",
        "--- FAIL: ",
        "    --- FAIL: / (",
        "FAIL\t",
        "not ok ",
        "  ---",
        "_______ [ é . _______",
        "\u{3000}● é\u{a0}",
        "FAILED  - ",
    ];

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn complete_output_equals_model(m in model()) {
            let run = render(&m);
            let r = report(&run.text, 8);
            prop_assert!(r.is_some(), "not recognized:\n{}", run.text);
            let r = r.unwrap();
            let mut names: Vec<&str> = r.failures.iter().map(|f| f.name.as_str()).collect();
            names.sort_unstable();
            prop_assert_eq!(r.runner, m.runner);
            prop_assert_eq!(
                (r.passed, r.failed, r.skipped, r.packages),
                (run.passed, run.failed, run.skipped, run.packages),
                "\n{}", run.text
            );
            prop_assert_eq!(names, run.names.iter().map(String::as_str).collect::<Vec<_>>(), "\n{}", run.text);
            prop_assert_eq!(red(&r), m.red(), "\n{}", run.text);
        }

        #[test]
        fn cut_output_never_hides_a_shown_failure(m in model(), cut in any::<Index>()) {
            let run = render(&m);
            let (text, shown) = run.cut(&cut);
            if let Some(r) = report(text, 8) {
                prop_assert!(r.failed >= shown, "{} < {shown}:\n{text}", r.failed);
            }
        }

        #[test]
        fn max_lines_bounds_every_failure(m in model(), cut in any::<Index>(), max in 0usize..6) {
            let run = render(&m);
            for text in [run.text.as_str(), run.cut(&cut).0] {
                for f in report(text, max).iter().flat_map(|r| &r.failures) {
                    prop_assert!(f.lines.len() <= max, "{f:?}\n{text}");
                }
            }
        }

        #[test]
        fn garbage_never_panics(
            models in prop::collection::vec(model(), 1..4),
            picks in prop::collection::vec((any::<Index>(), any::<Index>(), 0u8..4), 0..60),
            unicode in any::<String>(),
            max in prop_oneof![0usize..6, Just(usize::MAX)],
        ) {
            let runs: Vec<Run> = models.iter().map(render).collect();
            let mut corpus: Vec<&str> = runs.iter().flat_map(|r| r.text.lines()).collect();
            corpus.extend(ODD);
            corpus.push(&unicode);
            // Picking at random drops, repeats and reorders lines; a splice
            // joins the start of one to the end of another.
            let half = |l: &str| (0..=l.len() / 2).rev().find(|&i| l.is_char_boundary(i)).unwrap_or(0);
            let lines: Vec<String> = picks
                .iter()
                .map(|(a, b, how)| {
                    let (a, b) = (*a.get(&corpus), *b.get(&corpus));
                    if *how == 0 { format!("{}{}", &a[..half(a)], &b[half(b)..]) } else { a.to_string() }
                })
                .collect();
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            if let Some(r) = recognize(&lines, max) {
                prop_assert!(r.failures.iter().all(|f| f.lines.len() <= max));
                prop_assert!(red(&r) || r.failures.is_empty() || r.runner == "jest");
            }
        }
    }

    /// The properties above must not hold only because nothing is recognized.
    #[test]
    fn generator_reaches_every_recognizer() {
        let complete_red: [Cell<u32>; 6] = Default::default();
        let [multi, noisy, cut_some, cut_red] = <[Cell<u32>; 4]>::default();
        let add = |c: &Cell<u32>, yes: bool| c.set(c.get() + u32::from(yes));
        TestRunner::new(config())
            .run(&(model(), any::<Index>()), |(m, cut)| {
                let run = render(&m);
                let whole = report(&run.text, 8);
                let k = RUNNERS.iter().position(|r| *r == m.runner).unwrap();
                let ok = whole.is_some_and(|r| r.runner == m.runner && red(&r));
                add(&complete_red[k], ok);
                add(&multi, ok && m.packages.len() > 1);
                add(&noisy, ok && m.tests().any(|t| t.noise.is_some()));
                let (text, shown) = run.cut(&cut);
                let some = report(text, 8).is_some();
                add(&cut_some, some);
                add(&cut_red, some && shown > 0);
                Ok(())
            })
            .unwrap();
        for (runner, n) in RUNNERS.iter().zip(&complete_red) {
            assert!(n.get() >= 10, "{runner}: {} complete red reports", n.get());
        }
        for (what, n, min) in [
            ("multi-package", &multi, 50),
            ("noisy", &noisy, 50),
            ("cut but recognized", &cut_some, 20),
            ("cut with a failure shown", &cut_red, 15),
        ] {
            assert!(n.get() >= min, "{what}: {} of at least {min}", n.get());
        }
    }
}
