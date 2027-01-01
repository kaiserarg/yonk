//! `yonk verify`: list or run only the tests a diff affects. Owned by bead
//! `yonk-85m.3`; the selection itself is `yonk_core::verify` (`yonk-85m.1`).
//!
//! 1. Find the base: the merge base of `--base` (default `origin/main`, then
//!    `main`, then `master`) and `HEAD`.
//! 2. Collect the changed paths between the base and the working tree
//!    (tracked changes, staged or not, plus untracked files), and diff each
//!    supported source file entity by entity.
//! 3. Ask the entity-to-test map which test files reach those entities.
//! 4. Print them (`--list`, `--json`) or run them with the framework each
//!    test file belongs to (the default).
//! 5. Flaky tracking (bead `yonk-i17j`): each run records every test's
//!    outcome in `<git-common-dir>/yonk/flaky-history.json`, under a
//!    fingerprint of the worktree. Tests that flip on reruns of the same code
//!    are reported next to the selection (stderr, and `flaky` in the JSON).
//!    They still run, and their failures still fail verify. A Go command
//!    limited with `-run` records under one id per package and selected test
//!    function (`./pkg#TestA`, bead `yonk-wl62`), so subset runs never mix
//!    with whole-package runs in one history.
//!
//!    A module's Go commands (whole-package and `-run` groups) run
//!    concurrently, output printed per command in order (bead `yonk-uqt1`).
//!
//! # Recall first
//!
//! A test skipped that would have failed is the worst bug here, so anything
//! uncertain selects the full suite and says why: a changed path the map
//! does not know (config, lockfiles, data, other languages, deleted files),
//! or a code change that reaches no test at all (more likely a missed edge
//! than untested code), or one that reaches tests only through what was
//! guessed about a file that can't be parsed. Only two kinds of diff select nothing: documentation
//! only, and dev tooling outside the shipped code (`noxfile.py`,
//! `benchmarks/`, ...) that reaches no test and that no other code file even
//! names (bead `yonk-7n6r`), other than code in a top-level directory
//! that is itself tooling no test reaches (bead `yonk-7go5`).

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::json;
use yonk_core::verify::flaky::{self, FlakyPolicy, FlakyTest, History, Outcome};
use yonk_core::verify::{
    diff_entities, ChangedEntity, Explanation, Framework, Hop, TestFile, TestMap,
};
use yonk_core::Language;

mod history;
mod learn;
mod only;
mod runner_config;
mod selection;

pub use selection::{Changed, Selection};

#[derive(Args, Debug)]
pub struct VerifyArgs {
    /// Compare against the merge base of this ref and HEAD
    /// [default: origin/main, else main, else master].
    #[arg(long)]
    pub base: Option<String>,
    /// Print the affected test ids, one per line, instead of running them
    /// (with Vitest, Jest, Bun, pytest, go test, cargo test or JUnit).
    #[arg(long)]
    pub list: bool,
    /// Show the shortest dependency chain from each reaching change to a
    /// repo-relative test path or --list id. Runs nothing.
    #[arg(long, value_name = "TEST", conflicts_with = "list")]
    pub why: Option<String>,
    /// Print the selection as one JSON object (for harnesses), with known
    /// flaky tests under `flaky` (still selected). Runs nothing.
    #[arg(long)]
    pub json: bool,
    /// Replay the last N first-parent commits of HEAD instead: for each, how
    /// many tests verify would have selected with its first parent as the
    /// base, then the median and mean share and the top reasons for full
    /// runs. Runs no test (see --run-skipped) and sends nothing anywhere. Prints Markdown, or one
    /// object with --json. Commits are checked out in a temporary worktree;
    /// yours is not touched.
    #[arg(
        long,
        value_name = "N",
        value_parser = clap::value_parser!(u32).range(1..),
        conflicts_with_all = ["base", "list", "why"]
    )]
    pub history: Option<u32>,
    /// With --history: a JUnit XML report of a full run, to add the seconds of
    /// tests each commit would have skipped (repeatable). A test file without
    /// a duration is counted as unknown, not as zero.
    #[arg(long, value_name = "FILE", requires = "history")]
    pub junit: Vec<PathBuf>,
    /// With --history: also run the tests each commit would have skipped, and
    /// report any that fails there but not on the parent commit. Slow: every
    /// commit starts from a clean checkout, without installed dependencies.
    /// Exits 1 if a failure was missed, or a commit or test could not run (the
    /// root commit skips nothing).
    #[arg(long, requires = "history")]
    pub run_skipped: bool,
    /// For CI: run every test, and report what the selection would have
    /// skipped and any failure it would have missed. Selected and
    /// other tests run apart where possible, and the whole suite runs too if
    /// a part fails: that decides the exit status. A failure that needs both
    /// parts to run together is not seen if each passes alone. Prints
    /// Markdown, and appends it to $GITHUB_STEP_SUMMARY when that is set.
    #[arg(long, conflicts_with_all = ["list", "why", "json", "history"])]
    pub learn: bool,
    /// With --learn: also write the report to this file as JSON (no source
    /// code, runner output or environment). Keep it out of the repository or
    /// ignored by git, or the next run sees it as a change.
    #[arg(long, value_name = "FILE", requires = "learn")]
    pub report: Option<PathBuf>,
    /// Run exactly the tests listed in this file, one per line, and select
    /// nothing: a test file, a pytest node id, a Go `./pkg` or `./pkg#TestA`,
    /// or `cargo <target> <name>`. Tests whose file is not here are left out.
    /// Exits 1 if a test failed, 2 if they could not be run.
    #[arg(
        long,
        value_name = "FILE",
        conflicts_with_all = ["base", "list", "why", "json", "history", "learn"]
    )]
    pub only: Option<PathBuf>,
}

/// Default base refs, tried in order.
const DEFAULT_BASES: &[&str] = &["origin/main", "main", "master"];

/// Extensions of files no test can observe in a supported framework:
/// documentation. Everything else that the map doesn't know forces a full run.
const INERT_EXTS: &[&str] = &["md", "markdown", "rst", "adoc"];

/// File names (in any directory) that only git itself reads and that cannot
/// change what a test sees in a checkout: ignore rules and blame settings.
/// Not `.gitattributes`: its eol and filter rules change checked-out bytes.
const INERT_NAMES: &[&str] = &[".gitignore", ".git-blame-ignore-revs"];

/// Repo-root files that drive dev tooling (task runners), never imported by
/// shipped code. A change to one that reaches no test runs nothing.
const TOOLING_FILES: &[(&str, &[&str])] = &[
    ("noxfile.py", &["noxfile", "nox"]),
    ("fabfile.py", &["fabfile", "fab "]),
    ("dodo.py", &["dodo", "doit"]),
    ("Gulpfile.js", &["Gulpfile", "gulp"]),
    ("gulpfile.js", &["gulpfile", "gulp"]),
    ("Gruntfile.js", &["Gruntfile", "grunt"]),
    ("magefile.go", &["magefile", "mage"]),
];

/// Top-level directories of dev tooling: benchmarks and docs builds. A code
/// change under one that reaches no test runs nothing. Each is its own needle.
const TOOLING_DIRS: &[[&str; 1]] = &[
    ["benchmarks"],
    ["benchmark"],
    ["bench"],
    ["benches"],
    ["docs"],
    ["doc"],
];

/// What to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Only the selected tests.
    Selected,
    /// Every test (see the reason).
    Full,
    /// Nothing: the diff touches no code, test or config.
    None,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Mode::Selected => "selected",
            Mode::Full => "full",
            Mode::None => "none",
        }
    }
}

/// The outcome of selection, before anything runs.
#[derive(Debug)]
pub(crate) struct Plan {
    pub base: String,
    pub mode: Mode,
    pub reason: Option<String>,
    pub changed: Vec<ChangedEntity>,
    pub unmapped: Vec<String>,
    /// The tests to run: the selection, or every test in full mode.
    pub tests: Vec<TestFile>,
    pub total_tests: usize,
}

pub fn run(args: VerifyArgs) -> Result<ExitCode> {
    if let Some(list) = &args.only {
        // `--dry-run` sets `list` after parsing: it must not run anything.
        return only::run(list, args.list);
    }
    if let Some(n) = args.history {
        // `--dry-run` sets `list` after parsing: it must not run anything.
        let run_skipped = args.run_skipped && !args.list;
        if args.run_skipped && args.list {
            eprintln!("yonk verify: --run-skipped would also run the tests each commit skips");
        }
        return history::run(n, &args.junit, args.json, run_skipped);
    }
    if args.learn {
        // `--dry-run` sets `list` after parsing: it must not run anything.
        if !args.list {
            return learn::run(args.base.as_deref(), args.report.as_deref());
        }
        eprintln!(
            "yonk verify: --learn would run every test; these are the ones the selection picks"
        );
    }
    let cwd = std::env::current_dir().context("reading current directory")?;
    let root = PathBuf::from(git(&cwd, &["rev-parse", "--show-toplevel"])?.trim());
    let base = merge_base(&root, args.base.as_deref())?;
    let mut log = FlakyLog::load(&root);
    if args.list && !args.json {
        // A warm daemon answers without building the map here.
        if let Some(ids) = crate::daemon::try_list(&root, &base) {
            // The daemon adds the per-function ids of Go `-run` commands,
            // so this matches the cold lookup ([`flaky_ids`]).
            warn_flaky(&log.history.flaky_among(&ids, &FlakyPolicy::default()));
            eprintln!("ran nothing: list only");
            return Ok(ExitCode::SUCCESS);
        }
    }
    let map = crate::daemon::test_map(&root)
        .with_context(|| format!("building the test map for {}", root.display()))?;
    let plan = plan_with_map(&root, &base, &map)?;
    let mut explanations = Vec::new();
    if let Some(target) = &args.why {
        let matches = |test: &TestFile| test.path == *target || test_id(&root, test) == *target;
        if !map.tests().iter().any(matches) {
            bail!("unknown test: {target}");
        }
        for change in &plan.changed {
            explanations.extend(
                map.explain_all(change)
                    .into_iter()
                    .filter(|e| matches(&e.test)),
            );
        }
        if !args.json {
            if !plan.tests.iter().any(matches) {
                println!("{target}: not selected");
            } else if plan.mode == Mode::Full {
                println!("{target}: {}", summary(&plan));
            }
            for explanation in explanations {
                println!("{}", chain(&explanation));
            }
            return Ok(ExitCode::SUCCESS);
        }
    }
    let ids: Vec<String> = plan
        .tests
        .iter()
        .map(|t| test_id(&root, t))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    // Built once: the flaky lookup needs the per-function ids of Go `-run`
    // commands, and a run reuses them.
    let cmds = commands(&root, &plan);
    let flaky = log
        .history
        .flaky_among(&flaky_ids(&ids, &cmds), &FlakyPolicy::default());

    if args.json {
        let mut report = plan_json(&root, &plan, &flaky);
        if let Some(target) = args.why {
            report["why"] = json!(target);
            report["explanations"] = json!(explanations);
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&crate::json_out::stamp("verify", report))?
        );
        return Ok(ExitCode::SUCCESS);
    }
    if args.list {
        for id in &ids {
            println!("{id}");
        }
        eprintln!("{}", summary(&plan));
        warn_flaky(&flaky);
        eprintln!("ran nothing: list only");
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!("{}", summary(&plan));
    warn_flaky(&flaky);
    run_tests(&root, cmds, &mut log, &flaky)
}

/// The hops of an explanation on one line.
fn chain(explanation: &Explanation) -> String {
    let hop = |h: &Hop| format!("{}:{}", h.path, h.entity.as_deref().unwrap_or("<module>"));
    let hops: Vec<String> = explanation.hops.iter().map(hop).collect();
    hops.join(" -> ")
}

/// One test runner invocation.
pub struct TestCommand {
    /// Repo-relative directory to run in (`""` is the root).
    pub dir: String,
    pub program: String,
    pub args: Vec<String>,
}

/// What `yonk verify` would run for a full run of the repository at `root`: each
/// framework's whole suite. For extensions (see [`crate::Extension`]).
pub fn full_test_commands(root: &Path) -> Result<Vec<TestCommand>> {
    let map = crate::daemon::test_map(root)
        .with_context(|| format!("building the test map for {}", root.display()))?;
    Ok(whole_suites(root, &map))
}

/// Each framework's whole suite, of the tests in `map`.
fn whole_suites(root: &Path, map: &TestMap) -> Vec<TestCommand> {
    let tests = map.tests();
    let plan = Plan {
        base: String::new(),
        mode: Mode::Full,
        reason: None,
        changed: Vec::new(),
        unmapped: Vec::new(),
        total_tests: tests.len(),
        tests,
    };
    let command = |c: RunCmd| TestCommand {
        dir: c.dir,
        program: c.program,
        args: c.args,
    };
    commands(root, &plan).into_iter().map(command).collect()
}

/// The history ids to check for flakiness: the selected test ids, then the
/// per-function ids of Go `-run` commands ([`RunCmd::history_ids`]).
fn flaky_ids(ids: &[String], cmds: &[RunCmd]) -> Vec<String> {
    let mut out = ids.to_vec();
    for cmd in cmds.iter().filter(|c| !c.funcs.is_empty()) {
        out.extend(cmd.history_ids());
    }
    out
}

/// The per-function history ids of the Go `-run` commands `plan` would run
/// (`./pkg#TestA`): what the warm daemon adds to its `--list` answer so
/// its flaky lookup matches [`flaky_ids`] (bead `yonk-6z6q`).
pub(crate) fn go_function_ids(root: &Path, plan: &Plan) -> Vec<String> {
    flaky_ids(&[], &commands(root, plan))
}

/// One line on what was selected and why.
pub(crate) fn summary(plan: &Plan) -> String {
    let short = &plan.base[..plan.base.len().min(10)];
    let mut s = format!(
        "yonk verify: base {short}, mode {}, {} of {} test files",
        plan.mode.as_str(),
        plan.tests.len(),
        plan.total_tests
    );
    if let Some(reason) = &plan.reason {
        s.push_str(&format!(" ({reason})"));
    }
    s
}

/// Select the tests the changes between `base` and the working tree reach.
pub(crate) fn plan(root: &Path, base: &str) -> Result<Plan> {
    let map = crate::daemon::test_map(root)
        .with_context(|| format!("building the test map for {}", root.display()))?;
    plan_with_map(root, base, &map)
}

fn plan_with_map(root: &Path, base: &str, map: &TestMap) -> Result<Plan> {
    let mut considered = changed_paths(root, base)?;
    considered.retain(|path| !is_inert(path));
    let mut changed = Vec::new();
    for path in &considered {
        if Language::from_path(Path::new(path)).is_none() {
            // Unknown to the map: reported as unmapped, which forces a full run.
            changed.push(ChangedEntity::file(path));
        } else {
            changed.extend(diff_path(root, base, path));
        }
    }
    Ok(plan_changes(root, base, map, &considered, changed))
}

