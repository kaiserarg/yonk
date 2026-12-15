//! Test-runner recognizers for `yonk run` (bead yonk-5ns.18).
//!
//! Each recognizer reads the command's whole output (stdout and stderr
//! interleaved by line, ANSI codes stripped) and, when it sees its runner's
//! summary, returns a [`Report`]: the counts and every failing test with its
//! first error lines. They look at the output, not the command line, so
//! `npm test` running jest or `make test` running `go test` is still
//! recognized. A runner that prints no summary we know gives `None`, and the
//! caller falls back to the tail of the output.
//!
//! Pure functions over `&[&str]`: no I/O, no panics on any input.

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

/// A recognizer: the output's lines and the error-line cap in, a report out.
type Recognizer = fn(&[&str], usize) -> Option<Report>;

/// Try every recognizer, most specific signature first.
pub fn recognize(lines: &[&str], max_lines: usize) -> Option<Report> {
    let all: [Recognizer; 6] = [cargo, pytest, jest, vitest, go, node_tap];
    all.iter().find_map(|r| r(lines, max_lines))
}

/// `N word` pairs in a summary such as `2 failed, 40 passed, 1 skipped in
/// 0.06s` or `1 failed | 11 passed | 2 skipped (14)`: the number before
/// each of `words` (first match each), 0 when absent.
fn counts(line: &str, words: &[&str]) -> Vec<u64> {
    let toks: Vec<&str> = line
        .split(|c: char| c.is_whitespace() || c == ',' || c == '|' || c == ';' || c == '(')
        .filter(|t| !t.is_empty())
        .collect();
    words
        .iter()
        .map(|w| {
            toks.windows(2)
                .find(|p| p[1].trim_end_matches([')', '.']) == *w)
                .and_then(|p| p[0].parse::<u64>().ok())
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
/// any `test name ... FAILED` line without a block.
fn cargo(lines: &[&str], max: usize) -> Option<Report> {
    let mut r = Report {
        runner: "cargo",
        ..Report::default()
    };
    let mut seen = false;
    for l in lines {
        if let Some(rest) = l.trim().strip_prefix("test result: ") {
            seen = true;
            let c = counts(rest, &["passed", "failed", "ignored"]);
            r.passed += c[0];
            r.failed += c[1];
            r.skipped += c[2];
        }
    }
    if !seen {
        return None;
    }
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
        if let Some(name) = t
            .strip_prefix("test ")
            .and_then(|s| s.strip_suffix(" ... FAILED"))
        {
            add_failure(&mut r.failures, name, Vec::new());
        }
        i += 1;
    }
    Some(r)
}

// --- pytest ------------------------------------------------------------------

/// Whether a line is pytest's final summary: `=== 2 failed, 40 passed in
/// 0.06s ===`, or the bare `2 failed, 40 passed in 0.06s` of `-q`.
fn pytest_summary(line: &str) -> bool {
    let t = line.trim().trim_matches('=').trim();
    let Some((head, tail)) = t.rsplit_once(" in ") else {
        return false;
    };
    let timed = tail.ends_with('s') && tail.starts_with(|c: char| c.is_ascii_digit());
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
    timed && ((worded && first.parse::<u64>().is_ok()) || head.starts_with("no tests ran"))
}

/// A pytest section rule such as `=== FAILURES ===` or `___ test_x ___`:
/// the title inside, if `line` is one.
fn rule_title(line: &str, ch: char) -> Option<&str> {
    let t = line.trim();
    if t.len() < 7 || !t.starts_with(ch) || !t.ends_with(ch) {
        return None;
    }
    let inner = t.trim_matches(ch).trim();
    (!inner.is_empty()).then_some(inner)
}

fn pytest(lines: &[&str], max: usize) -> Option<Report> {
    let summary = lines.iter().rev().find(|l| pytest_summary(l))?;
    let c = counts(
        summary.trim().trim_matches('='),
        &["passed", "failed", "skipped", "error", "errors"],
    );
    let mut r = Report {
        runner: "pytest",
        passed: c[0],
        failed: c[1] + c[3] + c[4],
        skipped: c[2],
        failures: Vec::new(),
        packages: None,
    };
    // Full node ids from the short summary (`FAILED path::Cls::test - msg`).
    let ids: Vec<(&str, &str)> = lines
        .iter()
        .filter_map(|l| {
            let rest = l
                .strip_prefix("FAILED ")
                .or_else(|| l.strip_prefix("ERROR "))?;
            Some(rest.split_once(" - ").unwrap_or((rest, "")))
        })
        .collect();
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
        let dotted = head.replace('.', "::");
        let name = ids
            .iter()
            .find(|(id, _)| id.ends_with(&format!("::{dotted}")) || *id == dotted)
            .map_or(head, |(id, _)| id);
        add_failure(&mut r.failures, name, first_lines(picked, max));
        i = end;
    }
    for (id, msg) in ids {
        let lines = if msg.is_empty() {
            Vec::new()
        } else {
            vec![msg.to_string()]
        };
        add_failure(&mut r.failures, id, lines);
    }
    Some(r)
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
/// `=== RUN   TestX` and it (`-v`); both are collected.
fn go(lines: &[&str], max: usize) -> Option<Report> {
    let marker = |l: &str, kind: &str| -> Option<String> {
        let rest = l.trim_start().strip_prefix(kind)?;
        Some(rest.split(" (").next().unwrap_or(rest).trim().to_string())
    };
    let pkg_line = |l: &str| l.starts_with("ok  \t") || l.starts_with("FAIL\t");
    let has_tests = lines.iter().any(|l| {
        marker(l, "--- FAIL: ").is_some()
            || marker(l, "--- PASS: ").is_some()
            || marker(l, "=== RUN ").is_some()
    });
    if !has_tests && !lines.iter().any(|l| pkg_line(l)) {
        return None;
    }
    // Without `-v` go prints no `=== RUN` and no `--- PASS:` lines, so the
    // per-package `ok` / `FAIL` lines are the only sign of what passed.
    let verbose = lines.iter().any(|l| marker(l, "=== RUN ").is_some());
    let packages = (!verbose).then(|| Packages {
        ok: lines.iter().filter(|l| l.starts_with("ok  \t")).count() as u64,
        failed: lines.iter().filter(|l| l.starts_with("FAIL\t")).count() as u64,
    });
    let mut r = Report {
        runner: "go",
        packages,
        ..Report::default()
    };
    // `-v` logs, by the test that was running when they were printed.
    let mut logs: Vec<(String, Vec<&str>)> = Vec::new();
    let mut current: Option<String> = None;
    let mut fails: Vec<(String, Vec<&str>)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        let t = l.trim_start();
        if let Some(name) = ["=== RUN ", "=== CONT ", "=== PAUSE ", "=== NAME "]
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
            fails.push((name, body));
            i = j;
            continue;
        } else if !t.starts_with("--- ") && !pkg_line(l) && l != "FAIL" && l != "PASS" {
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
    let names: Vec<String> = fails.iter().map(|(n, _)| n.clone()).collect();
    for (name, body) in fails {
        let prefix = format!("{name}/");
        if body.is_empty() && names.iter().any(|n| n.starts_with(&prefix)) {
            continue;
        }
        add_failure(&mut r.failures, &name, first_lines(body, max));
    }
    r.failed = r.failures.len() as u64;
    Some(r)
}

// --- jest ----------------------------------------------------------------------

/// `Tests:       1 failed, 2 skipped, 11 passed, 14 total`; failures from
/// the `● Suite › test` blocks.
fn jest(lines: &[&str], max: usize) -> Option<Report> {
    let summary = lines.iter().rev().find(|l| {
        let t = l.trim_start();
        t.starts_with("Tests:") && t.ends_with("total")
    })?;
    let c = counts(summary, &["passed", "failed", "skipped", "todo"]);
    let mut r = Report {
        runner: "jest",
        passed: c[0],
        failed: c[1],
        skipped: c[2] + c[3],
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
    Some(r)
}

/// A code-frame line (`   8 |   expect(...)`, `>  8 | ...`, `     | ^`).
fn is_code_frame(line: &str) -> bool {
    let t = line.trim_start().trim_start_matches('>').trim_start();
    let digits = t.trim_start_matches(|c: char| c.is_ascii_digit());
    digits.trim_start().starts_with('|')
}

// --- vitest ------------------------------------------------------------------

/// `Tests  1 failed | 11 passed | 2 skipped (14)` after a `Test Files` line;
/// failures from the ` FAIL  file > suite > test` blocks.
fn vitest(lines: &[&str], max: usize) -> Option<Report> {
    let files = lines
        .iter()
        .rposition(|l| l.trim_start().starts_with("Test Files "))?;
    let summary = lines[files..]
        .iter()
        .find(|l| l.trim_start().starts_with("Tests "))?;
    let c = counts(summary, &["passed", "failed", "skipped", "todo"]);
    let mut r = Report {
        runner: "vitest",
        passed: c[0],
        failed: c[1],
        skipped: c[2] + c[3],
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
    Some(r)
}

// --- node --test (TAP) -------------------------------------------------------

/// TAP with node's trailer (`# tests 7`, `# pass 5`, `# fail 1`, ...);
/// failures from `not ok N - name` and their YAML block (location, error,
/// expected, actual; not the stack).
fn node_tap(lines: &[&str], max: usize) -> Option<Report> {
    let stat = |key: &str| {
        lines.iter().rev().find_map(|l| {
            l.strip_prefix("# ")?
                .strip_prefix(key)?
                .strip_prefix(' ')?
                .trim()
                .parse::<u64>()
                .ok()
        })
    };
    let tests = stat("tests");
    let pass = stat("pass");
    if tests.is_none() || pass.is_none() {
        return None;
    }
    let mut r = Report {
        runner: "node",
        passed: pass.unwrap_or(0),
        failed: stat("fail").unwrap_or(0) + stat("cancelled").unwrap_or(0),
        skipped: stat("skipped").unwrap_or(0) + stat("todo").unwrap_or(0),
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
                if !DROP.iter().any(|d| tj.starts_with(d)) && tj != "error: |-" {
                    body.push(lines[j]);
                }
                j += 1;
            }
        }
        add_failure(&mut r.failures, name, first_lines(body, max));
        i = j.max(i + 1);
    }
    Some(r)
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
        let r = go(&lines(out), 8).unwrap();
        assert_eq!(r.failures.len(), 1);
        assert_eq!(r.failures[0].name, "TestT/two");
        assert_eq!(r.failures[0].lines, ["x_test.go:3: bad"]);
        assert_eq!(r.packages, Some(Packages { ok: 0, failed: 1 }));
    }

    #[test]
    fn pytest_quiet_summary_without_sections() {
        let out = "..F\nFAILED t.py::test_x - assert 1 == 2\n1 failed, 2 passed in 0.01s\n";
        let r = pytest(&lines(out), 8).unwrap();
        assert_eq!((r.passed, r.failed), (2, 1));
        assert_eq!(r.failures[0].name, "t.py::test_x");
        assert_eq!(r.failures[0].lines, ["assert 1 == 2"]);
    }
}