/// The tests that `changed` reach. `considered` are the paths that changed, without
/// the [inert](is_inert) ones.
fn plan_changes(
    root: &Path,
    base: &str,
    map: &TestMap,
    considered: &[String],
    changed: Vec<ChangedEntity>,
) -> Plan {
    let code_changed = considered
        .iter()
        .any(|path| Language::from_path(Path::new(path)).is_some());
    let all = map.tests();
    let total_tests = all.len();
    let full = |changed, unmapped, reason: String| Plan {
        base: base.to_string(),
        mode: Mode::Full,
        reason: Some(reason),
        changed,
        unmapped,
        tests: all.clone(),
        total_tests,
    };

    if considered.is_empty() {
        return Plan {
            base: base.to_string(),
            mode: Mode::None,
            reason: Some("no code, test or config changes".into()),
            changed,
            unmapped: Vec::new(),
            tests: Vec::new(),
            total_tests,
        };
    }
    let selection = map.affected(&changed);
    if !selection.unmapped.is_empty() {
        let reason = format!(
            "changed paths outside the test map: {}",
            preview(&selection.unmapped)
        );
        return full(changed, selection.unmapped, reason);
    }
    if let Some(path) = map.reached_bun_preload(&changed) {
        let reason = format!("changes reach the Bun preload {path}");
        return full(changed, Vec::new(), reason);
    }
    // A guess may add tests, never stand in for the whole suite.
    if !selection.tests.is_empty() {
        let unscanned = map.only_guessed(&changed);
        if !unscanned.is_empty() {
            let reason = format!(
                "changed code reaches tests only through {}, which could not be parsed",
                preview(&unscanned)
            );
            return full(changed, Vec::new(), reason);
        }
    }
    if selection.tests.is_empty() && code_changed && !changed.is_empty() {
        match unreachable_tooling(root, considered, map) {
            Some(reason) => {
                return Plan {
                    base: base.to_string(),
                    mode: Mode::None,
                    reason: Some(reason),
                    changed,
                    unmapped: Vec::new(),
                    tests: Vec::new(),
                    total_tests,
                }
            }
            None => {
                let reason = "changed code reaches no test".to_string();
                return full(changed, Vec::new(), reason);
            }
        }
    }
    let mode = if selection.tests.is_empty() {
        Mode::None
    } else {
        Mode::Selected
    };
    Plan {
        base: base.to_string(),
        mode,
        reason: (mode == Mode::None).then(|| "changes reach no test".to_string()),
        changed,
        unmapped: Vec::new(),
        tests: selection.tests,
        total_tests,
    }
}

/// The reason to run nothing when every changed path is dev tooling (see
/// [`tooling_needles`]) that reaches no test, or `None` to run the full suite.
///
/// The static graph can miss edges (dynamic imports, `runpy`, a test that
/// shells out to `nox`), so no other code file in the worktree (tracked or
/// untracked, tests, conftests and helpers alike) may name the tooling: if
/// any mentions one of its needles, or a file can't be listed or read, the
/// full suite runs. Only other tooling files are exempt, and so is a file in
/// a top-level directory that is dev tooling too (see [`tooling_dir`]):
/// `tasks/asv_summary.py` printing "All benchmarks:" in packaging (bead
/// `yonk-7go5`). Such a directory joins the tooling, so its name and the
/// mentioning file's stem become needles in turn.
fn unreachable_tooling(root: &Path, paths: &[String], map: &TestMap) -> Option<String> {
    let mut needles: Vec<String> = Vec::new();
    for path in paths {
        needles.extend(tooling_needles(path)?.iter().map(|n| n.to_string()));
    }
    let listing = git_bytes(
        root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )?;
    let read = |file: &str| match std::fs::read(root.join(file)) {
        Ok(text) => Ok(Some(String::from_utf8_lossy(&text).into_owned())),
        // Deleted in the worktree: nothing left to load the tooling.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    };
    let mut code = Vec::new();
    let mut texts = Vec::new();
    let mut configs = Vec::new();
    for file in listing.split(|b| *b == 0).filter(|f| !f.is_empty()) {
        let file = std::str::from_utf8(file).ok()?;
        let name = file.rsplit('/').next().unwrap_or(file);
        if Language::from_path(Path::new(file)).is_some() && tooling_needles(file).is_none() {
            code.push(file);
            if let Some(text) = read(file).ok()? {
                texts.push((file, text));
            }
        } else if RUNNER_CONFIGS.contains(&name) && tooling_needles(file).is_none() {
            configs.extend(read(file).ok()?.map(|text| (name, text)));
        }
    }
    let base_needles = needles.clone();
    let mut extra_dirs: Vec<&str> = Vec::new();
    let mut extra_needles: Vec<String> = Vec::new();
    // Each pass either finds no mention (done) or exempts one more directory.
    loop {
        let in_extra = |f: &str| {
            f.split_once('/')
                .is_some_and(|(dir, _)| extra_dirs.contains(&dir))
        };
        let names = |text: &str| needles.iter().any(|n| text.contains(n.as_str()));
        let Some(&(file, _)) = texts.iter().find(|(f, t)| !in_extra(f) && names(t)) else {
            break;
        };
        if extra_dirs.len() >= MAX_EXTRA_TOOLING_DIRS {
            return None;
        }
        let dir = tooling_dir(file, &code, map)?;
        // The directory, and every file in it that names the tooling, by
        // stem: other code may run such a file by name.
        let prefix = format!("{dir}/");
        let mut new = vec![dir.to_string()];
        for (f, t) in &texts {
            if f.starts_with(&prefix) && names(t) {
                new.extend(
                    Path::new(f)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(str::to_string),
                );
            }
        }
        extra_dirs.push(dir);
        needles.extend(new.iter().cloned());
        extra_needles.extend(new);
    }
    // Runner config may load the tooling or an exempt directory before or
    // during tests (`pretest` scripts, `globalSetup`, `-p tasks.plugin`, a
    // Makefile `test` target running `nox`), and doctests in either are tests
    // the map doesn't see. The original needles are searched for as words in
    // only what a test run reaches (bead `yonk-prwr`): a `docs` extra or a
    // `docs` script alone doesn't name the docs build.
    for (name, text) in &configs {
        let lines = runner_lines(name, text);
        if DOCTEST_FLAGS.iter().any(|f| lines.contains(f))
            || extra_needles.iter().any(|n| lines.contains(n.as_str()))
        {
            return None;
        }
        let reached = runner_config::test_text(name, text);
        if base_needles
            .iter()
            .any(|n| runner_config::names_word(&reached, n))
        {
            return None;
        }
    }
    Some(format!(
        "changed dev tooling reaches no test: {}",
        preview(paths)
    ))
}

/// Non-code files that tell test runners what to load. None may enable
/// doctests, name a directory that joined the tooling, or run the tooling
/// from what a test run reaches (see [`runner_config::test_text`]).
const RUNNER_CONFIGS: &[&str] = &[
    "package.json",
    "pyproject.toml",
    "setup.cfg",
    "pytest.ini",
    "tox.ini",
    "Makefile",
    "makefile",
    "GNUmakefile",
    "justfile",
    "Justfile",
];

/// pytest options that collect doctests from code files.
const DOCTEST_FLAGS: &[&str] = &["doctest-modules", "doctest-glob"];

/// Sections of INI/TOML config that only drive linters and formatters.
const LINT_SECTIONS: &[&str] = &[
    "ruff",
    "flake8",
    "mypy",
    "isort",
    "black",
    "pylint",
    "coverage",
    "codespell",
    "pyright",
    "bandit",
    "pydocstyle",
    "pycodestyle",
    "typos",
    "towncrier",
    "bumpversion",
    "check-manifest",
];

/// The text of runner config `name` that can load code: all of it, except
/// that INI/TOML sections only linters read (`[tool.ruff.lint.per-file-ignores]`
/// listing `tasks/*.py`) are dropped.
fn runner_lines(name: &str, text: &str) -> String {
    if ![".toml", ".cfg", ".ini"].iter().any(|e| name.ends_with(e)) {
        return text.to_string();
    }
    let mut out = String::new();
    let mut lint = false;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with('[') {
            let header = t.to_ascii_lowercase();
            lint = LINT_SECTIONS.iter().any(|s| header.contains(s));
        }
        if !lint {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// How many extra top-level directories [`unreachable_tooling`] may treat as
/// dev tooling before it gives up and runs the full suite.
const MAX_EXTRA_TOOLING_DIRS: usize = 4;

/// The top-level directory of `file` if that whole directory is dev tooling
/// that no test reaches, so `file` naming other tooling can't make a test
/// load it: `file` is under a top-level directory, and of the code files in
/// that directory (`code` lists them) none has a path part that looks like
/// tests (`test*`, `conftest.py`, Python startup hooks), none reaches a
/// test, and none is unknown to the map. `None` otherwise (root files too:
/// they may be shipped single-module packages or runner config).
fn tooling_dir<'a>(file: &'a str, code: &[&str], map: &TestMap) -> Option<&'a str> {
    let (dir, _) = file.split_once('/')?;
    let testish = |part: &str| {
        let part = part.to_ascii_lowercase();
        part.starts_with("test")
            || part.starts_with("__test")
            || matches!(
                part.as_str(),
                "conftest.py" | "sitecustomize.py" | "usercustomize.py"
            )
    };
    let prefix = format!("{dir}/");
    let mut members = Vec::new();
    for f in code.iter().filter(|f| f.starts_with(&prefix)) {
        if f.split('/').any(testish) {
            return None;
        }
        members.push(ChangedEntity::file(*f));
    }
    let reach = map.affected(&members);
    (reach.tests.is_empty() && reach.unmapped.is_empty()).then_some(dir)
}

/// The words other code would use to reach repo-relative `path` if it is
/// dev tooling: for a [`TOOLING_FILES`] entry at the root, its stem and the
/// command that runs it; for a file under a [`TOOLING_DIRS`] entry, the
/// directory. `None` for anything else, including any `conftest.py` (test
/// setup such as docs doctests the map can't see).
fn tooling_needles(path: &str) -> Option<&'static [&'static str]> {
    if path == "conftest.py" || path.ends_with("/conftest.py") {
        return None;
    }
    match path.split_once('/') {
        None => TOOLING_FILES
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, needles)| *needles),
        Some((dir, rest)) if !rest.is_empty() => {
            TOOLING_DIRS.iter().find(|d| d[0] == dir).map(|d| &d[..])
        }
        Some(_) => None,
    }
}

/// The first few items of `items`, for a reason line.
fn preview(items: &[String]) -> String {
    let mut s = items.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    if items.len() > 3 {
        s.push_str(&format!(" and {} more", items.len() - 3));
    }
    s
}

fn is_inert(path: &str) -> bool {
    let path = Path::new(path);
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| INERT_NAMES.contains(&n))
    {
        return true;
    }
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| INERT_EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

/// The changed entities of one supported source file. Anything that can't
/// be read or diffed counts as a whole-file change.
fn diff_path(root: &Path, base: &str, path: &str) -> Vec<ChangedEntity> {
    let whole = || vec![ChangedEntity::file(path)];
    let new = match std::fs::read(root.join(path)) {
        Ok(bytes) => bytes,
        // Deleted: the map doesn't know it, so it is unmapped.
        Err(_) => return whole(),
    };
    let Some(old) = git_bytes(root, &["cat-file", "blob", &format!("{base}:{path}")]) else {
        // Added (or unreadable at the base).
        return whole();
    };
    match (std::str::from_utf8(&old), std::str::from_utf8(&new)) {
        (Ok(old), Ok(new)) => diff_entities(path, old, new),
        _ => whole(),
    }
}

/// Repo-relative paths that differ between `base` and the working tree,
/// including untracked (not ignored) files. Sorted and unique.
fn changed_paths(root: &Path, base: &str) -> Result<Vec<String>> {
    let tracked = git(
        root,
        &["diff", "--name-only", "--no-renames", "-z", base, "--"],
    )?;
    let untracked = git(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let paths: BTreeSet<String> = tracked
        .split('\0')
        .chain(untracked.split('\0'))
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    Ok(paths.into_iter().collect())
}

/// The commit to diff against: the merge base of `base` (or the first
/// default ref that exists) and `HEAD`.
fn merge_base(root: &Path, base: Option<&str>) -> Result<String> {
    let refs: Vec<&str> = match base {
        Some(b) => vec![b],
        None => DEFAULT_BASES.to_vec(),
    };
    for r in &refs {
        let spec = format!("{r}^{{commit}}");
        if git(root, &["rev-parse", "--verify", "--quiet", &spec]).is_err() {
            continue;
        }
        let mb = git(root, &["merge-base", r, "HEAD"])
            .with_context(|| format!("finding the merge base of {r} and HEAD"))?;
        return Ok(mb.trim().to_string());
    }
    match base {
        Some(b) => bail!("unknown base ref {b:?}"),
        None => bail!(
            "no base ref found (tried {}); pass --base <ref>",
            DEFAULT_BASES.join(", ")
        ),
    }
}

/// Run git in `dir`; stdout on success.
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    String::from_utf8(out.stdout).context("git printed non-UTF-8 output")
}

fn git_bytes(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// The id a test file is listed and run under: its repo-relative path, or
/// for Go its package (`./dir`, relative to its module).
pub(crate) fn test_id(root: &Path, test: &TestFile) -> String {
    match test.framework {
        Framework::GoTest => {
            let dir = parent(&test.path);
            let module = nearest(root, dir, "go.mod");
            let rel = dir
                .strip_prefix(module.as_str())
                .unwrap_or(dir)
                .trim_start_matches('/');
            let pkg = if rel.is_empty() {
                ".".to_string()
            } else {
                format!("./{rel}")
            };
            if module.is_empty() {
                pkg
            } else {
                format!("{module}:{pkg}")
            }
        }
        _ => test.path.clone(),
    }
}

fn plan_json(root: &Path, plan: &Plan, flaky: &[FlakyTest]) -> serde_json::Value {
    let changed: Vec<_> = plan
        .changed
        .iter()
        .map(|c| json!({ "path": c.path, "entity": c.entity }))
        .collect();
    let tests: Vec<_> = plan
        .tests
        .iter()
        .map(|t| json!({ "id": test_id(root, t), "path": t.path, "framework": t.framework }))
        .collect();
    json!({
        "base": plan.base,
        "head": "worktree",
        "mode": plan.mode.as_str(),
        "reason": plan.reason,
        "changed_entities": changed,
        "unmapped": plan.unmapped,
        "tests": tests,
        "total_tests": plan.total_tests,
        "selected": plan.tests.len(),
        // Reported only: every flaky test is still in `tests` and still runs
        // (a Go `./pkg#TestA` id is a function of package `./pkg` there).
        "flaky": flaky,
    })
}

/// One runner invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunCmd {
    /// Repo-relative directory to run in (`""` is the root).
    pub dir: String,
    pub program: String,
    pub args: Vec<String>,
    /// The ids ([`test_id`]) of the selected tests this command runs.
    pub tests: Vec<String>,
    /// Whether the command runs exactly `tests` and nothing else, so a
    /// failure can only come from one of them (not in full mode, nor for a
    /// `cargo test` of a whole package, nor for pytest paths with a `[`).
    pub exact: bool,
    /// The Go test functions a `go test -run` command is limited to, sorted;
    /// empty for every other command (bead `yonk-wl62`).
    pub funcs: Vec<String>,
    /// For a `-run` command whose packages run different functions (bead
    /// `yonk-ll97`): each package's own `pkg#Func` history ids. Empty means
    /// every package runs every one of [`RunCmd::funcs`].
    pub run_ids: Vec<String>,
}

impl RunCmd {
    /// The ids this command's outcome is recorded under in the flaky
    /// history: [`RunCmd::tests`], or for a Go `-run` command one id per
    /// package and selected function (`./pkg#TestA`), so a subset run never
    /// shares a history with whole-package runs of the same package.
    pub(crate) fn history_ids(&self) -> Vec<String> {
        if self.funcs.is_empty() {
            return self.tests.clone();
        }
        if !self.run_ids.is_empty() {
            return self.run_ids.clone();
        }
        self.tests
            .iter()
            .flat_map(|t| self.funcs.iter().map(move |f| format!("{t}#{f}")))
            .collect()
    }
}

/// The runner invocations for `plan`: per framework, and per package root
/// (JS `package.json`, Go `go.mod`). In full mode, each framework present
/// runs its whole suite.
pub(crate) fn commands(root: &Path, plan: &Plan) -> Vec<RunCmd> {
    // (framework, run dir) -> (test files relative to that dir, test ids).
    type Group = (BTreeSet<String>, BTreeSet<String>);
    let mut groups: BTreeMap<(Framework, String), Group> = BTreeMap::new();
    // Go module dir -> package item -> its selected test files.
    let mut go_pkgs: BTreeMap<String, GoPackages> = BTreeMap::new();
    for t in &plan.tests {
        let markers: &[&str] = match t.framework {
            Framework::Vitest | Framework::Jest | Framework::Bun => &["package.json"],
            Framework::GoTest => &["go.mod"],
            Framework::CargoTest => &["Cargo.toml"],
            Framework::JUnit => JAVA_BUILDS,
            Framework::Pytest => &[],
        };
        let dir = nearest_any(root, parent(&t.path), markers);
        let rel = t
            .path
            .strip_prefix(dir.as_str())
            .unwrap_or(&t.path)
            .trim_start_matches('/');
        let item = match t.framework {
            Framework::GoTest => match parent(rel) {
                "" => ".".to_string(),
                d => format!("./{d}"),
            },
            Framework::CargoTest => cargo_test_target(rel),
            Framework::JUnit => java_class(rel),
            // A bare path is a name filter to Bun.
            Framework::Bun => format!("./{rel}"),
            _ => rel.to_string(),
        };
        if t.framework == Framework::GoTest {
            let pkg = go_pkgs
                .entry(dir.clone())
                .or_default()
                .entry(item.clone())
                .or_default();
            pkg.0.insert(t.path.clone());
            pkg.1.insert(test_id(root, t));
        }
        let group = groups.entry((t.framework, dir)).or_default();
        group.0.insert(item);
        group.1.insert(test_id(root, t));
    }
    let full = plan.mode == Mode::Full;
    groups
        .into_iter()
        .flat_map(|((framework, dir), (items, tests))| {
            if framework == Framework::GoTest && !full {
                if let Some(pkgs) = go_pkgs.get(&dir) {
                    return go_commands(root, &dir, pkgs);
                }
            }
            let items: Vec<String> = items.into_iter().collect();
            let whole_package =
                framework == Framework::CargoTest && items.iter().any(String::is_empty);
            // A bracketed pytest path is selected by a pattern that can match
            // other files too (see `pytest_args`).
            let by_pattern =
                framework == Framework::Pytest && items.iter().any(|i| i.contains('['));
            let exact = !full && !whole_package && !by_pattern;
            let gradle: String;
            let (program, mut args): (&str, Vec<String>) = match framework {
                // `--no-install`: never fetch a runner from the network.
                Framework::Vitest => ("npx", strs(&["--no-install", "vitest", "run"])),
                Framework::Jest => ("npx", strs(&["--no-install", "jest"])),
                Framework::Bun => ("bun", strs(&["test"])),
                Framework::Pytest => ("pytest", Vec::new()),
                Framework::GoTest => ("go", strs(&["test"])),
                Framework::CargoTest => ("cargo", strs(&["test"])),
                Framework::JUnit if root.join(&dir).join("pom.xml").is_file() => {
                    ("mvn", strs(&["test"]))
                }
                Framework::JUnit => {
                    gradle = gradle_program(root, &dir);
                    (gradle.as_str(), strs(&["test"]))
                }
            };
            if full {
                if framework == Framework::GoTest {
                    args.push("./...".into());
                } else if framework == Framework::Bun && !bun_runs_only(&plan.tests, &dir, &items) {
                    args.extend(items);
                }
            } else if framework == Framework::CargoTest {
                // Unit tests (an empty item) need the whole package; integration
                // test crates can run alone.
                if !items.iter().any(String::is_empty) {
                    for item in &items {
                        args.push("--test".into());
                        args.push(item.clone());
                    }
                }
            } else if framework == Framework::JUnit {
                if program == "mvn" {
                    args.push(format!("-Dtest={}", items.join(",")));
                    args.push("-Dsurefire.failIfNoSpecifiedTests=false".into());
                } else {
                    for item in &items {
                        args.push("--tests".into());
                        args.push(item.clone());
                    }
                }
            } else if framework == Framework::Pytest {
                args.extend(pytest_args(&items));
            } else {
                if framework == Framework::Jest {
                    args.push("--runTestsByPath".into());
                }
                args.extend(items);
            }
            vec![RunCmd {
                dir,
                program: program.to_string(),
                args,
                tests: tests.into_iter().collect(),
                exact,
                funcs: Vec::new(),
                run_ids: Vec::new(),
            }]
        })
        .collect()
}

/// Whether a bare `bun test` in `dir` runs exactly `items` (its Bun tests, as
/// `./path`), going by the JavaScript tests of the plan. It searches nested
/// packages too, and takes files of other runners for its own.
fn bun_runs_only(tests: &[TestFile], dir: &str, items: &[String]) -> bool {
    let below = |path: &str| {
        dir.is_empty()
            || path
                .strip_prefix(dir)
                .is_some_and(|rest| rest.starts_with('/'))
    };
    // Distinct tests: `items` is a set, and one path may have two runners.
    let js: BTreeSet<_> = tests
        .iter()
        .filter(|t| {
            matches!(
                t.framework,
                Framework::Vitest | Framework::Jest | Framework::Bun
            ) && below(&t.path)
        })
        .map(|t| (t.framework, t.path.as_str()))
        .collect();
    js.len() == items.len() && items.iter().all(|item| bun_finds(item))
}

/// Whether Bun finds the test file at `path` by name.
fn bun_finds(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let stem = file.rsplit_once('.').map_or("", |(stem, _)| stem);
    [".test", "_test", ".spec", "_spec"]
        .iter()
        .any(|marker| stem.ends_with(marker))
}

/// Go package item (`.`, `./pkg`) -> (its selected repo-relative test
/// files, their test ids).
type GoPackages = BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)>;

/// The `go test` commands for the selected packages of one module (bead
/// yonk-85m.12). A package whose selected files name their test functions
/// runs only those, with `-run '^(TestA|TestB)$'`. A package runs whole when
/// every one of its test files is selected, when any of its test files has
/// `TestMain`, when a selected file holds suite methods or `var _ =`
/// registrations, or when anything is uncertain (a file that can't be
/// listed, read or parsed, or a selection with no test functions): those
/// share one plain `go test` command. A module's Go commands run
/// concurrently (bead yonk-uqt1), their output printed one command at a time. Test ids stay per package
/// either way; a `-run` command also carries its function names
/// ([`RunCmd::funcs`]), the unit of its flaky history.
///
/// `-run` packages share one command whenever the union of their names
/// matches, in each of them, exactly the functions selected there (bead
/// yonk-ll97): one `go test` builds and runs its packages in parallel, so a
/// selection spanning packages is not slower than `go test ./...`. A
/// package one of whose other functions shares a name in that union starts
/// a separate command instead, so no command runs an unselected test.
fn go_commands(root: &Path, dir: &str, pkgs: &GoPackages) -> Vec<RunCmd> {
    let mut whole: (Vec<String>, BTreeSet<String>) = Default::default();
    let mut groups: Vec<GoRunGroup> = Vec::new();
    for (item, (files, ids)) in pkgs {
        match go_selected_funcs(root, files) {
            Some((selected, all)) => {
                let pkg = GoRunPkg {
                    item: item.clone(),
                    ids: ids.clone(),
                    selected,
                    all,
                };
                match groups.iter_mut().find(|g| g.admits(&pkg)) {
                    Some(group) => {
                        group.names.extend(pkg.selected.iter().cloned());
                        group.pkgs.push(pkg);
                    }
                    None => groups.push(GoRunGroup {
                        names: pkg.selected.clone(),
                        pkgs: vec![pkg],
                    }),
                }
            }
            None => {
                whole.0.push(item.clone());
                whole.1.extend(ids.iter().cloned());
            }
        }
    }
    let cmd = |items: Vec<String>, ids: BTreeSet<String>, funcs: Vec<String>, run_ids| {
        let mut args = strs(&["test"]);
        args.extend(items);
        if !funcs.is_empty() {
            let alts: Vec<String> = funcs.iter().map(|n| regex_quote(n)).collect();
            args.push("-run".into());
            args.push(format!("^({})$", alts.join("|")));
        }
        RunCmd {
            dir: dir.to_string(),
            program: "go".into(),
            args,
            tests: ids.into_iter().collect(),
            exact: true,
            funcs,
            run_ids,
        }
    };
    let mut out = Vec::new();
    if !whole.0.is_empty() {
        out.push(cmd(whole.0, whole.1, Vec::new(), Vec::new()));
    }
    for group in groups {
        let mut run_ids = BTreeSet::new();
        let mut ids = BTreeSet::new();
        let mut items = Vec::new();
        for pkg in group.pkgs {
            for id in &pkg.ids {
                run_ids.extend(pkg.selected.iter().map(|f| format!("{id}#{f}")));
            }
            ids.extend(pkg.ids);
            items.push(pkg.item);
        }
        // Every package runs every name: the plain product, as before.
        if group.names.len() * ids.len() == run_ids.len() {
            run_ids.clear();
        }
        let funcs = group.names.into_iter().collect();
        out.push(cmd(items, ids, funcs, run_ids.into_iter().collect()));
    }
    out
}

/// One package limited to some of its test functions.
struct GoRunPkg {
    item: String,
    ids: BTreeSet<String>,
    /// The functions to run.
    selected: BTreeSet<String>,
    /// Every test function of the package.
    all: BTreeSet<String>,
}

/// Packages that share one `go test -run` command.
struct GoRunGroup {
    /// The union of the packages' selected functions: the `-run` names.
    names: BTreeSet<String>,
    pkgs: Vec<GoRunPkg>,
}

impl GoRunGroup {
    /// Whether `pkg` can join without any package, `pkg` included, running
    /// a function it did not select.
    fn admits(&self, pkg: &GoRunPkg) -> bool {
        let runs_only_selected =
            |p: &GoRunPkg, name: &String| p.selected.contains(name) || !p.all.contains(name);
        self.names.iter().all(|n| runs_only_selected(pkg, n))
            && pkg
                .selected
                .iter()
                .all(|n| self.pkgs.iter().all(|p| runs_only_selected(p, n)))
    }
}

/// The test functions to pass to `-run` for one package's selected test
/// files, with every test function of the package, or `None` when the whole
/// package must run. Each test file of the package directory is read and
/// parsed once.
fn go_selected_funcs(
    root: &Path,
    files: &BTreeSet<String>,
) -> Option<(BTreeSet<String>, BTreeSet<String>)> {
    let pkg_dir = parent(files.iter().next()?);
    let mut all: Vec<String> = std::fs::read_dir(root.join(pkg_dir))
        .ok()?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|name| name.ends_with("_test.go"))
        .map(|name| {
            if pkg_dir.is_empty() {
                name
            } else {
                format!("{pkg_dir}/{name}")
            }
        })
        .collect();
    all.sort();
    // Every test file selected (or a selected one not on disk): the plain
    // package run is both exact and certain.
    if files.iter().any(|f| all.binary_search(f).is_err()) || all.len() == files.len() {
        return None;
    }
    let mut names = BTreeSet::new();
    let mut every = BTreeSet::new();
    for path in &all {
        let src = std::fs::read_to_string(root.join(path)).ok()?;
        let funcs = yonk_core::verify::go::test_functions(&src)?;
        if funcs.has_main {
            return None;
        }
        if files.contains(path) {
            if funcs.indirect {
                return None;
            }
            names.extend(funcs.names.iter().cloned());
        }
        every.extend(funcs.names);
    }
    if names.is_empty() {
        return None;
    }
    Some((names, every))
}

/// `name` with Go regexp (RE2) metacharacters escaped. Go identifiers have
/// none, so this is a guard, not a rewrite.
fn regex_quote(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if r"\.+*?()|[]{}^$/".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The pytest arguments that run the test files `items`: the paths
/// themselves, unless one holds a `[` (bead `yonk-ex5u6`).
///
/// pytest 9 reads a `[` anywhere in a path argument as a parameter list and
/// stops before running any test ("path cannot contain [] parametrization").
/// So such a file is reached through the nearest directory above it without
/// a `[`, and `python_files` limits collection to the selected files. A
/// pattern can also match a file of the same name deeper in the tree, which
/// runs a test too many, never one too few. Checked with pytest 6.2.5, 7.4.4,
/// 8.0.0, 8.4.2, 9.0.0 and 9.2.0.
fn pytest_args(items: &[String]) -> Vec<String> {
    if !items.iter().any(|i| i.contains('[')) {
        return items.to_vec();
    }
    let mut dirs = BTreeSet::new();
    let mut targets = BTreeSet::new();
    for item in items {
        let target = match item.split_once('[') {
            Some((before, _)) => {
                let dir = before.rsplit_once('/').map_or(".", |(dir, _)| dir);
                dirs.insert(dir);
                dir
            }
            None => item.as_str(),
        };
        targets.insert(target);
    }
    // Given both `app` and `app/test_a.py`, pytest 8.4.2 silently skips tests,
    // so no target may lie below another.
    let covered = |target: &str| {
        dirs.iter().any(|dir| {
            let below = target.strip_prefix(dir).is_some_and(|t| t.starts_with('/'));
            below || (*dir == "." && target != ".")
        })
    };
    // Every item needs a pattern: its own target may have been dropped.
    let patterns: Vec<String> = items.iter().map(|i| pytest_pattern(i)).collect();
    let mut args = vec![
        "-o".to_string(),
        format!("python_files={}", patterns.join(" ")),
        // The defaults skip `build`, `dist` and dot directories, and with them
        // any selected test inside.
        "-o".to_string(),
        "norecursedirs=node_modules .git".to_string(),
    ];
    args.extend(
        targets
            .iter()
            .filter(|t| !covered(t))
            .map(|t| t.to_string()),
    );
    args
}

/// `path` as a `python_files` entry: glob characters escaped, then quoted,
/// because pytest splits the value with `shlex`.
fn pytest_pattern(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 8);
    out.push('\'');
    for c in path.chars() {
        match c {
            '*' => out.push_str("[*]"),
            '?' => out.push_str("[?]"),
            '[' => out.push_str("[[]"),
            '\'' => out.push_str(r#"'"'"'"#),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

fn strs(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// Split `cmds` into batches that run together: consecutive `go` commands in
/// one directory (a module's whole-package and `-run` commands, bead
/// yonk-uqt1). Each package is in exactly one of them, so running them at
/// once is no riskier than `go test` running packages in parallel. Every
/// other command is a batch of its own.
fn parallel_batches(cmds: &[RunCmd]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (i, cmd) in cmds.iter().enumerate() {
        if let Some(last) = out.last_mut() {
            let prev = &cmds[last.end - 1];
            if cmd.program == "go" && prev.program == "go" && prev.dir == cmd.dir {
                last.end = i + 1;
                continue;
            }
        }
        out.push(i..i + 1);
    }
    out
}

/// Run every command at once, capturing output; results are in command
/// order. A thread panic becomes an error, never a success.
fn run_parallel(root: &Path, cmds: &[RunCmd]) -> Vec<io::Result<std::process::Output>> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = cmds
            .iter()
            .map(|cmd| {
                // Fallible spawn: running out of threads is an error for
                // that command, not a panic.
                std::thread::Builder::new().spawn_scoped(scope, move || {
                    Command::new(&cmd.program)
                        .args(&cmd.args)
                        .current_dir(root.join(&cmd.dir))
                        .output()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| match h {
                Ok(h) => h
                    .join()
                    .unwrap_or_else(|_| Err(io::Error::other("runner thread panicked"))),
                Err(e) => Err(e),
            })
            .collect()
    })
}

/// The error for a runner that could not be started.
fn not_started(program: &str, e: io::Error) -> anyhow::Error {
    if program == "bun" && e.kind() == io::ErrorKind::NotFound {
        return anyhow::anyhow!(
            "bun is not installed or not on PATH; install it from https://bun.sh"
        );
    }
    anyhow::Error::new(e).context(format!("starting {program} (is it installed?)"))
}

/// Run every runner command; the exit code is 0 only if all pass, flaky
/// tests included. Each command's outcome goes into the flaky history.
fn run_tests(
    root: &Path,
    cmds: Vec<RunCmd>,
    log: &mut FlakyLog,
    flaky: &[FlakyTest],
) -> Result<ExitCode> {
    // Taken before anything runs: the inputs the tests see.
    let fingerprint = worktree_fingerprint(root);
    let passed = run_recorded(root, &cmds, log, flaky, fingerprint.as_deref())?;
    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

/// Say on stderr which command starts.
fn announce(cmd: &RunCmd) {
    eprintln!(
        "yonk verify: running `{} {}` in {}",
        cmd.program,
        cmd.args.join(" "),
        if cmd.dir.is_empty() { "." } else { &cmd.dir }
    );
}

/// [`run_tests`] for a worktree whose `fingerprint` is already known (`None`
/// records nothing). Whether every command passed.
fn run_recorded(
    root: &Path,
    cmds: &[RunCmd],
    log: &mut FlakyLog,
    flaky: &[FlakyTest],
    fingerprint: Option<&str>,
) -> Result<bool> {
    let mut failed = false;
    let mut failed_flaky: BTreeSet<&str> = BTreeSet::new();
    let mut note = |cmd: &RunCmd, success: bool, history: &mut History| {
        if let Some(fp) = fingerprint {
            record_outcome(history, cmd, success, fp);
        }
        if !success {
            failed = true;
            let ran = cmd.history_ids();
            failed_flaky.extend(
                flaky
                    .iter()
                    .filter(|f| cmd.tests.contains(&f.id) || ran.contains(&f.id))
                    .map(|f| f.id.as_str()),
            );
        }
    };
    let mut start_error: Option<anyhow::Error> = None;
    for batch in parallel_batches(cmds) {
        let group = &cmds[batch];
        if let [cmd] = group {
            announce(cmd);
            let status = Command::new(&cmd.program)
                .args(&cmd.args)
                .current_dir(root.join(&cmd.dir))
                .status()
                .map_err(|e| not_started(&cmd.program, e))?;
            note(cmd, status.success(), &mut log.history);
            continue;
        }
        for cmd in group {
            announce(cmd);
        }
        let results = run_parallel(root, group);
        for (cmd, result) in group.iter().zip(results) {
            match result {
                Ok(output) => {
                    let _ = io::stdout().write_all(&output.stdout);
                    let _ = io::stderr().write_all(&output.stderr);
                    note(cmd, output.status.success(), &mut log.history);
                }
                Err(e) => {
                    start_error.get_or_insert_with(|| not_started(&cmd.program, e));
                }
            }
        }
        if start_error.is_some() {
            break;
        }
    }
    if let Some(e) = start_error {
        if fingerprint.is_some() {
            log.save();
        }
        return Err(e);
    }
    if fingerprint.is_some() {
        log.save();
    }
    if !failed_flaky.is_empty() {
        let names: Vec<&str> = failed_flaky.into_iter().collect();
        eprintln!(
            "yonk verify: a failing run includes known flaky tests ({}); the failure still counts, rerun to confirm",
            names.join(", ")
        );
    }
    Ok(!failed)
}

// ---------------------------------------------------------------------------
// Flaky tracking (bead `yonk-i17j`, on `yonk_core::verify::flaky`).

/// The repo's flaky history and where it is saved (`None` outside git).
pub(crate) struct FlakyLog {
    path: Option<PathBuf>,
    pub history: History,
}

impl FlakyLog {
    /// Load the history from the common git dir of `root`. A missing or
    /// broken file is an empty history: tracking never breaks verify.
    pub(crate) fn load(root: &Path) -> FlakyLog {
        let path = yonk_core::stats::find_git_common_dir(root, None, None)
            .map(|common| flaky::history_path(&common));
        let history = path.as_deref().map_or_else(History::new, History::load);
        FlakyLog { path, history }
    }

    /// Save the history; a failure is a warning, never an error.
    fn save(&self) {
        let Some(path) = &self.path else { return };
        if let Err(e) = self.history.save(path) {
            eprintln!(
                "yonk verify: could not save the flaky-test history to {}: {e}",
                path.display()
            );
        }
    }
}

/// Print one warning per flaky test in the selection. They still run.
fn warn_flaky(flaky: &[FlakyTest]) {
    for f in flaky {
        eprintln!(
            "yonk verify: {} (still run; a failure still counts)",
            f.message()
        );
    }
}

/// Record one runner command's outcome for the tests it ran
/// ([`RunCmd::history_ids`]), under `fingerprint`. A pass is a pass for
/// each of them. A failure is recorded only when the command ran exactly
/// one test (one Go function, for a `-run` command), because otherwise it
/// is not known which test failed. Returns how many runs were recorded.
fn record_outcome(history: &mut History, cmd: &RunCmd, passed: bool, fingerprint: &str) -> usize {
    let ids = cmd.history_ids();
    if passed {
        for id in &ids {
            history.record(id, Outcome::Pass, fingerprint);
        }
        return ids.len();
    }
    match ids.as_slice() {
        [id] if cmd.exact => {
            history.record(id, Outcome::Fail, fingerprint);
            1
        }
        _ => 0,
    }
}

/// Untracked paths left out of [`worktree_fingerprint`]: runner caches and
/// build output that tests write themselves (`.pytest_cache`, `__pycache__`,
/// `node_modules`, ...). Counting them would change the fingerprint between
/// two runs of the same code and hide every flip.
fn runner_output(path: &str) -> bool {
    const DIRS: &[&str] = &[
        "__pycache__",
        "node_modules",
        "target",
        "coverage",
        "dist",
        "build",
        "out",
    ];
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        let is_dir = parts.peek().is_some();
        if part.starts_with('.') || (is_dir && DIRS.contains(&part)) {
            return true;
        }
    }
    false
}

/// A fingerprint of the whole worktree: `HEAD`'s tree, the diff of tracked
/// files against it, and every untracked (not ignored) file except runner
/// output. Any edit changes it, so only a rerun of exactly the same code
/// can count as a flip: a test that fails after any change is never called
/// flaky for it. `None` when git can't answer (then nothing is recorded).
pub(crate) fn worktree_fingerprint(root: &Path) -> Option<String> {
    let tree = git_bytes(root, &["rev-parse", "HEAD^{tree}"])?;
    let diff = git_bytes(
        root,
        &[
            "diff",
            "--binary",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "HEAD",
            "--",
        ],
    )?;
    let untracked = git_bytes(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let mut parts: Vec<Vec<u8>> = vec![tree, diff];
    let mut paths: Vec<&[u8]> = untracked
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .collect();
    paths.sort_unstable();
    for path in paths {
        let Ok(rel) = std::str::from_utf8(path) else {
            parts.push(path.to_vec());
            continue;
        };
        if runner_output(rel) {
            continue;
        }
        parts.push(path.to_vec());
        // An unreadable file still counts by name.
        parts.push(std::fs::read(root.join(rel)).unwrap_or_default());
    }
    Some(flaky::fingerprint(&parts))
}

/// Files that mark the root of a Maven or Gradle build.
const JAVA_BUILDS: &[&str] = &["pom.xml", "build.gradle", "build.gradle.kts"];

/// The `cargo test --test` name of an integration test (`tests/x.rs`,
/// `tests/x/main.rs`) relative to its crate, or `""` for unit tests, which
/// run with the whole package.
fn cargo_test_target(rel: &str) -> String {
    let Some(rest) = rel.strip_prefix("tests/") else {
        return String::new();
    };
    match rest.split_once('/') {
        Some((name, "main.rs")) => name.to_string(),
        Some(_) => String::new(),
        None => rest.strip_suffix(".rs").unwrap_or(rest).to_string(),
    }
}

/// The class a JUnit test file holds: fully qualified under a `java/` source
/// root (`src/test/java/a/b/CTest.java` -> `a.b.CTest`), else its file stem.
/// A standard `src/<set>/java/` root wins over any other `java/` directory,
/// which may be a package segment (`com.java.util`).
fn java_class(rel: &str) -> String {
    let stem = rel.strip_suffix(".java").unwrap_or(rel);
    let segs: Vec<&str> = stem.split('/').collect();
    let source_root = segs
        .windows(3)
        .rposition(|w| w[0] == "src" && w[2] == "java");
    if let Some(class) = source_root.and_then(|i| segs.get(i + 3..)) {
        if !class.is_empty() {
            return class.join(".");
        }
    }
    let qualified = stem
        .rfind("/java/")
        .map(|i| &stem[i + "/java/".len()..])
        .or_else(|| stem.strip_prefix("java/"));
    match qualified {
        Some(q) => q.replace('/', "."),
        None => stem.rsplit('/').next().unwrap_or(stem).to_string(),
    }
}

/// The nearest directory at or above `dir` holding any of `markers`, or the
/// root (`""`), which is also the answer when `markers` is empty.
fn nearest_any(root: &Path, dir: &str, markers: &[&str]) -> String {
    let mut dir = dir;
    loop {
        if markers.iter().any(|m| root.join(dir).join(m).is_file()) || dir.is_empty() {
            return dir.to_string();
        }
        dir = parent(dir);
    }
}

/// The Gradle to run in `dir`: the nearest wrapper at or above it, as a path
/// relative to `dir` (a build usually has one `gradlew`, at its root), else
/// the system `gradle`. Never looks above the repository root.
fn gradle_program(root: &Path, dir: &str) -> String {
    let mut at = dir;
    let mut up = 0;
    loop {
        if root.join(at).join("gradlew").is_file() {
            return match up {
                0 => "./gradlew".into(),
                _ => "../".repeat(up) + "gradlew",
            };
        }
        if at.is_empty() {
            return "gradle".into();
        }
        at = parent(at);
        up += 1;
    }
}

/// The parent directory of a repo-relative path (`""` for the root).
fn parent(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

/// The nearest directory at or above repo-relative `dir` holding `marker`,
/// or the root (`""`).
fn nearest(root: &Path, dir: &str, marker: &str) -> String {
    let mut dir = dir;
    loop {
        if root.join(dir).join(marker).is_file() {
            return dir.to_string();
        }
        if dir.is_empty() {
            return String::new();
        }
        dir = parent(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn tf(path: &str, framework: Framework) -> TestFile {
        TestFile {
            path: path.into(),
            framework,
        }
    }

    fn plan_with(mode: Mode, tests: Vec<TestFile>) -> Plan {
        Plan {
            base: "abc".into(),
            mode,
            reason: None,
            changed: Vec::new(),
            unmapped: Vec::new(),
            total_tests: tests.len(),
            tests,
        }
    }

    #[test]
    fn inert_paths_are_docs_and_git_metadata_only() {
        for (path, want) in [
            ("README.md", true),
            (".gitignore", true),
            ("web/.gitignore", true),
            (".git-blame-ignore-revs", true),
            (".gitattributes", false),
            (".gitignore.py", false),
            ("gitignore", false),
            (".dockerignore", false),
            ("docs/x.RST", true),
            ("a.adoc", true),
            ("requirements.txt", false),
            ("package.json", false),
            ("src/a.ts", false),
            ("Makefile", false),
        ] {
            assert_eq!(is_inert(path), want, "{path}");
        }
    }

    #[test]
    fn commands_group_by_framework_and_root() {
        let dir = std::env::temp_dir().join(format!("yonk-verify-cmds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("web/src")).unwrap();
        std::fs::create_dir_all(dir.join("svc/pkg")).unwrap();
        std::fs::write(dir.join("web/package.json"), "{}").unwrap();
        std::fs::write(dir.join("svc/go.mod"), "module x\n").unwrap();
        let tests = vec![
            tf("web/src/a.test.ts", Framework::Vitest),
            tf("web/b.spec.ts", Framework::Vitest),
            tf("j/c.test.js", Framework::Jest),
            tf("tests/test_a.py", Framework::Pytest),
            tf("svc/pkg/a_test.go", Framework::GoTest),
            tf("svc/pkg/b_test.go", Framework::GoTest),
            tf("svc/root_test.go", Framework::GoTest),
        ];
        let cmds = commands(&dir, &plan_with(Mode::Selected, tests.clone()));
        let got: Vec<(String, String)> = cmds
            .iter()
            .map(|c| (c.dir.clone(), format!("{} {}", c.program, c.args.join(" "))))
            .collect();
        let want: Vec<(String, String)> = [
            ("web", "npx --no-install vitest run b.spec.ts src/a.test.ts"),
            ("", "npx --no-install jest --runTestsByPath j/c.test.js"),
            ("", "pytest tests/test_a.py"),
            ("svc", "go test . ./pkg"),
        ]
        .iter()
        .map(|(d, c)| (d.to_string(), c.to_string()))
        .collect();
        assert_eq!(got, want);

        let full = commands(&dir, &plan_with(Mode::Full, tests));
        let got: Vec<String> = full
            .iter()
            .map(|c| {
                format!("{} {}", c.program, c.args.join(" "))
                    .trim_end()
                    .to_string()
            })
            .collect();
        assert_eq!(
            got,
            [
                "npx --no-install vitest run",
                "npx --no-install jest",
                "pytest",
                "go test ./..."
            ]
        );
        assert_eq!(
            test_id(&dir, &tf("svc/pkg/a_test.go", Framework::GoTest)),
            "svc:./pkg"
        );
        assert_eq!(
            test_id(&dir, &tf("tests/test_a.py", Framework::Pytest)),
            "tests/test_a.py"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bun_commands() {
        use Framework::{Bun, Jest, Vitest};
        let dir = TempDir::new("verify-bun-cmds");
        for pkg in ["a", "b"] {
            std::fs::create_dir_all(dir.join(pkg)).unwrap();
            std::fs::write(dir.join(pkg).join("package.json"), "{}").unwrap();
        }
        std::fs::write(dir.join("package.json"), "{}").unwrap();
        type Case<'a> = (
            &'a str,
            &'a [(&'a str, Framework)],
            &'a [&'a str],
            &'a [&'a str],
        );
        // (tests, the selected commands, the full ones), as `dir: a|b|c`.
        let cases: &[Case] = &[
            (
                "one package, a path with a space",
                &[("src/x y.test.ts", Bun), ("z_test.ts", Bun)],
                &[": bun|test|./src/x y.test.ts|./z_test.ts"],
                &[": bun|test"],
            ),
            (
                "Bun and Vitest packages side by side",
                &[("a/a.test.ts", Bun), ("b/b.test.ts", Vitest)],
                &[
                    "b: npx|--no-install|vitest|run|b.test.ts",
                    "a: bun|test|./a.test.ts",
                ],
                &["b: npx|--no-install|vitest|run", "a: bun|test"],
            ),
            (
                "a bare run at the root would take in the nested packages",
                &[("r.test.ts", Bun), ("a/a.test.ts", Bun)],
                &[": bun|test|./r.test.ts", "a: bun|test|./a.test.ts"],
                &[": bun|test|./r.test.ts", "a: bun|test"],
            ),
            (
                "two runners in one package",
                &[("a/v.test.ts", Vitest), ("a/b.test.ts", Bun)],
                &[
                    "a: npx|--no-install|vitest|run|v.test.ts",
                    "a: bun|test|./b.test.ts",
                ],
                &["a: npx|--no-install|vitest|run", "a: bun|test|./b.test.ts"],
            ),
            (
                "a file a bare run doesn't find",
                &[("__tests__/t.ts", Bun)],
                &[": bun|test|./__tests__/t.ts"],
                &[": bun|test|./__tests__/t.ts"],
            ),
            (
                "the same file twice counts once",
                &[("z_test.ts", Bun), ("z_test.ts", Bun)],
                &[": bun|test|./z_test.ts"],
                &[": bun|test"],
            ),
            (
                "brackets in a path need no escaping",
                &[("app/[id]/p.test.ts", Bun)],
                &[": bun|test|./app/[id]/p.test.ts"],
                &[": bun|test"],
            ),
            (
                "Jest is unchanged",
                &[("j.test.js", Jest)],
                &[": npx|--no-install|jest|--runTestsByPath|j.test.js"],
                &[": npx|--no-install|jest"],
            ),
        ];
        for (what, tests, selected, full) in cases {
            for (mode, want) in [(Mode::Selected, selected), (Mode::Full, full)] {
                let tests = tests.iter().map(|(p, f)| tf(p, *f)).collect();
                let got: Vec<String> = commands(&dir, &plan_with(mode, tests))
                    .iter()
                    .map(|c| format!("{}: {}|{}", c.dir, c.program, c.args.join("|")))
                    .collect();
                assert_eq!(got, *want, "{what}, {mode:?}");
            }
        }
    }

    #[test]
    fn a_failing_bun_test_is_recorded_under_its_path() {
        let dir = TempDir::new("verify-bun-flaky");
        let tests = vec![tf("src/a.test.ts", Framework::Bun)];
        let cmds = commands(&dir, &plan_with(Mode::Selected, tests));
        let mut history = History::new();
        // The default policy wants two flips on the same code.
        for passed in [false, true, false] {
            assert_eq!(record_outcome(&mut history, &cmds[0], passed, "f1"), 1);
        }
        let ids = ["src/a.test.ts".to_string()];
        let flaky = history.flaky_among(&ids, &FlakyPolicy::default());
        assert_eq!(flaky.len(), 1, "{flaky:?}");
        assert_eq!(flaky[0].id, ids[0]);
    }

    #[test]
    fn a_missing_bun_is_named() {
        let error = |program, kind: io::ErrorKind| not_started(program, kind.into()).to_string();
        assert_eq!(
            error("bun", io::ErrorKind::NotFound),
            "bun is not installed or not on PATH; install it from https://bun.sh"
        );
        for (program, kind) in [
            ("bun", io::ErrorKind::PermissionDenied),
            ("npx", io::ErrorKind::NotFound),
        ] {
            assert_eq!(
                error(program, kind),
                format!("starting {program} (is it installed?)")
            );
        }
    }

    #[test]
    fn go_commands_run_only_selected_test_functions() {
        const A_TEST: &str = "package a\n\nimport \"testing\"\n\nfunc TestA1(t *testing.T) {}\nfunc TestA2(t *testing.T) {}\nfunc BenchmarkA(b *testing.B) {}\n";
        const B_TEST: &str = "package a\n\nimport \"testing\"\n\nfunc TestB(t *testing.T) {}\n";
        const MAIN: &str = "package a\n\nimport \"testing\"\n\nfunc TestMain(m *testing.M) {}\nfunc TestB(t *testing.T) {}\n";
        const SUITE: &str =
            "package a\n\nfunc (s *FooSuite) TestBar() {}\nfunc TestBaz(t *testing.T) {}\n";
        const BROKEN: &str = "package a\nfunc TestB(t *testing.T) {\n";
        const NO_TESTS: &str = "package a\nfunc BenchmarkZ(b *testing.B) {}\n";
        const C_TEST: &str = "package a\n\nimport \"testing\"\n\nfunc TestC(t *testing.T) {}\n";
        const D_TEST: &str = "package a\n\nimport \"testing\"\n\nfunc TestD(t *testing.T) {}\n";
        /// (name, files on disk besides `go.mod` and `a.go`, selected
        /// tests, wanted commands as "args | ids")
        type Case<'a> = (
            &'a str,
            &'a [(&'a str, &'a str)],
            &'a [&'a str],
            &'a [&'a str],
        );
        let cases: &[Case] = &[
            (
                "one of two test files selected: its functions only",
                &[("a_test.go", A_TEST), ("b_test.go", B_TEST)],
                &["a_test.go"],
                &["test . -run ^(TestA1|TestA2)$ | ."],
            ),
            (
                "every test file selected: the whole package",
                &[("a_test.go", A_TEST), ("b_test.go", B_TEST)],
                &["a_test.go", "b_test.go"],
                &["test . | ."],
            ),
            (
                "TestMain in an unselected file: the whole package",
                &[("a_test.go", A_TEST), ("b_test.go", MAIN)],
                &["a_test.go"],
                &["test . | ."],
            ),
            (
                "a test file that doesn't parse: the whole package",
                &[("a_test.go", A_TEST), ("b_test.go", BROKEN)],
                &["a_test.go"],
                &["test . | ."],
            ),
            (
                "testify suite methods in the selected file: the whole package",
                &[("a_test.go", SUITE), ("b_test.go", B_TEST)],
                &["a_test.go"],
                &["test . | ."],
            ),
            (
                "selected file with no test functions: the whole package",
                &[("a_test.go", A_TEST), ("z_test.go", NO_TESTS)],
                &["z_test.go"],
                &["test . | ."],
            ),
            (
                "packages with the same names share a command; whole runs first",
                &[
                    ("a_test.go", A_TEST),
                    ("b_test.go", B_TEST),
                    ("p/a_test.go", A_TEST),
                    ("p/b_test.go", B_TEST),
                    ("q/b_test.go", B_TEST),
                    ("r/a_test.go", A_TEST),
                    ("r/b_test.go", B_TEST),
                ],
                &["a_test.go", "p/a_test.go", "q/b_test.go", "r/b_test.go"],
                &[
                    "test ./q | ./q",
                    "test . ./p -run ^(TestA1|TestA2)$ | .,./p",
                    "test ./r -run ^(TestB)$ | ./r",
                ],
            ),
            (
                "packages with different names share one command (yonk-ll97)",
                &[
                    ("p/a_test.go", A_TEST),
                    ("p/b_test.go", B_TEST),
                    ("q/c_test.go", C_TEST),
                    ("q/d_test.go", D_TEST),
                ],
                &["p/a_test.go", "q/c_test.go"],
                &["test ./p ./q -run ^(TestA1|TestA2|TestC)$ | ./p,./q"],
            ),
            (
                "a joining package must not run another's unselected function",
                &[
                    ("p/a_test.go", A_TEST),
                    ("p/c_test.go", C_TEST),
                    ("q/c_test.go", C_TEST),
                    ("q/d_test.go", D_TEST),
                ],
                &["p/a_test.go", "q/c_test.go"],
                &[
                    "test ./p -run ^(TestA1|TestA2)$ | ./p",
                    "test ./q -run ^(TestC)$ | ./q",
                ],
            ),
            (
                "nor run one of its own unselected functions",
                &[
                    ("p/c_test.go", C_TEST),
                    ("p/d_test.go", D_TEST),
                    ("q/a_test.go", A_TEST),
                    ("q/c_test.go", C_TEST),
                ],
                &["p/c_test.go", "q/a_test.go"],
                &[
                    "test ./p -run ^(TestC)$ | ./p",
                    "test ./q -run ^(TestA1|TestA2)$ | ./q",
                ],
            ),
            (
                "a later package joins the first group it fits",
                &[
                    ("p/a_test.go", A_TEST),
                    ("p/b_test.go", B_TEST),
                    ("q/a_test.go", A_TEST),
                    ("q/c_test.go", C_TEST),
                    ("r/c_test.go", C_TEST),
                    ("r/d_test.go", D_TEST),
                ],
                &["p/a_test.go", "q/c_test.go", "r/d_test.go"],
                &[
                    "test ./p ./r -run ^(TestA1|TestA2|TestD)$ | ./p,./r",
                    "test ./q -run ^(TestC)$ | ./q",
                ],
            ),
        ];
        for (i, (name, files, selected, want)) in cases.iter().enumerate() {
            let dir =
                std::env::temp_dir().join(format!("yonk-verify-gorun-{}-{i}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("go.mod"), "module x\n").unwrap();
            std::fs::write(dir.join("a.go"), "package a\n").unwrap();
            for (path, src) in *files {
                let p = dir.join(path);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, src).unwrap();
            }
            let tests = selected.iter().map(|p| tf(p, Framework::GoTest)).collect();
            let got: Vec<String> = commands(&dir, &plan_with(Mode::Selected, tests))
                .iter()
                .map(|c| {
                    assert_eq!((c.program.as_str(), c.dir.as_str()), ("go", ""), "{name}");
                    assert!(c.exact, "{name}");
                    // The `-run` names are the command's flaky-history unit.
                    let run = c.args.iter().skip_while(|a| *a != "-run").nth(1);
                    let alts = c.funcs.iter().map(|f| regex_quote(f)).collect::<Vec<_>>();
                    let want_run = (!c.funcs.is_empty()).then(|| format!("^({})$", alts.join("|")));
                    assert_eq!(run, want_run.as_ref(), "{name}");
                    format!("{} | {}", c.args.join(" "), c.tests.join(","))
                })
                .collect();
            assert_eq!(got, *want, "{name}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn merged_go_run_command_records_each_package_own_functions() {
        let dir = std::env::temp_dir().join(format!("yonk-verify-gomerge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, src) in [
            ("go.mod", "module x\n"),
            ("p/a_test.go", "package p\nfunc TestA(t *testing.T) {}\n"),
            ("p/b_test.go", "package p\nfunc TestB(t *testing.T) {}\n"),
            ("q/c_test.go", "package q\nfunc TestC(t *testing.T) {}\n"),
            ("q/d_test.go", "package q\nfunc TestD(t *testing.T) {}\n"),
        ] {
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, src).unwrap();
        }
        let tests = vec![
            tf("p/a_test.go", Framework::GoTest),
            tf("q/c_test.go", Framework::GoTest),
        ];
        let cmds = commands(&dir, &plan_with(Mode::Selected, tests));
        assert_eq!(cmds.len(), 1);
        let c = &cmds[0];
        assert_eq!(c.args.join(" "), "test ./p ./q -run ^(TestA|TestC)$");
        // Never `./p#TestC`: package p has no TestC.
        assert_eq!(c.history_ids(), ["./p#TestA", "./q#TestC"]);
        let mut h = History::new();
        assert_eq!(record_outcome(&mut h, c, true, "fp"), 2);
        assert!(h.runs("./p#TestC").is_empty());
        assert_eq!(
            flaky_ids(&c.tests, &cmds),
            ["./p", "./q", "./p#TestA", "./q#TestC"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn regex_quote_escapes_metacharacters() {
        assert_eq!(regex_quote("TestA_1"), "TestA_1");
        assert_eq!(regex_quote("a.b|c$"), r"a\.b\|c\$");
    }

    #[test]
    fn commands_for_cargo_and_junit() {
        let dir = std::env::temp_dir().join(format!("yonk-verify-jvm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in [
            "geo/tests",
            "app/src",
            "mvn/src/test/java/a",
            "grd/src/test/java",
        ] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        for f in [
            "geo/Cargo.toml",
            "app/Cargo.toml",
            "mvn/pom.xml",
            "grd/build.gradle",
        ] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let tests = vec![
            tf("geo/tests/area.rs", Framework::CargoTest),
            tf("geo/tests/big/main.rs", Framework::CargoTest),
            tf("app/src/main.rs", Framework::CargoTest),
            tf("app/tests/x.rs", Framework::CargoTest),
            tf("mvn/src/test/java/a/BTest.java", Framework::JUnit),
            tf("mvn/src/test/java/a/CTest.java", Framework::JUnit),
            tf("grd/src/test/java/DTest.java", Framework::JUnit),
        ];
        let got: Vec<(String, String)> = commands(&dir, &plan_with(Mode::Selected, tests))
            .iter()
            .map(|c| (c.dir.clone(), format!("{} {}", c.program, c.args.join(" "))))
            .collect();
        let want = [
            // A unit test selected: the whole package.
            ("app", "cargo test"),
            ("geo", "cargo test --test area --test big"),
            ("grd", "gradle test --tests DTest"),
            (
                "mvn",
                "mvn test -Dtest=a.BTest,a.CTest -Dsurefire.failIfNoSpecifiedTests=false",
            ),
        ]
        .map(|(d, c)| (d.to_string(), c.to_string()));
        assert_eq!(got, want);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gradle_wrapper_is_found_above_the_subproject() {
        // (files, directories, build dir, program)
        type Case<'a> = (&'a [&'a str], &'a [&'a str], &'a str, &'a str);
        let cases: &[Case] = &[
            (
                &["sub/build.gradle", "sub/gradlew"],
                &[],
                "sub",
                "./gradlew",
            ),
            (&["build.gradle", "gradlew"], &[], "", "./gradlew"),
            (&["sub/build.gradle", "gradlew"], &[], "sub", "../gradlew"),
            (
                &["a/b/build.gradle.kts", "gradlew"],
                &[],
                "a/b",
                "../../gradlew",
            ),
            // The nearest wrapper wins.
            (
                &["a/b/build.gradle", "a/gradlew", "gradlew"],
                &[],
                "a/b",
                "../gradlew",
            ),
            // An included build shares its parent's wrapper.
            (
                &["sub/build.gradle", "sub/settings.gradle", "gradlew"],
                &[],
                "sub",
                "../gradlew",
            ),
            (&["sub/build.gradle"], &[], "sub", "gradle"),
            // A sibling's wrapper is not above the subproject.
            (&["sub/build.gradle", "x/gradlew"], &[], "sub", "gradle"),
            // A directory is not a wrapper.
            (
                &["sub/build.gradle"],
                &["gradlew", "sub/gradlew"],
                "sub",
                "gradle",
            ),
            (&["sub/pom.xml", "gradlew"], &[], "sub", "mvn"),
        ];
        for (files, dirs, build, program) in cases {
            // The repository is `repo`; the wrapper above it is never used.
            let tmp = crate::test_support::TempDir::new("verify-gradlew");
            std::fs::write(tmp.join("gradlew"), "").unwrap();
            let root = tmp.join("repo");
            for d in *dirs {
                std::fs::create_dir_all(root.join(d)).unwrap();
            }
            for f in *files {
                std::fs::create_dir_all(root.join(parent(f))).unwrap();
                std::fs::write(root.join(f), "").unwrap();
            }
            let sep = if build.is_empty() { "" } else { "/" };
            let test = format!("{build}{sep}src/test/java/ATest.java");
            let got = |mode| -> Vec<(String, String, Vec<String>)> {
                let tests = vec![tf(&test, Framework::JUnit)];
                commands(&root, &plan_with(mode, tests))
                    .into_iter()
                    .map(|c| (c.dir, c.program, c.args))
                    .collect()
            };
            let want = |args: &[&str]| [(build.to_string(), program.to_string(), strs(args))];
            let selected: &[&str] = match *program {
                "mvn" => &[
                    "test",
                    "-Dtest=ATest",
                    "-Dsurefire.failIfNoSpecifiedTests=false",
                ],
                _ => &["test", "--tests", "ATest"],
            };
            assert_eq!(got(Mode::Selected), want(selected), "{files:?}");
            assert_eq!(got(Mode::Full), want(&["test"]), "{files:?}");
        }
    }

    /// The wrapper's path starts from the subproject, where it runs.
    #[cfg(unix)]
    #[test]
    fn a_parent_gradle_wrapper_runs_in_the_subproject() {
        let root = crate::test_support::TempDir::new("verify-gradlew-run");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        // A shell as the wrapper: `../gradlew test` runs the script `test`.
        // (Running a script just written can fail with ETXTBSY.)
        std::os::unix::fs::symlink("/bin/sh", root.join("gradlew")).unwrap();
        std::fs::write(root.join("sub/build.gradle"), "").unwrap();
        std::fs::write(root.join("sub/test"), "echo ran; pwd\n").unwrap();
        let tests = vec![tf("sub/src/test/java/ATest.java", Framework::JUnit)];
        let cmds = commands(&root, &plan_with(Mode::Full, tests));
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0].program, "../gradlew");
        let out = run_parallel(&root, &cmds).remove(0).unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{out:?}");
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(lines[0], "ran");
        assert!(lines[1].ends_with("/sub"), "{stdout}");
    }

    #[test]
    fn java_class_table() {
        for (rel, want) in [
            // Shrunk by `property::selected_tests_are_all_run`: was `ATest`.
            ("src/test/java/java/ATest.java", "java.ATest"),
            (
                "src/test/java/com/java/util/FooTest.java",
                "com.java.util.FooTest",
            ),
            ("java/src/test/java/a/B.java", "a.B"),
            ("sub/src/integrationTest/java/a/B.java", "a.B"),
            ("java/a/C.java", "a.C"),
            ("x/java/a/C.java", "a.C"),
            ("src/test/java.java", "java"),
            ("x/D.java", "D"),
        ] {
            assert_eq!(java_class(rel), want, "{rel}");
        }
    }

    #[test]
    fn pytest_args_table() {
        // (items, patterns, targets); no patterns: the items are unchanged.
        type Row = (
            &'static [&'static str],
            Option<&'static str>,
            &'static [&'static str],
        );
        let rows: &[Row] = &[
            (
                &["a/test_x.py", "test_y.py"],
                None,
                &["a/test_x.py", "test_y.py"],
            ),
            (&["a]/test_x].py"], None, &["a]/test_x].py"]),
            (
                &["app/[id]/test_x.py"],
                Some("'app/[[]id]/test_x.py'"),
                &["app"],
            ),
            (&["a/b[c]/t.py"], Some("'a/b[[]c]/t.py'"), &["a"]),
            (&["[id]/t.py"], Some("'[[]id]/t.py'"), &["."]),
            (&["test_[a].py"], Some("'test_[[]a].py'"), &["."]),
            // `app` covers `app/test_a.py`, but not `apple/test_b.py`.
            (
                &["app/[id]/test_x.py", "app/test_a.py", "apple/test_b.py"],
                Some("'app/[[]id]/test_x.py' 'app/test_a.py' 'apple/test_b.py'"),
                &["app", "apple/test_b.py"],
            ),
            // Nested directory targets collapse to the outer one.
            (
                &["a/[x]/t.py", "a/b/[y]/t.py"],
                Some("'a/[[]x]/t.py' 'a/b/[[]y]/t.py'"),
                &["a"],
            ),
            (
                &["[x]/t.py", "a/[y]/t.py", "b/t.py"],
                Some("'[[]x]/t.py' 'a/[[]y]/t.py' 'b/t.py'"),
                &["."],
            ),
            (
                &["é b/[i]/it's *?\\.py"],
                Some(r#"'é b/[[]i]/it'"'"'s [*][?]\.py'"#),
                &["é b"],
            ),
        ];
        for (items, patterns, targets) in rows {
            let mut want = Vec::new();
            if let Some(p) = patterns {
                want.extend(["-o".to_string(), format!("python_files={p}")]);
                want.extend(strs(&["-o", "norecursedirs=node_modules .git"]));
            }
            want.extend(strs(targets));
            assert_eq!(pytest_args(&strs(items)), want, "{items:?}");
        }
    }

    #[test]
    fn pytest_command_never_passes_a_bracketed_path() {
        let root = Path::new("/nonexistent");
        let got = |mode, paths: &[&str]| {
            let tests = paths.iter().map(|p| tf(p, Framework::Pytest)).collect();
            let mut cmds = commands(root, &plan_with(mode, tests));
            assert_eq!(cmds.len(), 1, "{cmds:?}");
            cmds.remove(0)
        };
        let bracketed = ["app/[id]/test_x.py", "lib/test_a.py"];
        let cmd = got(Mode::Selected, &bracketed);
        assert_eq!(cmd.program, "pytest");
        assert_eq!(cmd.args[4..], ["app", "lib/test_a.py"]);
        assert_eq!(cmd.tests, bracketed);
        assert!(!cmd.exact);

        let plain = ["app/test_x.py", "lib/test_a.py"];
        let cmd = got(Mode::Selected, &plain);
        assert_eq!(cmd.args, plain);
        assert!(cmd.exact);

        let cmd = got(Mode::Full, &bracketed);
        assert_eq!(cmd.args, [""; 0]);
    }

    #[test]
    fn commands_carry_their_test_ids_and_exactness() {
        let dir = std::env::temp_dir().join(format!("yonk-verify-ids-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["svc/pkg", "geo/tests", "app/src"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("svc/go.mod"), "module x\n").unwrap();
        std::fs::write(dir.join("geo/Cargo.toml"), "").unwrap();
        std::fs::write(dir.join("app/Cargo.toml"), "").unwrap();
        let tests = vec![
            tf("tests/test_a.py", Framework::Pytest),
            tf("tests/test_b.py", Framework::Pytest),
            tf("svc/pkg/a_test.go", Framework::GoTest),
            tf("svc/pkg/b_test.go", Framework::GoTest),
            tf("geo/tests/area.rs", Framework::CargoTest),
            tf("app/src/lib.rs", Framework::CargoTest),
        ];
        let got = |mode| -> Vec<(String, Vec<String>, bool)> {
            commands(&dir, &plan_with(mode, tests.clone()))
                .into_iter()
                .map(|c| (c.program, c.tests, c.exact))
                .collect()
        };
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            got(Mode::Selected),
            [
                (
                    "pytest".into(),
                    ids(&["tests/test_a.py", "tests/test_b.py"]),
                    true
                ),
                // Two files of one package: one id.
                ("go".into(), ids(&["svc:./pkg"]), true),
                // A unit test runs the whole package: not exact.
                ("cargo".into(), ids(&["app/src/lib.rs"]), false),
                ("cargo".into(), ids(&["geo/tests/area.rs"]), true),
            ]
        );
        // Full mode runs whole suites: never exact.
        assert!(got(Mode::Full).iter().all(|(_, _, exact)| !exact));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn rc(program: &str, dir: &str, args: &[&str]) -> RunCmd {
        RunCmd {
            dir: dir.into(),
            program: program.into(),
            args: strs(args),
            tests: vec![],
            exact: false,
            funcs: vec![],
            run_ids: vec![],
        }
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn parallel_batches_table() {
        let go = |d| rc("go", d, &["test"]);
        let other = |p| rc(p, "", &[]);
        let cases: Vec<(Vec<RunCmd>, Vec<Range<usize>>)> = vec![
            (vec![go(""), go("")], vec![0..2]),
            (vec![go("a"), go("b")], vec![0..1, 1..2]),
            (
                vec![other("vitest"), other("pytest"), other("cargo")],
                vec![0..1, 1..2, 2..3],
            ),
            (
                vec![go(""), other("vitest"), go("")],
                vec![0..1, 1..2, 2..3],
            ),
            (vec![], vec![]),
        ];
        for (cmds, want) in cases {
            assert_eq!(parallel_batches(&cmds), want);
        }
    }

    /// A new empty directory, so marker files never leak between runs.
    #[cfg(unix)]
    fn fresh_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("yonk-uqt1-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn run_parallel_runs_commands_concurrently() {
        let dir = fresh_dir("concurrent");
        let wait = |mine: &str, theirs: &str| {
            let script = format!(
                "touch {mine}; i=0; while [ ! -e {theirs} ] && [ $i -lt 100 ]; do sleep 0.1; i=$((i+1)); done; [ -e {theirs} ]"
            );
            rc("sh", "", &["-c", &script])
        };
        let cmds = [wait("a", "b"), wait("b", "a")];
        let results = run_parallel(&dir, &cmds);
        for r in results {
            assert!(r.unwrap().status.success());
        }
    }

    #[cfg(unix)]
    #[test]
    fn run_parallel_keeps_each_status_in_order() {
        let dir = fresh_dir("status");
        let cmds = [
            rc("sh", "", &["-c", "exit 0"]),
            rc("sh", "", &["-c", "exit 3"]),
            rc("yonk-no-such-program-uqt1", "", &[]),
        ];
        let results = run_parallel(&dir, &cmds);
        assert!(results[0].as_ref().unwrap().status.success());
        assert_eq!(results[1].as_ref().unwrap().status.code(), Some(3));
        assert!(results[2].is_err());
    }

    #[test]
    fn record_outcome_table() {
        fn cmd(tests: &[&str], exact: bool) -> RunCmd {
            RunCmd {
                dir: String::new(),
                program: "pytest".into(),
                args: Vec::new(),
                tests: tests.iter().map(|s| s.to_string()).collect(),
                exact,
                funcs: Vec::new(),
                run_ids: Vec::new(),
            }
        }
        /// A `go test <pkgs> -run` command limited to `funcs`.
        fn go_run(pkgs: &[&str], funcs: &[&str]) -> RunCmd {
            RunCmd {
                program: "go".into(),
                funcs: funcs.iter().map(|s| s.to_string()).collect(),
                ..cmd(pkgs, true)
            }
        }
        use Outcome::{Fail as F, Pass as P};
        /// (name, command, passed, last recorded outcome per test)
        type Case<'a> = (&'a str, RunCmd, bool, &'a [(&'a str, Option<Outcome>)]);
        let cases: &[Case] = &[
            ("pass of one", cmd(&["a"], true), true, &[("a", Some(P))]),
            (
                "pass of several counts for each",
                cmd(&["a", "b"], true),
                true,
                &[("a", Some(P)), ("b", Some(P))],
            ),
            (
                "inexact pass still passed",
                cmd(&["a"], false),
                true,
                &[("a", Some(P))],
            ),
            (
                "failure of exactly one",
                cmd(&["a"], true),
                false,
                &[("a", Some(F))],
            ),
            (
                "failure of several: unknown culprit, nothing recorded",
                cmd(&["a", "b"], true),
                false,
                &[("a", None), ("b", None)],
            ),
            (
                "failure of an inexact command: nothing recorded",
                cmd(&["a"], false),
                false,
                &[("a", None)],
            ),
            // Go `-run` commands record per selected function (yonk-wl62),
            // never under the package id that whole runs use.
            (
                "go -run pass: each function of each package",
                go_run(&["./p", "./q"], &["TestA", "TestB"]),
                true,
                &[
                    ("./p#TestA", Some(P)),
                    ("./p#TestB", Some(P)),
                    ("./q#TestA", Some(P)),
                    ("./q#TestB", Some(P)),
                    ("./p", None),
                    ("./q", None),
                ],
            ),
            (
                "go -run failure of one function: recorded for it",
                go_run(&["m:./p"], &["TestA"]),
                false,
                &[("m:./p#TestA", Some(F)), ("m:./p", None)],
            ),
            (
                "go -run failure of two functions: unknown culprit",
                go_run(&["./p"], &["TestA", "TestB"]),
                false,
                &[("./p#TestA", None), ("./p#TestB", None), ("./p", None)],
            ),
            (
                "go -run failure of one function in two packages: unknown",
                go_run(&["./p", "./q"], &["TestA"]),
                false,
                &[("./p#TestA", None), ("./q#TestA", None)],
            ),
            (
                "whole go package: the package id, as before",
                RunCmd {
                    program: "go".into(),
                    ..cmd(&["./p"], true)
                },
                false,
                &[("./p", Some(F))],
            ),
        ];
        for (name, c, passed, want) in cases {
            let mut h = History::new();
            let n = record_outcome(&mut h, c, *passed, "fp");
            assert_eq!(
                n,
                want.iter().filter(|(_, o)| o.is_some()).count(),
                "{name}"
            );
            for (id, outcome) in *want {
                let got = h.runs(id).last().map(|r| r.outcome);
                assert_eq!(got, *outcome, "{name}: {id}");
            }
        }
    }

    #[test]
    fn flaky_ids_add_go_function_ids() {
        let go = RunCmd {
            dir: String::new(),
            program: "go".into(),
            args: Vec::new(),
            tests: vec!["./p".into()],
            exact: true,
            funcs: vec!["TestA".into(), "TestB".into()],
            run_ids: Vec::new(),
        };
        let whole = RunCmd {
            tests: vec!["./q".into()],
            funcs: Vec::new(),
            ..go.clone()
        };
        let ids = vec!["./p".to_string(), "./q".to_string()];
        assert_eq!(
            flaky_ids(&ids, &[whole, go.clone()]),
            ["./p", "./q", "./p#TestA", "./p#TestB"]
        );

        // A flaky function is reported; the package's subset passes did
        // not touch the package id's history.
        let mut h = History::new();
        for passed in [false, true, false] {
            let one = RunCmd {
                funcs: vec!["TestA".into()],
                ..go.clone()
            };
            record_outcome(&mut h, &one, passed, "fp");
        }
        let flaky = h.flaky_among(&flaky_ids(&ids, &[go]), &FlakyPolicy::default());
        let got: Vec<&str> = flaky.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(got, ["./p#TestA"]);
        assert!(h.runs("./p").is_empty());
    }

    #[test]
    fn runner_output_table() {
        for (path, skip) in [
            (".pytest_cache/v/cache/lastfailed", true),
            ("tests/__pycache__/x.pyc", true),
            ("web/node_modules/a/index.js", true),
            ("target/debug/x", true),
            (".env.local", true),
            ("src/new.py", false),
            ("tests/test_new.py", false),
            // A file named like a skipped dir is still an input.
            ("build", false),
            ("src/out.ts", false),
        ] {
            assert_eq!(runner_output(path), skip, "{path}");
        }
    }

    #[test]
    fn worktree_fingerprint_tracks_every_relevant_change() {
        let dir = std::env::temp_dir().join(format!("yonk-verify-fp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&dir)
                .env_remove("GIT_DIR")
                .env_remove("GIT_INDEX_FILE")
                .env_remove("GIT_WORK_TREE")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
        };
        std::fs::write(dir.join("src/a.py"), "x = 1\n").unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "init"]);
        let fp = || worktree_fingerprint(&dir).expect("a git repo");
        let clean = fp();
        assert_eq!(fp(), clean, "stable without changes");

        // Runner output does not count.
        std::fs::create_dir_all(dir.join(".pytest_cache")).unwrap();
        std::fs::write(dir.join(".pytest_cache/lastfailed"), "{}").unwrap();
        std::fs::create_dir_all(dir.join("src/__pycache__")).unwrap();
        std::fs::write(dir.join("src/__pycache__/a.pyc"), "x").unwrap();
        assert_eq!(fp(), clean, "runner caches are ignored");

        // A tracked edit, an untracked file and its content all count.
        std::fs::write(dir.join("src/a.py"), "x = 2\n").unwrap();
        let edited = fp();
        assert_ne!(edited, clean);
        std::fs::write(dir.join("src/b.py"), "y = 1\n").unwrap();
        let added = fp();
        assert_ne!(added, edited);
        std::fs::write(dir.join("src/b.py"), "y = 2\n").unwrap();
        assert_ne!(fp(), added);

        // Back to the committed code: back to the same fingerprint.
        std::fs::remove_file(dir.join("src/b.py")).unwrap();
        std::fs::write(dir.join("src/a.py"), "x = 1\n").unwrap();
        assert_eq!(fp(), clean);

        assert!(worktree_fingerprint(&std::env::temp_dir().join("yonk-no-such-dir")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tooling_needles_table() {
        let nox: &[&str] = &["noxfile", "nox"];
        for (path, want) in [
            ("noxfile.py", Some(nox)),
            ("Gulpfile.js", Some(&["Gulpfile", "gulp"][..])),
            ("magefile.go", Some(&["magefile", "mage"][..])),
            ("benchmarks/utils.py", Some(&["benchmarks"][..])),
            ("bench/deep/x.go", Some(&["bench"][..])),
            ("docs/conf.py", Some(&["docs"][..])),
            // Test setup is never tooling, even under a tooling dir.
            ("docs/conftest.py", None),
            ("benchmarks/sub/conftest.py", None),
            // Only at the repo root.
            ("src/noxfile.py", None),
            ("src/benchmarks/utils.py", None),
            // Shipped code and anything else (`tasks.py` is often Celery).
            ("tasks.py", None),
            ("src/packaging/tags.py", None),
            ("setup.py", None),
            ("conftest.py", None),
            ("benchmarks", None),
            ("benchmarks/", None),
            ("benchmarksx/a.py", None),
        ] {
            assert_eq!(tooling_needles(path), want, "{path}");
        }
    }

    #[test]
    fn runner_lines_drop_lint_sections() {
        let toml = "[tool.pytest.ini_options]\naddopts = '-p tasks.x'\n\
                    [tool.ruff.lint.per-file-ignores]\n'tasks/*.py' = ['T20']\n\
                    [[tool.mypy.overrides]]\nmodule = 'tasks'\n[project]\nname = 'p'\n";
        let kept = runner_lines("pyproject.toml", toml);
        assert!(kept.contains("-p tasks.x"), "{kept}");
        assert!(kept.contains("name = 'p'"), "{kept}");
        assert!(!kept.contains("T20"), "{kept}");
        assert!(!kept.contains("module = 'tasks'"), "{kept}");
        // Other formats are kept whole.
        let json = "{\"ruff\": \"tasks\"}";
        assert_eq!(runner_lines("package.json", json), json);
    }

    #[test]
    fn preview_truncates() {
        let items: Vec<String> = (0..5).map(|i| i.to_string()).collect();
        assert_eq!(preview(&items), "0, 1, 2 and 2 more");
        assert_eq!(preview(&items[..2]), "0, 1");
    }
}

/// Property tests (bead `yonk-3idqj`): a selected test no command runs is a
/// skipped test nobody hears about. Commands are built, never run.
#[cfg(test)]
mod property {
    use std::cell::Cell;

    use proptest::{
        prelude::*,
        sample::{select, Index},
        strategy::ValueTree,
        test_runner::{Config, RngSeed, TestCaseError, TestRunner},
    };

    use super::*;
    use crate::test_support::TempDir;

    type Check = Result<(), TestCaseError>;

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

    /// Every file that marks a project root or picks its runner.
    const MARKERS: [&str; 7] = [
        "package.json",
        "go.mod",
        "Cargo.toml",
        "pom.xml",
        "build.gradle",
        "build.gradle.kts",
        "gradlew",
    ];

    /// Few names, so packages share some. Within a package, one file at most
    /// holds each.
    const FUNCS: [&str; 8] = [
        "TestA", "TestB", "TestC", "Test_d", "ExampleE", "FuzzF", "TestÄ", "Test世",
    ];

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum GoKind {
        Plain,
        TestMain,
        Suite,
        Broken,
        /// Selected, but not on disk.
        Missing,
    }

    #[derive(Clone, Debug)]
    struct GoFile {
        kind: GoKind,
        selected: bool,
        funcs: Vec<&'static str>,
    }

    impl GoFile {
        fn source(&self) -> String {
            // Neither of these runs under `go test -run`.
            let mut s = String::from(
                "package p\n\nimport \"testing\"\n\nfunc Testify() {}\nfunc BenchmarkZ(b *testing.B) {}\n",
            );
            for f in &self.funcs {
                let params = match &f[..1] {
                    "E" => "",
                    "F" => "f *testing.F",
                    _ => "t *testing.T",
                };
                s.push_str(&format!("func {f}({params}) {{}}\n"));
            }
            s.push_str(match self.kind {
                GoKind::Plain | GoKind::Missing => "",
                GoKind::TestMain => "func TestMain(m *testing.M) {}\n",
                GoKind::Suite => "func (s *S) TestSuite() {}\n",
                GoKind::Broken => "func TestBroken(t *testing.T) {\n",
            });
            s
        }
    }

    /// A directory: its markers, and its Go test files if it is a package.
    #[derive(Clone, Debug)]
    struct Dir {
        path: String,
        markers: Vec<&'static str>,
        go: Vec<GoFile>,
    }

    /// A test file of any framework but Go, at `dir`/`rest`.
    #[derive(Clone, Debug)]
    struct Test {
        framework: Framework,
        dir: String,
        rest: String,
        /// JUnit: the class. Cargo: the integration test target, if `dir` is
        /// the crate root (`None` for a file only a whole run reaches).
        name: Option<String>,
        /// JUnit: a package segment is `java`.
        java_segment: bool,
    }

    #[derive(Clone, Debug)]
    struct Case {
        dirs: Vec<Dir>,
        tests: Vec<Test>,
    }

    fn join(dir: &str, rest: &str) -> String {
        if dir.is_empty() {
            rest.to_string()
        } else {
            format!("{dir}/{rest}")
        }
    }

    /// `path` relative to `dir`, which holds it.
    fn relative<'a>(dir: &str, path: &'a str) -> &'a str {
        if dir.is_empty() {
            path
        } else {
            &path[dir.len() + 1..]
        }
    }

    impl Case {
        /// The deepest directory at or above `dir` holding one of `markers`.
        fn root_of(&self, dir: &str, markers: &[&str]) -> &str {
            let roots = self.roots(dir, markers);
            roots.into_iter().max_by_key(|d| d.len()).unwrap_or("")
        }

        /// Every directory at or above `dir` holding one of `markers`.
        fn roots(&self, dir: &str, markers: &[&str]) -> Vec<&str> {
            self.dirs
                .iter()
                .filter(|d| markers.iter().any(|m| d.markers.contains(m)))
                .map(|d| d.path.as_str())
                .filter(|d| d.is_empty() || *d == dir || dir.starts_with(&format!("{d}/")))
                .collect()
        }

        fn has(&self, dir: &str, marker: &str) -> bool {
            self.dirs
                .iter()
                .any(|d| d.path == dir && d.markers.contains(&marker))
        }

        /// pytest runs once, from the root, so one such path changes the
        /// arguments of every pytest file.
        fn has_bracketed_pytest(&self) -> bool {
            self.tests
                .iter()
                .any(|t| t.framework == Framework::Pytest && join(&t.dir, &t.rest).contains('['))
        }

        fn write(&self, root: &Path) {
            for d in &self.dirs {
                let dir = root.join(&d.path);
                std::fs::create_dir_all(&dir).unwrap();
                for m in &d.markers {
                    std::fs::write(dir.join(m), "").unwrap();
                }
                for (i, f) in d.go.iter().enumerate() {
                    if f.kind != GoKind::Missing {
                        std::fs::write(dir.join(format!("f{i}_test.go")), f.source()).unwrap();
                    }
                }
            }
        }

        fn plan(&self, mode: Mode) -> Plan {
            let mut tests: Vec<TestFile> = self
                .tests
                .iter()
                .map(|t| TestFile {
                    path: join(&t.dir, &t.rest),
                    framework: t.framework,
                })
                .collect();
            for d in &self.dirs {
                for (i, _) in d.go.iter().enumerate().filter(|(_, f)| f.selected) {
                    tests.push(TestFile {
                        path: join(&d.path, &format!("f{i}_test.go")),
                        framework: Framework::GoTest,
                    });
                }
            }
            plan_of(mode, tests)
        }

        /// The packages with a selected file: module, package item, test id.
        fn go_packages(&self) -> impl Iterator<Item = (&Dir, &str, String, String)> {
            self.dirs
                .iter()
                .filter(|d| d.go.iter().any(|f| f.selected))
                .map(|d| {
                    let module = self.root_of(&d.path, &["go.mod"]);
                    let item = if d.path == module {
                        ".".to_string()
                    } else {
                        format!("./{}", relative(module, &d.path))
                    };
                    let id = if module.is_empty() {
                        item.clone()
                    } else {
                        format!("{module}:{item}")
                    };
                    (d, module, item, id)
                })
        }
    }

    fn plan_of(mode: Mode, tests: Vec<TestFile>) -> Plan {
        Plan {
            base: "abc".into(),
            mode,
            reason: None,
            changed: Vec::new(),
            unmapped: Vec::new(),
            total_tests: tests.len(),
            tests,
        }
    }

    fn text(alphabet: &'static str, max: usize) -> impl Strategy<Value = String> {
        let chars: Vec<char> = alphabet.chars().collect();
        prop::collection::vec(select(chars), 1..=max).prop_map(String::from_iter)
    }

    /// One directory name. The `x` keeps it from being `.`, `..`, `tests` or
    /// `java`, which mean something to the code under test.
    fn component() -> impl Strategy<Value = String> {
        let fixed = select(vec!["a", "b", "web app", "c++(1)", "é世"]);
        prop_oneof![fixed.prop_map(String::from), text("ab .+()[]{}^$é世", 4),]
            .prop_map(|s| s + "x")
    }

    fn go_files() -> impl Strategy<Value = Vec<GoFile>> {
        let kind = prop_oneof![
            24 => Just(GoKind::Plain),
            1 => Just(GoKind::TestMain),
            1 => Just(GoKind::Suite),
            1 => Just(GoKind::Broken),
            1 => Just(GoKind::Missing),
        ];
        let count = prop_oneof![1 => Just(1usize), 4 => Just(2), 2 => Just(3)];
        let files =
            count.prop_flat_map(move |n| prop::collection::vec((kind.clone(), any::<bool>()), n));
        // Which file holds each name; past the last file, none does.
        let owners = prop::collection::vec(0usize..9, FUNCS.len());
        (files, owners).prop_map(|(files, owners)| {
            let funcs = |i| {
                let owned = FUNCS.iter().zip(&owners).filter(move |(_, o)| **o == i);
                owned.map(|(f, _)| *f).collect()
            };
            files
                .iter()
                .enumerate()
                .map(|(i, &(kind, selected))| GoFile {
                    kind,
                    selected: selected || kind == GoKind::Missing,
                    funcs: funcs(i),
                })
                .collect()
        })
    }

    /// Up to eight directories, up to three deep, plus the root.
    fn dirs() -> impl Strategy<Value = Vec<Dir>> {
        // Few modules, so packages share one and can join a `-run` group.
        let markers: Vec<_> = MARKERS
            .iter()
            .map(|m| prop::bool::weighted(if *m == "go.mod" { 0.1 } else { 0.3 }))
            .collect();
        let go = prop_oneof![1 => Just(Vec::new()), 3 => go_files()];
        let dir = (any::<Index>(), component(), markers, go);
        prop::collection::vec(dir, 4..=9).prop_map(|specs| {
            let mut out: Vec<Dir> = Vec::new();
            for (parent, name, markers, go) in specs {
                let path = if out.is_empty() {
                    String::new()
                } else {
                    let parent = &out[parent.index(out.len())].path;
                    let deep = parent.matches('/').count() >= 2;
                    join(if deep { "" } else { parent }, &name)
                };
                if out.iter().all(|d| d.path != path) {
                    let present = MARKERS.iter().zip(markers).filter(|(_, on)| *on);
                    out.push(Dir {
                        path,
                        markers: present.map(|(m, _)| *m).collect(),
                        go,
                    });
                }
            }
            out
        })
    }

    /// A test file's place below its directory: `Test` with no `dir` yet.
    fn test_file() -> impl Strategy<Value = Test> {
        let test = |framework, rest, name| Test {
            framework,
            dir: String::new(),
            rest,
            name,
            java_segment: false,
        };
        let stem = || text("ab .+()[]{}^$é世*?|\\", 5);
        let runners = select(vec![Framework::Vitest, Framework::Jest, Framework::Bun]);
        let js = (stem(), runners)
            .prop_map(move |(s, framework)| test(framework, format!("{s}.test.ts"), None));
        let py = stem().prop_map(move |s| test(Framework::Pytest, format!("test_{s}.py"), None));
        let ident = select(vec!["api", "big_one", "main", "é"]);
        let cargo = (ident, 0..4).prop_map(move |(n, layout)| {
            let (rest, target) = match layout {
                0 => (format!("tests/{n}.rs"), true),
                1 => (format!("tests/{n}/main.rs"), true),
                2 => (format!("tests/{n}/helper.rs"), false),
                _ => (format!("src/{n}.rs"), false),
            };
            test(Framework::CargoTest, rest, target.then(|| n.to_string()))
        });
        let package = prop::collection::vec(select(vec!["a", "java", "util", "é"]), 0..4);
        let source_set = prop::option::weighted(0.8, select(vec!["test", "integrationTest"]));
        let class = select(vec!["ATest", "B$InnerTest", "ÉTest"]);
        let junit = (source_set, package, class).prop_map(move |(set, package, class)| {
            let Some(set) = set else {
                // No source root: only the class name is known.
                return test(
                    Framework::JUnit,
                    format!("{class}.java"),
                    Some(class.into()),
                );
            };
            let java_segment = package.contains(&"java");
            let mut parts = package;
            parts.push(class);
            let rest = format!("src/{set}/java/{}.java", parts.join("/"));
            Test {
                java_segment,
                ..test(Framework::JUnit, rest, Some(parts.join(".")))
            }
        });
        prop_oneof![2 => js, 1 => py, 1 => cargo, 1 => junit]
    }

    fn case() -> impl Strategy<Value = Case> {
        let tests = prop::collection::vec((any::<Index>(), test_file()), 0..=8);
        (dirs(), tests).prop_map(|(dirs, tests)| {
            let tests = tests
                .into_iter()
                .map(|(i, t)| Test {
                    dir: i.get(&dirs).path.clone(),
                    ..t
                })
                .collect();
            Case { dirs, tests }
        })
    }

    /// The literal a regexp matches, or `None` if it could match anything
    /// else (or Go would split it at a `/`).
    fn literal(pattern: &str) -> Option<String> {
        let mut out = String::new();
        let mut chars = pattern.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => out.push(chars.next().filter(char::is_ascii_punctuation)?),
                c if r".+*?()|[]{}^$/".contains(c) => return None,
                c => out.push(c),
            }
        }
        Some(out)
    }

    /// The names `^(a|b)$` matches, or `None` for any other pattern.
    fn run_names(pattern: &str) -> Option<BTreeSet<String>> {
        let inner = pattern.strip_prefix("^(")?.strip_suffix(")$")?;
        // No name in a case holds a `|`, so an escaped one ends in a lone
        // `\`, which `literal` refuses.
        inner.split('|').map(literal).collect()
    }

    /// The runner and un-narrowed arguments for `framework` in `dir`.
    fn suite(case: &Case, framework: Framework, dir: &str) -> (String, &'static [&'static str]) {
        let (program, args): (&str, &[&str]) = match framework {
            Framework::Vitest => ("npx", &["--no-install", "vitest", "run"]),
            Framework::Jest => ("npx", &["--no-install", "jest"]),
            Framework::Bun => ("bun", &["test"]),
            Framework::Pytest => ("pytest", &[]),
            Framework::GoTest => ("go", &["test"]),
            Framework::CargoTest => ("cargo", &["test"]),
            Framework::JUnit if case.has(dir, "pom.xml") => ("mvn", &["test"]),
            Framework::JUnit => return (gradle(case, dir), &["test"]),
        };
        (program.to_string(), args)
    }

    /// The nearest wrapper at or above `dir`, relative to it.
    fn gradle(case: &Case, dir: &str) -> String {
        let wrappers = case.roots(dir, &["gradlew"]);
        match wrappers.into_iter().max_by_key(|d| d.len()) {
            None => "gradle".to_string(),
            Some(at) if at == dir => "./gradlew".to_string(),
            Some(at) => {
                let mut path: Vec<&str> = relative(at, dir).split('/').map(|_| "..").collect();
                path.push("gradlew");
                path.join("/")
            }
        }
    }

    fn root_markers(framework: Framework) -> &'static [&'static str] {
        match framework {
            Framework::Vitest | Framework::Jest | Framework::Bun => &["package.json"],
            Framework::Pytest => &[],
            Framework::GoTest => &["go.mod"],
            Framework::CargoTest => &["Cargo.toml"],
            Framework::JUnit => &["pom.xml", "build.gradle", "build.gradle.kts"],
        }
    }

    /// The one command that runs `framework` in `dir`, and its arguments
    /// after the un-narrowed ones.
    fn command_for<'a>(
        case: &Case,
        cmds: &'a [RunCmd],
        framework: Framework,
        dir: &str,
    ) -> Result<(&'a RunCmd, &'a [String]), TestCaseError> {
        let (program, args) = suite(case, framework, dir);
        let found: Vec<_> = cmds
            .iter()
            .filter(|c| c.dir == dir && c.program == program)
            .filter_map(|c| {
                let head = c.args.get(..args.len())?;
                (head == args).then(|| (c, &c.args[args.len()..]))
            })
            .collect();
        prop_assert_eq!(found.len(), 1, "{:?} in {:?}: {:?}", framework, dir, cmds);
        Ok(found[0])
    }

    /// The paths a quoted `python_files` value matches, or `None` if it holds
    /// a live glob or isn't quoted as `shlex` expects.
    fn python_files(value: &str) -> Option<Vec<String>> {
        // First the words, as `shlex.split` gives them.
        let mut words = vec![String::new()];
        let mut quote = None;
        for c in value.chars() {
            let word = words.last_mut()?;
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some('"'), '\\') => return None,
                (Some(_), c) => word.push(c),
                (None, '\'' | '"') => quote = Some(c),
                (None, ' ') => words.push(String::new()),
                (None, _) => return None,
            }
        }
        if quote.is_some() {
            return None;
        }
        // Then each word as a glob, where only `[x]` classes are literal.
        let unglob = |word: &String| {
            let mut out = String::new();
            let mut chars = word.chars();
            while let Some(c) = chars.next() {
                match c {
                    '*' | '?' => return None,
                    '[' => {
                        out.push(chars.next()?);
                        if chars.next()? != ']' {
                            return None;
                        }
                    }
                    c => out.push(c),
                }
            }
            Some(out)
        };
        words.iter().map(unglob).collect()
    }

    /// pytest rejects a path with a `[`, so a selection with one passes
    /// directories and a `python_files` pattern per file instead.
    fn check_pytest_patterns(rel: &str, rest: &[String]) -> Check {
        prop_assert!(rest.len() > 4, "{:?}", rest);
        let (options, targets) = rest.split_at(4);
        prop_assert_eq!(&options[0], "-o");
        prop_assert_eq!(&options[2], "-o");
        prop_assert_eq!(&options[3], "norecursedirs=node_modules .git");
        let files = options[1]
            .strip_prefix("python_files=")
            .and_then(python_files);
        prop_assert!(
            files.is_some_and(|f| f.iter().any(|p| p == rel)),
            "{} is not matched by {:?}",
            rel,
            options
        );
        let holds = |dir: &str, path: &str| dir == "." || path.starts_with(&format!("{dir}/"));
        prop_assert!(
            targets.iter().any(|t| t == rel || holds(t, rel)),
            "{} is not below {:?}",
            rel,
            targets
        );
        for (i, a) in targets.iter().enumerate() {
            prop_assert!(!a.contains('['), "{:?}", targets);
            for (j, b) in targets.iter().enumerate() {
                prop_assert!(i == j || (a != b && !holds(a, b)), "{:?}", targets);
            }
        }
        Ok(())
    }

    /// Every selected test outside Go is an argument of its command, or a
    /// pytest file its patterns select.
    fn check_selected(case: &Case, cmds: &[RunCmd]) -> Check {
        let bracketed = case.has_bracketed_pytest();
        for t in &case.tests {
            let dir = case.root_of(&t.dir, root_markers(t.framework));
            let (cmd, rest) = command_for(case, cmds, t.framework, dir)?;
            let path = join(&t.dir, &t.rest);
            let rel = relative(dir, &path);
            let flagged = |flag: &str, name: &str| rest.chunks(2).any(|pair| pair == [flag, name]);
            let runs = match (t.framework, &t.name) {
                (Framework::Jest, _) => {
                    rest[0] == "--runTestsByPath" && rest[1..].iter().any(|a| a == rel)
                }
                (Framework::Bun, _) => rest.iter().any(|a| *a == format!("./{rel}")),
                (Framework::CargoTest, Some(name)) if dir == t.dir => {
                    rest.is_empty() || flagged("--test", name)
                }
                (Framework::CargoTest, _) => rest.is_empty(),
                (Framework::JUnit, Some(class)) if cmd.program == "mvn" => rest[0]
                    .strip_prefix("-Dtest=")
                    .is_some_and(|list| list.split(',').any(|c| c == class)),
                (Framework::JUnit, Some(class)) => flagged("--tests", class),
                (Framework::Pytest, _) if bracketed => {
                    check_pytest_patterns(rel, rest)?;
                    !cmd.exact
                }
                _ => rest.iter().any(|a| a == rel),
            };
            prop_assert!(runs, "{:?} is not run by {:?}", t, cmd);
            prop_assert!(cmd.tests.contains(&path), "{:?} lacks {:?}", cmd, path);
        }
        Ok(())
    }

    /// The names a package's `-run` must match and all its names, or `None`
    /// if it must run whole.
    fn go_wanted(files: &[GoFile]) -> Option<(BTreeSet<String>, BTreeSet<String>)> {
        let whole = files.iter().all(|f| f.selected)
            || files.iter().any(|f| match f.kind {
                GoKind::Plain => false,
                GoKind::Suite => f.selected,
                GoKind::TestMain | GoKind::Broken | GoKind::Missing => true,
            });
        let names = |selected: bool| -> BTreeSet<String> {
            let files = files.iter().filter(|f| f.selected || !selected);
            files
                .flat_map(|f| f.funcs.iter().map(|n| n.to_string()))
                .collect()
        };
        (!whole && !names(true).is_empty()).then(|| (names(true), names(false)))
    }

    /// Each selected Go package is in one command, whose `-run` matches the
    /// package's selected functions and no other of its functions.
    fn check_go(case: &Case, cmds: &[RunCmd]) -> Check {
        // Per command: the names, and the history ids, its packages selected.
        let mut wanted = vec![(BTreeSet::new(), BTreeSet::new()); cmds.len()];
        for (d, module, item, id) in case.go_packages() {
            let runs_it = |c: &RunCmd| {
                let mut items = c.args.iter().skip(1).take_while(|a| *a != "-run");
                c.program == "go" && c.dir == module && items.any(|a| *a == item)
            };
            let found: Vec<usize> = (0..cmds.len()).filter(|&i| runs_it(&cmds[i])).collect();
            prop_assert_eq!(found.len(), 1, "{} in {:?}: {:?}", item, module, cmds);
            let cmd = &cmds[found[0]];
            prop_assert_eq!(&cmd.args[0], "test");
            prop_assert!(cmd.tests.contains(&id), "{:?} lacks {}", cmd, id);
            let run = cmd.args.iter().position(|a| a == "-run");
            let Some((selected, all)) = go_wanted(&d.go) else {
                prop_assert_eq!(run, None, "{} must run whole: {:?}", item, cmd);
                continue;
            };
            prop_assert_eq!(run, Some(cmd.args.len() - 2), "{:?}", cmd);
            let names = run_names(&cmd.args[cmd.args.len() - 1]);
            prop_assert!(names.is_some(), "not a list of names: {:?}", cmd);
            let ran: BTreeSet<String> = names.unwrap().intersection(&all).cloned().collect();
            prop_assert_eq!(&ran, &selected, "{} in {:?}", item, cmd);
            wanted[found[0]]
                .1
                .extend(selected.iter().map(|f| format!("{id}#{f}")));
            wanted[found[0]].0.extend(selected);
        }
        for (cmd, (names, history)) in cmds.iter().zip(wanted) {
            if cmd.args.iter().any(|a| a == "-run") {
                prop_assert_eq!(run_names(&cmd.args[cmd.args.len() - 1]), Some(names));
                prop_assert_eq!(BTreeSet::from_iter(cmd.history_ids()), history);
            }
        }
        Ok(())
    }

    /// Full mode runs the whole suite wherever a test lives. Bun's is only
    /// whole when no other JavaScript test lies below: then each is named.
    fn check_full(case: &Case, cmds: &[RunCmd]) -> Check {
        let mut frameworks = BTreeSet::new();
        for t in &case.tests {
            let dir = case.root_of(&t.dir, root_markers(t.framework));
            let (cmd, rest) = command_for(case, cmds, t.framework, dir)?;
            if t.framework == Framework::Bun {
                let js = [Framework::Vitest, Framework::Jest, Framework::Bun];
                let others = case.tests.iter().any(|o| {
                    js.contains(&o.framework)
                        && (dir.is_empty() || o.dir == dir || o.dir.starts_with(&format!("{dir}/")))
                        && (o.framework, case.root_of(&o.dir, &["package.json"]))
                            != (t.framework, dir)
                });
                let path = join(&t.dir, &t.rest);
                let named = rest.contains(&format!("./{}", relative(dir, &path)));
                prop_assert_eq!(named, others, "{:?}", cmd);
                prop_assert_eq!(rest.is_empty(), !others, "{:?}", cmd);
            } else {
                prop_assert!(rest.is_empty(), "narrowed: {:?}", cmd);
            }
            prop_assert!(cmd.tests.contains(&join(&t.dir, &t.rest)), "{:?}", cmd);
            frameworks.insert(t.framework);
        }
        for (_, module, _, id) in case.go_packages() {
            let (cmd, rest) = command_for(case, cmds, Framework::GoTest, module)?;
            prop_assert_eq!(rest, ["./..."]);
            prop_assert!(cmd.tests.contains(&id), "{:?} lacks {}", cmd, id);
            frameworks.insert(Framework::GoTest);
        }
        prop_assert!(cmds.len() >= frameworks.len());
        Ok(())
    }

    /// The batches cover every command once, in order; only `go` commands of
    /// one directory share a batch, and neighbours that can share one do.
    fn check_batches(cmds: &[RunCmd]) -> Check {
        let batches = parallel_batches(cmds);
        let mut next = 0;
        for b in &batches {
            prop_assert_eq!(b.start, next);
            prop_assert!(b.end > b.start);
            next = b.end;
        }
        prop_assert_eq!(next, cmds.len());
        for i in 1..cmds.len() {
            let together = batches
                .iter()
                .any(|b| b.contains(&(i - 1)) && b.contains(&i));
            let go = |c: &RunCmd| c.program == "go";
            let may = go(&cmds[i - 1]) && go(&cmds[i]) && cmds[i - 1].dir == cmds[i].dir;
            prop_assert_eq!(together, may, "commands {} and {}", i - 1, i);
        }
        Ok(())
    }

    #[test]
    fn selected_tests_are_all_run() {
        const SEEN: [&str; 15] = [
            "vitest",
            "jest",
            "bun",
            "pytest",
            "go",
            "cargo",
            "junit",
            "a -run command",
            "a -run command joining different selections",
            "a whole-package go command",
            "a root nested in another",
            "a package segment named java",
            "a batch of several commands",
            "a cargo integration test run alone",
            "a pytest path with a bracket",
        ];
        let seen: [Cell<u32>; SEEN.len()] = Default::default();
        // Rarer than the shapes in `SEEN`, so it has a lower minimum.
        let parent_wrapper = Cell::new(0u32);
        let config = config();
        let least = config.cases / 20;
        let least_parent_wrapper = config.cases / 50;
        let result = TestRunner::new(config).run(&case(), |case| {
            let root = TempDir::new("verify-prop");
            case.write(&root);
            let plan = case.plan(Mode::Selected);
            let cmds = commands(&root, &plan);
            check_selected(&case, &cmds)?;
            check_go(&case, &cmds)?;
            check_batches(&cmds)?;
            check_full(&case, &commands(&root, &case.plan(Mode::Full)))?;

            let uses = |f| plan.tests.iter().any(|t| t.framework == f);
            let is_run = |c: &RunCmd| c.args.iter().any(|a| a == "-run");
            let nested = |dir, f| case.roots(dir, root_markers(f)).len() > 1;
            let hits = [
                uses(Framework::Vitest),
                uses(Framework::Jest),
                uses(Framework::Bun),
                uses(Framework::Pytest),
                uses(Framework::GoTest),
                uses(Framework::CargoTest),
                uses(Framework::JUnit),
                cmds.iter().any(is_run),
                cmds.iter().any(|c| !c.run_ids.is_empty()),
                cmds.iter().any(|c| c.program == "go" && !is_run(c)),
                case.tests.iter().any(|t| nested(&t.dir, t.framework)),
                case.tests.iter().any(|t| t.java_segment),
                parallel_batches(&cmds).iter().any(|b| b.len() > 1),
                cmds.iter().any(|c| c.args.iter().any(|a| a == "--test")),
                case.has_bracketed_pytest(),
            ];
            for (n, hit) in seen.iter().zip(hits) {
                n.set(n.get() + u32::from(hit));
            }
            let hit = cmds.iter().any(|c| c.program.starts_with("../"));
            parent_wrapper.set(parent_wrapper.get() + u32::from(hit));
            Ok(())
        });
        if let Err(e) = result {
            panic!("{e}");
        }
        for (what, n) in SEEN.iter().zip(&seen) {
            assert!(n.get() >= least, "{what}: only {} cases", n.get());
        }
        let n = parent_wrapper.get();
        assert!(
            n >= least_parent_wrapper,
            "a parent's gradlew: only {n} cases"
        );
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn empty_selection_runs_nothing(dirs in dirs()) {
            let root = TempDir::new("verify-prop-empty");
            Case { dirs, tests: Vec::new() }.write(&root);
            for mode in [Mode::Selected, Mode::Full, Mode::None] {
                prop_assert_eq!(commands(&root, &plan_of(mode, Vec::new())), []);
            }
        }

        #[test]
        fn regex_quote_matches_only_its_name(
            names in prop::collection::vec(text("ab\\.+*?()|[]{}^$/ é世", 4), 2..=8),
        ) {
            for a in &names {
                let quoted = regex_quote(a);
                let matched = literal(&quoted);
                for b in &names {
                    prop_assert_eq!(matched.as_ref() == Some(b), a == b, "{} on {}", quoted, b);
                }
            }
            // A real regexp parser agrees: the pattern generates only the name.
            let strategy = prop::string::string_regex(&regex_quote(&names[0]));
            prop_assert!(strategy.is_ok(), "{:?}", strategy.err());
            let strategy = strategy.unwrap();
            let mut runner = TestRunner::deterministic();
            for _ in 0..4 {
                let sample = strategy.new_tree(&mut runner).unwrap().current();
                prop_assert_eq!(&sample, &names[0]);
            }
        }

        #[test]
        fn parallel_batches_partition_commands(
            cmds in prop::collection::vec(
                (
                    prop_oneof![2 => Just("go"), 1 => Just("npx"), 1 => Just("pytest")],
                    select(vec!["", "a", "b"]),
                ),
                0..10,
            ),
        ) {
            let cmds: Vec<RunCmd> = cmds
                .into_iter()
                .map(|(program, dir)| RunCmd {
                    dir: dir.into(),
                    program: program.into(),
                    args: Vec::new(),
                    tests: Vec::new(),
                    exact: true,
                    funcs: Vec::new(),
                    run_ids: Vec::new(),
                })
                .collect();
            check_batches(&cmds)?;
        }
    }
}
