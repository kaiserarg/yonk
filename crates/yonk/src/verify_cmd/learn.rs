//! `yonk verify --learn` (bead `yonk-z9wn5.2`): run every test, and report
//! what the selection would have skipped and any failure it would have missed.
//!
//! The plan is computed first and changes nothing about what runs: each
//! framework's whole suite does. To tell the time and failures of the
//! selected tests from the rest, a suite is split in two where that is safe:
//! the commands plain `yonk verify` would run, then everything else. "Everything
//! else" comes from the runner's own discovery with the selected files
//! excluded, never from the test map, so a test the map doesn't know still
//! runs. A suite that can't be split safely runs whole, its time is
//! `unattributed`, and no saving is claimed for it.
//!
//! The exit status comes from the two parts of a split suite, or from the
//! whole suite if a part fails: it then runs too, as a test may fail only
//! without the others. Naming a file can run what the runner's own
//! configuration leaves out, so a suite is only split when the runner lists
//! every selected file itself. One limit remains: each part runs in its own
//! process, so a failure that needs selected and unselected tests to run
//! together is not seen if both parts pass.
//!
//! A failure outside the selection is `missed`, or `flaky` when the recorded
//! history already says so. A failing command that can't be tied to a test is
//! a `missed` entry without an id: a possible miss, never fine. A failure seen
//! outside the selection stays in the report when the whole suite then passes,
//! as it may be intermittent: the exit status can be 0 with a `missed` entry.
//! And when the selected tests passed by themselves but one fails in the whole
//! suite, that is a miss too: `yonk verify` would have been green.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde_json::{json, Value};
use yonk_core::verify::flaky::FlakyPolicy;

use super::{FlakyLog, Mode, Plan, RunCmd};

/// Longest argument list of a split command, in bytes; a longer one could be
/// refused by the system, so the suite runs whole instead.
const MAX_ARG_BYTES: usize = 100 * 1024;

/// How many failures of one kind the Markdown summary names.
const MAX_LISTED: usize = 20;

/// How long to wait for the end of a runner's output once it has exited: a
/// process a test left behind can hold the pipe open for ever.
const OUTPUT_GRACE: Duration = Duration::from_secs(5);

pub(super) fn run(base: Option<&str>, report_file: Option<&Path>) -> Result<ExitCode> {
    let started = Instant::now();
    let cwd = std::env::current_dir().context("reading current directory")?;
    let root = super::git(&cwd, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(root.trim_end_matches(['\r', '\n']));
    let base = super::merge_base(&root, base)?;
    let head = super::git(&root, &["rev-parse", "HEAD"])?
        .trim()
        .to_string();
    let mut log = FlakyLog::load(&root);
    let map = crate::daemon::test_map(&root)
        .with_context(|| format!("building the test map for {}", root.display()))?;
    let plan = super::plan_with_map(&root, &base, &map)?;
    let everything = Plan {
        base: base.clone(),
        mode: Mode::Full,
        reason: None,
        changed: Vec::new(),
        unmapped: Vec::new(),
        tests: map.tests(),
        total_tests: plan.total_tests,
    };
    let full = super::commands(&root, &everything);
    let selected = super::commands(&root, &plan);
    let mut ids: Vec<String> = full.iter().flat_map(|c| c.tests.clone()).collect();
    ids.extend(selected.iter().flat_map(RunCmd::history_ids));
    // Before anything runs, so this run's outcomes can't excuse a miss.
    let flaky = log.history.flaky_among(&ids, &FlakyPolicy::default());
    let known_flaky: BTreeSet<&str> = flaky.iter().map(|f| f.id.as_str()).collect();
    let scratch = Scratch::new().context("creating a temporary directory")?;
    let ctx = Ctx::new(&root, &plan, &scratch);
    let suites = ctx.suites(full, selected);
    let fingerprint = super::worktree_fingerprint(&root);
    eprintln!("{}", super::summary(&plan));
    if suites.is_empty() {
        eprintln!("yonk verify: warning: found no test files, so no test runs");
    }

    let mut report = Report {
        base,
        head,
        mode: plan.mode.as_str(),
        reason: plan.reason.clone(),
        selected: plan.tests.len(),
        total_tests: plan.total_tests,
        yonk: started.elapsed().as_secs_f64(),
        ..Report::default()
    };
    for suite in &suites {
        let mut failed = false;
        let mut selected_failed = false;
        let mut outside = BTreeSet::new();
        for step in &suite.steps {
            let start = Instant::now();
            if step.part == Part::Selected {
                let passed = super::run_recorded(
                    &root,
                    &step.cmds,
                    &mut log,
                    &flaky,
                    fingerprint.as_deref(),
                )
                .unwrap_or_else(|e| {
                    eprintln!("yonk verify: {e:#}");
                    false
                });
                report.selected_seconds += start.elapsed().as_secs_f64();
                failed |= !passed;
                selected_failed |= !passed;
                continue;
            }
            let ran = ctx.watch(suite, step, &mut log, fingerprint.as_deref());
            let seconds = start.elapsed().as_secs_f64();
            if step.part == Part::Skipped && !ran.overlaps {
                report.skipped_seconds += seconds;
            } else {
                report.unattributed_seconds += seconds;
            }
            failed |= ran.failed;
            outside.extend(suite.outside(step.part, &ran, selected_failed));
        }
        if let Some(whole) = suite.whole_suite.as_ref().filter(|_| failed) {
            eprintln!("yonk verify: a part of the suite failed, so all of it runs: that decides the exit status");
            let start = Instant::now();
            // Not recorded: failing in a part and passing in the whole is
            // not flaky.
            let ran = ctx.watch(suite, whole, &mut log, None);
            report.rerun_seconds += start.elapsed().as_secs_f64();
            failed = ran.failed;
            if failed {
                outside.extend(suite.outside(whole.part, &ran, selected_failed));
            } else {
                // What a part showed stays reported: it may be intermittent.
                *report
                    .passed_whole
                    .entry((suite.runner, suite.shown_dir()))
                    .or_default() |= !outside.is_empty();
            }
        }
        report.failed |= failed;
        for id in outside {
            let is_flaky = id.as_deref().is_some_and(|id| known_flaky.contains(id));
            let entry = Entry {
                id,
                runner: suite.runner,
                dir: suite.shown_dir(),
            };
            if is_flaky {
                report.flaky.insert(entry);
            } else {
                report.missed.insert(entry);
            }
        }
    }
    if fingerprint.is_some() {
        log.save();
    }

    let markdown = report.markdown();
    // A closed stdout must not cost the report or the exit status.
    let _ = io::stdout().write_all(markdown.as_bytes());
    if let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY").filter(|p| !p.is_empty()) {
        if let Err(e) = append(Path::new(&path), &markdown) {
            eprintln!("yonk verify: warning: could not append to GITHUB_STEP_SUMMARY: {e}");
        }
    }
    if let Some(path) = report_file {
        let doc = crate::json_out::stamp("verify-learn", report.json());
        let text = serde_json::to_string_pretty(&doc)? + "\n";
        std::fs::write(path, text)
            .with_context(|| format!("writing the report to {}", path.display()))?;
    }
    Ok(if report.failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn append(path: &Path, text: &str) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(text.as_bytes())
}

/// A private directory for the runners' JSON results, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> io::Result<Scratch> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("yonk-learn-{}-{nanos}", std::process::id()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir)?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---------------------------------------------------------------------------
// What runs.

/// Which part of a suite a step runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// What `yonk verify` would have run.
    Selected,
    /// Only what it would have left out.
    Skipped,
    /// Both, together.
    Unattributed,
}

/// Commands that are timed together.
#[derive(Debug, PartialEq, Eq)]
struct Step {
    part: Part,
    cmds: Vec<RunCmd>,
    /// Where Jest or Vitest writes its results.
    results: Option<PathBuf>,
    /// Whether pytest finding no test is a pass: the selected ones, excluded
    /// here, may be all there are.
    may_be_empty: bool,
}

/// One framework's tests in one package root.
#[derive(Debug, Default)]
struct Suite {
    runner: &'static str,
    dir: String,
    steps: Vec<Step>,
    /// All of it in one command, if the steps are a split: run when one fails.
    whole_suite: Option<Step>,
    /// The ids the selected commands run whole.
    whole: BTreeSet<String>,
    /// Go packages of which they run some functions only, with those.
    partial: BTreeMap<String, BTreeSet<String>>,
    /// Go import path -> test id.
    packages: BTreeMap<String, String>,
}

impl Suite {
    fn shown_dir(&self) -> String {
        if self.dir.is_empty() {
            ".".into()
        } else {
            self.dir.clone()
        }
    }

    /// The failures of a step that the selection would not have shown: test
    /// ids, and `None` if there is one that can't be tied to a test.
    /// `selected_failed`: whether the selected commands, run alone, did.
    fn outside(&self, part: Part, ran: &Ran, selected_failed: bool) -> BTreeSet<Option<String>> {
        let mut out = BTreeSet::new();
        // Only a split suite has run the selected tests by themselves.
        let selected_passed = self.whole_suite.is_some() && !selected_failed;
        if ran.untied {
            out.insert(None);
        }
        for (id, broken_build) in &ran.failures {
            let partial = self.partial.contains_key(id);
            // The selected functions are in the same test binary, so their
            // command failed to build too. And when the whole suite runs
            // after a split, the other functions' own step has shown theirs.
            if partial && selected_failed && (*broken_build || part == Part::Unattributed) {
                continue;
            }
            if part == Part::Unattributed {
                if self.whole.contains(id) {
                    if selected_passed {
                        // It only fails with the others: a green selection.
                        out.insert(Some(id.clone()));
                    }
                    continue;
                }
                if partial {
                    // A selected function may have failed, or another one.
                    out.insert(None);
                    continue;
                }
            }
            out.insert(Some(id.clone()));
        }
        out
    }
}

/// The short name of a command's runner.
fn runner(cmd: &RunCmd) -> &'static str {
    match cmd.program.as_str() {
        "npx" if cmd.args.iter().any(|a| a == "vitest") => "vitest",
        "npx" => "jest",
        "bun" => "bun",
        "pytest" => "pytest",
        "go" => "go",
        "cargo" => "cargo",
        "mvn" => "mvn",
        _ => "gradle",
    }
}

struct Ctx<'a> {
    root: &'a Path,
    canonical_root: PathBuf,
    mode: Mode,
    /// Repo-relative paths of the selected test files.
    selected: BTreeSet<&'a str>,
    scratch: &'a Path,
}

impl<'a> Ctx<'a> {
    fn new(root: &'a Path, plan: &'a Plan, scratch: &'a Scratch) -> Ctx<'a> {
        Ctx {
            root,
            canonical_root: root.canonicalize().unwrap_or_else(|_| root.to_path_buf()),
            mode: plan.mode,
            selected: plan.tests.iter().map(|t| t.path.as_str()).collect(),
            scratch: &scratch.0,
        }
    }

    /// Every suite of `full`, split by the commands of `selected`.
    fn suites(&self, full: Vec<RunCmd>, mut selected: Vec<RunCmd>) -> Vec<Suite> {
        let places: Vec<(&str, String)> = selected
            .iter()
            .map(|c| (runner(c), c.dir.clone()))
            .collect();
        let mut out = Vec::new();
        for (n, whole) in full.into_iter().enumerate() {
            let (mine, others) = selected
                .into_iter()
                .partition(|c| c.dir == whole.dir && runner(c) == runner(&whole));
            selected = others;
            out.push(self.suite(n, whole, mine, &places));
        }
        out
    }

    fn suite(
        &self,
        n: usize,
        full: RunCmd,
        selected: Vec<RunCmd>,
        places: &[(&str, String)],
    ) -> Suite {
        let mut suite = Suite {
            runner: runner(&full),
            dir: full.dir.clone(),
            ..Suite::default()
        };
        let step = |part, cmds| Step {
            part,
            cmds,
            results: None,
            may_be_empty: false,
        };
        // Also when `yonk verify` would have run the very same command.
        if self.mode == Mode::Full || matches!(&selected[..], [s] if s.args == full.args) {
            suite.steps.push(step(Part::Selected, vec![full]));
            return suite;
        }
        for cmd in &selected {
            if cmd.funcs.is_empty() {
                suite.whole.extend(cmd.tests.iter().cloned());
                continue;
            }
            for id in cmd.history_ids() {
                if let Some((pkg, func)) = id.rsplit_once('#') {
                    let funcs = suite.partial.entry(pkg.to_string()).or_default();
                    funcs.insert(func.to_string());
                }
            }
        }
        if suite.runner == "go" {
            suite.packages = self.go_packages(&suite.dir).unwrap_or_default();
        }
        let results = self.scratch.join(format!("{n}.json"));
        if selected.is_empty() {
            // These run the tests of nested packages too, which may be
            // selected there, and don't say which test took how long.
            let nested = matches!(suite.runner, "bun" | "cargo" | "mvn" | "gradle")
                && places
                    .iter()
                    .any(|(r, dir)| *r == suite.runner && below(&suite.dir, dir));
            let part = if nested {
                Part::Unattributed
            } else {
                Part::Skipped
            };
            suite.steps.push(reporting(step(part, vec![full]), results));
            return suite;
        }
        let rest = self
            .can_split(&suite)
            .then(|| self.discover(&suite, &full))
            .flatten()
            .and_then(|found| self.rest(&suite, &full, found));
        let whole = reporting(step(Part::Unattributed, vec![full]), results.clone());
        match rest {
            Some(rest) => {
                suite.steps.push(step(Part::Selected, selected));
                if !rest.is_empty() {
                    let mut rest = step(Part::Skipped, rest);
                    rest.may_be_empty = suite.runner == "pytest";
                    suite.steps.push(reporting(rest, results));
                }
                suite.whole_suite = Some(whole);
            }
            None => suite.steps.push(whole),
        }
        suite
    }

    /// Whether running this suite in two parts can be safe at all, going by
    /// its runner and configuration.
    fn can_split(&self, suite: &Suite) -> bool {
        let supported = match suite.runner {
            "pytest" | "jest" => true,
            "vitest" => {
                !self.vitest_has_projects(&suite.dir) && !suite.whole.iter().any(|f| is_glob(f))
            }
            "go" => self
                .output("go", &suite.dir, &["env", "GOVERSION"])
                .is_some_and(|version| go_can_skip(&version)),
            _ => false,
        };
        supported && !self.has_coverage_gate(&suite.dir)
    }

    /// The test files (for Go: package ids) the runner itself finds for
    /// `full`. `None` if it can't list them, or doesn't list a selected one:
    /// the whole suite doesn't run that, so its failure must not count.
    fn discover(&self, suite: &Suite, full: &RunCmd) -> Option<Vec<String>> {
        let listing = |flags: &[&str]| {
            let mut args = full.args.clone();
            if suite.runner == "vitest" {
                args.retain(|a| a != "run");
            }
            args.extend(super::strs(flags));
            self.output(&full.program, &suite.dir, &args)
        };
        let found: Vec<String> = match suite.runner {
            "go" => {
                let ids: BTreeSet<&String> = suite.packages.values().collect();
                let listed = suite.whole.iter().chain(suite.partial.keys());
                return listed
                    .into_iter()
                    .all(|id| ids.contains(id))
                    .then(|| ids.into_iter().cloned().collect());
            }
            // An absolute verbosity: `-q` would add to one in `addopts`.
            "pytest" => pytest_files(&listing(&["--collect-only", "--verbosity=-1"])?),
            "jest" => {
                let text = listing(&["--listTests", "--json"])?;
                let line = text.lines().rfind(|l| l.starts_with('['))?;
                serde_json::from_str(line).ok()?
            }
            // Vitest 2.1 or later; an older one refuses the flag.
            "vitest" => vitest_files(&listing(&["list", "--filesOnly", "--json"])?)?,
            _ => return None,
        };
        let dir = self.root.join(&suite.dir);
        let real: BTreeSet<PathBuf> = found
            .iter()
            .filter_map(|f| dir.join(f).canonicalize().ok())
            .collect();
        let is_found = |path: &String| {
            let path = self.root.join(path).canonicalize();
            path.is_ok_and(|path| real.contains(&path))
        };
        suite.whole.iter().all(is_found).then_some(found)
    }

    /// The commands that run all of `full` but the selected tests (none if
    /// nothing is left), or `None` if they don't fit a command line. `found`
    /// is from [`Self::discover`].
    fn rest(&self, suite: &Suite, full: &RunCmd, found: Vec<String>) -> Option<Vec<RunCmd>> {
        let mut rest = full.clone();
        rest.exact = false;
        rest.tests
            .retain(|t| !suite.whole.contains(t) && !suite.partial.contains_key(t));
        // The selected files, relative to the directory of the command.
        let files = || {
            suite.whole.iter().map(|path| {
                path.strip_prefix(suite.dir.as_str())
                    .unwrap_or(path)
                    .trim_start_matches('/')
            })
        };
        let cmds = match suite.runner {
            "pytest" => {
                rest.args.extend(files().map(|f| format!("--ignore={f}")));
                vec![rest]
            }
            "vitest" => {
                for file in files() {
                    rest.args.extend(["--exclude".to_string(), file.into()]);
                }
                rest.args.push("--passWithNoTests".into());
                vec![rest]
            }
            "jest" => {
                let left = self.without_selected(suite, found);
                if left.is_empty() {
                    return Some(Vec::new());
                }
                rest.args.push("--runTestsByPath".into());
                rest.args.extend(left);
                vec![rest]
            }
            "go" => go_rest(suite, &rest),
            _ => return None,
        };
        let fits = |c: &RunCmd| c.args.iter().map(|a| a.len() + 1).sum::<usize>() <= MAX_ARG_BYTES;
        cmds.iter().all(fits).then_some(cmds)
    }

    /// The stdout of a program that only lists things.
    fn output<S: AsRef<std::ffi::OsStr>>(
        &self,
        program: &str,
        dir: &str,
        args: &[S],
    ) -> Option<String> {
        let out = Command::new(program)
            .args(args)
            .current_dir(self.root.join(dir))
            .stdin(Stdio::null())
            .output()
            .ok()?;
        out.status.success().then_some(())?;
        String::from_utf8(out.stdout).ok()
    }

    /// Import path -> test id of every package of the Go module in `dir`.
    fn go_packages(&self, dir: &str) -> Option<BTreeMap<String, String>> {
        let args = ["list", "-f", "{{.ImportPath}}|{{.Dir}}", "./..."];
        let module = self.canonical_root.join(dir);
        let listing = self.output("go", dir, &args)?;
        go_package_ids(&listing, &module, dir)
    }

    /// The files Jest itself found, without the selected ones.
    fn without_selected(&self, suite: &Suite, files: Vec<String>) -> Vec<String> {
        let selected: BTreeSet<PathBuf> = suite
            .whole
            .iter()
            .filter_map(|p| self.root.join(p).canonicalize().ok())
            .collect();
        let is_selected = |f: &String| {
            Path::new(f)
                .canonicalize()
                .is_ok_and(|f| selected.contains(&f))
        };
        files.into_iter().filter(|f| !is_selected(f)).collect()
    }

    /// The names and texts of the test configuration in the root and `dir`.
    /// `None` if one can't be read.
    fn configs(&self, dir: &str) -> Option<Vec<(String, String)>> {
        const NAMES: &[&str] = &[
            "pyproject.toml",
            "setup.cfg",
            "tox.ini",
            "pytest.ini",
            ".pytest.ini",
            "pytest.toml",
            ".pytest.toml",
            ".coveragerc",
            "package.json",
        ];
        const PREFIXES: &[&str] = &["vitest.", "vite.config.", "jest.config."];
        let mut out = Vec::new();
        for dir in BTreeSet::from(["", dir]) {
            for entry in std::fs::read_dir(self.root.join(dir)).ok()? {
                let entry = entry.ok()?;
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                let is_config =
                    NAMES.contains(&name.as_str()) || PREFIXES.iter().any(|p| name.starts_with(p));
                if is_config && entry.path().is_file() {
                    let text = std::fs::read(entry.path()).ok()?;
                    let text = String::from_utf8_lossy(&text).into_owned();
                    let place = Path::new(dir).join(name);
                    out.push((place.to_string_lossy().into_owned(), text));
                }
            }
        }
        Some(out)
    }

    /// Whether half a suite could fail on its coverage alone.
    fn has_coverage_gate(&self, dir: &str) -> bool {
        const WORDS: &[&str] = &[
            "fail_under",
            "fail-under",
            "coverageThreshold",
            "thresholds",
        ];
        let gated = |text: &str| WORDS.iter().any(|w| text.contains(w));
        let addopts = std::env::var_os("PYTEST_ADDOPTS").unwrap_or_default();
        gated(&addopts.to_string_lossy())
            || self
                .configs(dir)
                .map_or(true, |configs| configs.iter().any(|(_, text)| gated(text)))
    }

    /// Whether Vitest may run several projects, where `--exclude` is untested.
    fn vitest_has_projects(&self, dir: &str) -> bool {
        self.configs(dir).map_or(true, |configs| {
            configs.iter().any(|(path, text)| {
                let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                name.starts_with("vit")
                    && [name, text]
                        .iter()
                        .any(|t| t.contains("projects") || t.contains("workspace"))
            })
        })
    }
}

/// `step` with the arguments that make its runner name the failing tests.
fn reporting(mut step: Step, results: PathBuf) -> Step {
    for cmd in &mut step.cmds {
        let file = results.display();
        let (at, args) = match runner(cmd) {
            "pytest" => (0, vec!["-rfE".to_string()]),
            // Before the paths.
            "jest" => (2, vec!["--json".into(), format!("--outputFile={file}")]),
            "vitest" => (
                3,
                vec![
                    "--reporter=default".into(),
                    "--reporter=json".into(),
                    format!("--outputFile.json={file}"),
                ],
            ),
            _ => continue,
        };
        cmd.args.splice(at..at, args);
        if cmd.program == "npx" {
            step.results = Some(results.clone());
        }
    }
    step
}

/// Whether repo-relative directory `inner` is below `dir`.
fn below(dir: &str, inner: &str) -> bool {
    inner != dir
        && (dir.is_empty()
            || inner
                .strip_prefix(dir)
                .is_some_and(|rest| rest.starts_with('/')))
}

/// Whether Vitest would read `path` as a pattern.
fn is_glob(path: &str) -> bool {
    path.starts_with('!') || path.contains(['*', '?', '[', ']', '{', '}', '(', ')', '\\'])
}

/// The test files in the output of `pytest --collect-only --verbosity=-1`,
/// which has a line like `tests/test_a.py::test_x` for each test it would run.
fn pytest_files(listing: &str) -> Vec<String> {
    let files: BTreeSet<String> = listing
        .lines()
        .filter_map(|line| Some(strip_ansi(line).split_once("::")?.0.to_string()))
        .collect();
    files.into_iter().collect()
}

/// The files in the output of `vitest list --filesOnly --json`.
fn vitest_files(listing: &str) -> Option<Vec<String>> {
    let start = listing
        .lines()
        .position(|line| line.starts_with('['))
        .unwrap_or_default();
    let json: Vec<&str> = listing.lines().skip(start).collect();
    let files: Vec<Value> = serde_json::from_str(&json.join("\n")).ok()?;
    let file = |f: &Value| f["file"].as_str().map(str::to_string);
    files.iter().map(file).collect()
}

/// Whether this Go (`go env GOVERSION`) has `go test -skip`: 1.20 or later.
fn go_can_skip(version: &str) -> bool {
    let minor = version.trim().strip_prefix("go1.").map(|rest| {
        let end = rest.find(|c: char| !c.is_ascii_digit());
        &rest[..end.unwrap_or(rest.len())]
    });
    minor
        .and_then(|m| m.parse::<u32>().ok())
        .is_some_and(|m| m >= 20)
}

/// `go list` output (`import path|directory` lines) as import path -> test id
/// ([`super::test_id`]) for the module at `module`, repo-relative `dir`.
fn go_package_ids(listing: &str, module: &Path, dir: &str) -> Option<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for line in listing.lines().filter(|l| !l.is_empty()) {
        let (import, at) = line.split_once('|')?;
        let at = Path::new(at);
        let at = at.canonicalize().unwrap_or_else(|_| at.to_path_buf());
        let rel = at.strip_prefix(module).ok()?.to_str()?.replace('\\', "/");
        let pkg = if rel.is_empty() {
            ".".to_string()
        } else {
            format!("./{rel}")
        };
        let id = if dir.is_empty() {
            pkg
        } else {
            format!("{dir}:{pkg}")
        };
        out.insert(import.to_string(), id);
    }
    Some(out)
}

/// The Go commands for everything the selected ones leave out: the other
/// packages, and the other functions of partly selected packages, one command
/// per set of functions. `rest` has the ids of the other packages.
fn go_rest(suite: &Suite, rest: &RunCmd) -> Vec<RunCmd> {
    let mut others = Vec::new();
    let mut by_funcs: BTreeMap<&BTreeSet<String>, Vec<&str>> = BTreeMap::new();
    for (import, id) in &suite.packages {
        if let Some(funcs) = suite.partial.get(id) {
            by_funcs.entry(funcs).or_default().push(import);
        } else if !suite.whole.contains(id) {
            others.push(import.as_str());
        }
    }
    let cmd = |flags: Vec<String>, packages: Vec<&str>, tests: Vec<String>| RunCmd {
        args: ["test".to_string()]
            .into_iter()
            .chain(flags)
            .chain(packages.into_iter().map(str::to_string))
            .collect(),
        tests,
        ..rest.clone()
    };
    let mut out = Vec::new();
    if !others.is_empty() {
        out.push(cmd(Vec::new(), others, rest.tests.clone()));
    }
    for (funcs, packages) in by_funcs {
        let names: Vec<String> = funcs.iter().map(|f| super::regex_quote(f)).collect();
        let skip = format!("^({})$", names.join("|"));
        // No ids: a pass of half a package is not a pass of the package.
        out.push(cmd(vec!["-skip".into(), skip], packages, Vec::new()));
    }
    out
}

// ---------------------------------------------------------------------------
// Running and finding the failures.

/// What came of a step outside the selection.
#[derive(Debug, Default)]
struct Ran {
    failed: bool,
    /// The failing test ids, and whether that was a broken Go build.
    failures: BTreeMap<String, bool>,
    /// Whether something failed that can't be tied to a test.
    untied: bool,
    /// Whether selected tests ran too, or may have.
    overlaps: bool,
}

impl Ctx<'_> {
    /// Run a step and find the tests that failed.
    fn watch(
        &self,
        suite: &Suite,
        step: &Step,
        log: &mut FlakyLog,
        fingerprint: Option<&str>,
    ) -> Ran {
        for cmd in &step.cmds {
            super::announce(cmd);
        }
        let results: Vec<io::Result<(ExitStatus, Scan)>> = match &step.cmds[..] {
            [cmd] => vec![tee(self.root, cmd, suite.runner)],
            // At once, like `go test` runs its packages: one after the other
            // would overstate the time that is saved.
            cmds => super::run_parallel(self.root, cmds)
                .into_iter()
                .map(|result| {
                    result.map(|output| {
                        let _ = io::stdout().write_all(&output.stdout);
                        let _ = io::stderr().write_all(&output.stderr);
                        let mut scan = Scan::new(suite.runner);
                        scan.feed(&output.stdout);
                        scan.finish();
                        (output.status, scan)
                    })
                })
                .collect(),
        };
        let mut ran = Ran::default();
        let files = step.results.as_deref().map(|p| self.js_results(p));
        if let Some(files) = &files {
            // Without results it is unknown what ran: claim no saving.
            ran.overlaps = !self.selected.is_empty()
                && files.as_ref().map_or(true, |files| {
                    files
                        .iter()
                        .any(|(id, _)| id.as_deref().is_some_and(|id| self.selected.contains(id)))
                });
        }
        for (cmd, result) in step.cmds.iter().zip(results) {
            let (status, scan) = match result {
                Ok(done) => done,
                Err(e) => {
                    eprintln!("yonk verify: {:#}", super::not_started(&cmd.program, e));
                    ran.failed = true;
                    ran.untied = true;
                    continue;
                }
            };
            if step.may_be_empty && status.code() == Some(5) {
                continue;
            }
            let mut record = |cmd: &RunCmd, passed| {
                if let Some(fp) = fingerprint {
                    super::record_outcome(&mut log.history, cmd, passed, fp);
                }
            };
            if status.success() {
                record(cmd, true);
                continue;
            }
            ran.failed = true;
            let failures: Vec<(Option<String>, bool)> = match &files {
                Some(files) => files
                    .iter()
                    .flatten()
                    .filter(|(_, failed)| *failed)
                    .map(|(id, _)| (id.clone(), false))
                    .collect(),
                None => scan
                    .lines
                    .iter()
                    .map(|line| match suite.runner {
                        "go" => go_failure(line, &suite.packages),
                        _ => (pytest_failure(line, self.root), false),
                    })
                    .collect(),
            };
            ran.untied |= failures.is_empty() || died(suite.runner, status);
            for (id, broken_build) in failures {
                let Some(id) = id else {
                    ran.untied = true;
                    continue;
                };
                if cmd.tests.contains(&id) {
                    let one = RunCmd {
                        tests: vec![id.clone()],
                        exact: true,
                        ..cmd.clone()
                    };
                    record(&one, false);
                }
                *ran.failures.entry(id).or_insert(true) &= broken_build;
            }
        }
        ran
    }

    /// The test files of a Jest or Vitest JSON report (`None` for one outside
    /// the repository) and whether each failed. `None` if there is no report.
    fn js_results(&self, path: &Path) -> Option<Vec<(Option<String>, bool)>> {
        let text = std::fs::read(path).ok()?;
        let _ = std::fs::remove_file(path);
        let report: Value = serde_json::from_slice(&text).ok()?;
        let files = report["testResults"].as_array()?.iter().map(|file| {
            let id = file["name"].as_str().and_then(|name| {
                let name = Path::new(name).canonicalize().ok()?;
                let rel = name.strip_prefix(&self.canonical_root).ok()?;
                Some(rel.to_str()?.replace('\\', "/"))
            });
            (id, file["status"] == "failed")
        });
        Some(files.collect())
    }
}

/// Whether the runner stopped before it could name every failure.
fn died(runner: &str, status: ExitStatus) -> bool {
    match status.code() {
        None => true,
        // 1: tests failed, 2: collection errors. Others are its own errors.
        Some(code) if runner == "pytest" => code > 2,
        // A shell or npx reports a signal like this.
        Some(code) => code >= 128,
    }
}

/// Run `cmd`, passing its output on as it comes, and scan its stdout.
fn tee(root: &Path, cmd: &RunCmd, runner: &'static str) -> io::Result<(ExitStatus, Scan)> {
    let mut child = Command::new(&cmd.program)
        .args(&cmd.args)
        .current_dir(root.join(&cmd.dir))
        .stdout(Stdio::piped())
        .spawn()?;
    let scan = Arc::new(Mutex::new(Scan::new(runner)));
    let (done, finished) = mpsc::channel();
    if let Some(mut stdout) = child.stdout.take() {
        let scan = Arc::clone(&scan);
        std::thread::spawn(move || {
            let mut buf = [0; 16 * 1024];
            loop {
                match stdout.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        // Keep reading if ours is closed: the runner must
                        // not die of a broken pipe.
                        let mut out = io::stdout();
                        let _ = out.write_all(&buf[..n]).and_then(|()| out.flush());
                        if let Ok(mut scan) = scan.lock() {
                            scan.feed(&buf[..n]);
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            let _ = done.send(());
        });
    }
    let status = child.wait()?;
    let _ = finished.recv_timeout(OUTPUT_GRACE);
    let mut scan = scan
        .lock()
        .map(|mut s| std::mem::replace(&mut *s, Scan::new(runner)))
        .unwrap_or_else(|_| Scan::new(runner));
    scan.finish();
    Ok((status, scan))
}

/// Picks the lines that name failing tests out of a runner's stdout.
#[derive(Debug)]
struct Scan {
    runner: &'static str,
    /// The line so far.
    partial: Vec<u8>,
    /// pytest: whether its closing summary has begun.
    in_summary: bool,
    lines: Vec<String>,
}

impl Scan {
    fn new(runner: &'static str) -> Scan {
        Scan {
            runner,
            partial: Vec::new(),
            in_summary: false,
            lines: Vec::new(),
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        if !matches!(self.runner, "pytest" | "go") {
            return;
        }
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            self.partial.extend_from_slice(part);
            if part.ends_with(b"\n") {
                self.finish();
            }
        }
    }

    /// The line read so far is complete.
    fn finish(&mut self) {
        let line = std::mem::take(&mut self.partial);
        let line = strip_ansi(&String::from_utf8_lossy(&line));
        let line = line.trim_end();
        if self.runner == "go" {
            if line.starts_with("FAIL\t") {
                self.lines.push(line.to_string());
            }
        } else if line.starts_with('=')
            && line.trim_matches('=').trim() == "short test summary info"
        {
            // A test can print one too: the last one counts.
            self.in_summary = true;
            self.lines.clear();
        } else if self.in_summary && (line.starts_with("FAILED ") || line.starts_with("ERROR ")) {
            self.lines.push(line.to_string());
        }
    }
}

/// `text` without terminal control sequences (`ESC [ ... letter`).
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.next() == Some('[') {
            chars.by_ref().find(|c| ('@'..='~').contains(c));
        }
    }
    out
}

/// The test file of a pytest summary line, like
/// `FAILED tests/test_a.py::test_x - assert 0`. Only the path of a real file: the rest of the line is the
/// runner's output, which must not get into the report.
fn pytest_failure(line: &str, root: &Path) -> Option<String> {
    let (_, rest) = line.split_once(' ')?;
    let before = |sep: &str| rest.split_once(sep).map_or(rest, |(path, _)| path);
    [before("::"), rest, before(" - ")]
        .into_iter()
        .map(|path| path.replace('\\', "/"))
        .find(|path| {
            let inside = Path::new(path)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)));
            inside && root.join(path).is_file()
        })
}

/// The test id of a line like `FAIL\texample.com/m/pkg\t0.01s`, and whether
/// the package didn't build.
fn go_failure(line: &str, packages: &BTreeMap<String, String>) -> (Option<String>, bool) {
    let rest = line.strip_prefix("FAIL\t").unwrap_or(line);
    let import = rest.split(['\t', ' ']).next().unwrap_or(rest);
    let broken = rest.ends_with("[build failed]");
    (packages.get(import).cloned(), broken)
}

// ---------------------------------------------------------------------------
// The report.

/// A failure outside the selection.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Entry {
    /// `None`: the failing command can't be tied to one test.
    id: Option<String>,
    runner: &'static str,
    dir: String,
}

#[derive(Debug, Default)]
struct Report {
    base: String,
    head: String,
    mode: &'static str,
    reason: Option<String>,
    selected: usize,
    total_tests: usize,
    selected_seconds: f64,
    skipped_seconds: f64,
    unattributed_seconds: f64,
    /// Whole suites that ran again because a part of them failed.
    rerun_seconds: f64,
    /// Those of them that passed, as runner and directory, and whether a
    /// failure outside the selection was seen in a part.
    passed_whole: BTreeMap<(&'static str, String), bool>,
    /// Yonk's own seconds, up to the first test.
    yonk: f64,
    missed: BTreeSet<Entry>,
    flaky: BTreeSet<Entry>,
    /// Whether any whole suite failed.
    failed: bool,
}

fn millis(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}

impl Report {
    /// The seconds the selection saves, and those it loses: one is 0.
    fn balance(&self) -> (f64, f64) {
        let saved = millis(millis(self.skipped_seconds) - millis(self.yonk));
        (saved.max(0.0), (-saved).max(0.0))
    }

    fn json(&self) -> Value {
        let (saved, slower) = self.balance();
        let failures = |entries: &BTreeSet<Entry>| -> Vec<Value> {
            entries
                .iter()
                .map(|e| json!({ "id": e.id, "runner": e.runner, "dir": e.dir }))
                .collect()
        };
        json!({
            "base": self.base,
            "head": self.head,
            "mode": self.mode,
            "reason": self.reason,
            "selected": self.selected,
            "total_tests": self.total_tests,
            "selected_seconds": millis(self.selected_seconds),
            "skipped_seconds": millis(self.skipped_seconds),
            "unattributed_seconds": millis(self.unattributed_seconds),
            "rerun_seconds": millis(self.rerun_seconds),
            "yonk_seconds": millis(self.yonk),
            "saved_seconds": saved,
            "slower_seconds": slower,
            "missed": failures(&self.missed),
            "flaky": failures(&self.flaky),
        })
    }

    fn markdown(&self) -> String {
        let mut out = String::from("### yonk verify --learn\n\n");
        out.push_str(&format!(
            "The full suite {}. The selection would have run {} of {} test files (mode {}",
            if self.failed { "**failed**" } else { "passed" },
            self.selected,
            self.total_tests,
            self.mode,
        ));
        if let Some(reason) = &self.reason {
            out.push_str(&format!(": {}", code(reason)));
        }
        out.push_str(").\n\n| Part | Seconds |\n| --- | ---: |\n");
        for (name, seconds) in [
            ("Selected tests", self.selected_seconds),
            ("Skipped by the selection", self.skipped_seconds),
            (
                "Unattributed (could not be split)",
                self.unattributed_seconds,
            ),
            ("Yonk itself", self.yonk),
        ] {
            out.push_str(&format!("| {name} | {seconds:.1} |\n"));
        }
        if self.rerun_seconds > 0.0 {
            out.push_str(&format!(
                "\nA part of a suite failed, so the whole suite ran too ({:.1} s, not in the \
                 table). Its result decides the exit status.\n",
                self.rerun_seconds
            ));
        }
        for ((runner, dir), seen_outside) in &self.passed_whole {
            let dir = code(dir);
            out.push_str(&if *seen_outside {
                format!(
                    "\nA failure outside the selection was seen when a part of the {runner} tests \
                     in {dir} ran by itself. The suite then **passed as a whole**: the failure is \
                     listed below, and may be intermittent or depend on other tests.\n"
                )
            } else {
                format!(
                    "\nThe tests of {runner} in {dir} **passed as a whole** after a part of them \
                     failed: some may be flaky or depend on others.\n"
                )
            });
        }
        let (saved, slower) = self.balance();
        if slower > 0.0 {
            out.push_str(&format!(
                "\nThe selection **would have been slower by about {slower:.1} s**: \
                 Yonk itself took longer than the tests it would have skipped.\n"
            ));
        } else {
            out.push_str(&format!(
                "\nThe selection would have saved about **{saved:.1} s** (skipped minus Yonk \
                 itself). This is an estimate: running a suite in two parts adds a runner \
                 start-up.\n"
            ));
        }
        if self.missed.is_empty() && self.flaky.is_empty() {
            out.push_str("\nThe selection would have missed no failure.\n");
        }
        if !self.missed.is_empty() {
            out.push_str("\n**Failures the selection would have missed:**\n\n");
            list(&mut out, &self.missed);
        }
        if !self.flaky.is_empty() {
            out.push_str(
                "\nFailures the selection would not have shown, of tests known to be flaky:\n\n",
            );
            list(&mut out, &self.flaky);
        }
        out
    }
}

fn list(out: &mut String, entries: &BTreeSet<Entry>) {
    for entry in entries.iter().take(MAX_LISTED) {
        out.push_str(&match &entry.id {
            Some(id) => format!("- {} ({})\n", code(id), entry.runner),
            None => format!(
                "- possible miss: a failure of {} in {} can't be tied to one test\n",
                entry.runner,
                code(&entry.dir)
            ),
        });
    }
    if entries.len() > MAX_LISTED {
        out.push_str(&format!("- and {} more\n", entries.len() - MAX_LISTED));
    }
}

/// `text` as a one-line Markdown code span, so a path like `@scope/x` pings
/// nobody and nothing in it is markup.
fn code(text: &str) -> String {
    let text = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest + 1);
    let pad = if text.starts_with('`') || text.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{text}{pad}{fence}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn cmd(program: &str, args: &[&str], tests: &[&str]) -> RunCmd {
        RunCmd {
            dir: String::new(),
            program: program.into(),
            args: super::super::strs(args),
            tests: super::super::strs(tests),
            exact: false,
            funcs: Vec::new(),
            run_ids: Vec::new(),
        }
    }

    fn ctx<'a>(root: &'a Path, selected: &[&'a str]) -> Ctx<'a> {
        Ctx {
            root,
            canonical_root: root.canonicalize().unwrap(),
            mode: Mode::Selected,
            selected: selected.iter().copied().collect(),
            scratch: root,
        }
    }

    fn parts(suite: &Suite) -> Vec<Part> {
        suite.steps.iter().map(|s| s.part).collect()
    }

    #[test]
    fn a_loss_is_never_hidden() {
        for (skipped, yonk, want, phrase) in [
            (10.0, 2.5, (7.5, 0.0), "saved about **7.5 s**"),
            (1.0, 3.0, (0.0, 2.0), "slower by about 2.0 s"),
            (0.0, 0.25, (0.0, 0.25), "slower by"),
            (2.0, 2.0, (0.0, 0.0), "saved about **0.0 s**"),
        ] {
            let report = Report {
                skipped_seconds: skipped,
                yonk,
                unattributed_seconds: 100.0,
                ..Report::default()
            };
            assert_eq!(report.balance(), want, "{skipped} {yonk}");
            let json = report.json();
            assert_eq!(json["saved_seconds"], want.0);
            assert_eq!(json["slower_seconds"], want.1);
            let text = report.markdown();
            assert!(text.contains(phrase), "{text}");
        }
    }

    #[test]
    fn the_summary_names_at_most_twenty() {
        let entry = |id: Option<String>| Entry {
            id,
            runner: "pytest",
            dir: ".".into(),
        };
        let mut report = Report::default();
        report.missed.insert(entry(None));
        for i in 0..25 {
            report.missed.insert(entry(Some(format!("t/`{i:02}.py"))));
        }
        let text = report.markdown();
        assert!(text.contains("possible miss: a failure of pytest in `.`"));
        assert!(text.contains("- ``t/`00.py`` (pytest)"), "{text}");
        assert!(text.contains("- and 6 more"), "{text}");
        assert_eq!(text.matches("\n- ").count(), 21);
    }

    #[test]
    fn no_failure_is_claimed_only_without_any() {
        let entries = || {
            BTreeSet::from([Entry {
                id: Some("t/a.py".into()),
                runner: "pytest",
                dir: ".".into(),
            }])
        };
        let none = BTreeSet::new;
        for (missed, flaky, want) in [
            (none(), none(), [true, false, false]),
            (none(), entries(), [false, false, true]),
            (entries(), none(), [false, true, false]),
        ] {
            let report = Report {
                missed,
                flaky,
                ..Report::default()
            };
            let text = report.markdown();
            let has = [
                "would have missed no failure",
                "Failures the selection would have missed:",
                "known to be flaky",
            ]
            .map(|phrase| text.contains(phrase));
            assert_eq!(has, want, "{text}");
        }
    }

    #[test]
    fn pytest_summary_with_colour() {
        let dir = TempDir::new("learn-pytest");
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        for file in ["a.py", "b - c.py", "d.py"] {
            std::fs::write(dir.join("tests").join(file), "").unwrap();
        }
        let output = "FAILED tests/a.py::before\n\
            === short test summary info ===\nFAILED tests/a.py::printed_by_a_test\n\
            \u{1b}[36m\u{1b}[1m====== short test summary info ======\u{1b}[0m\n\
            \u{1b}[31mFAILED\u{1b}[0m tests/b - c.py::\u{1b}[1mtest_x\u{1b}[0m - assert 'a::b'\n\
            \u{1b}[31mERROR\u{1b}[0m tests/d.py - ImportError: x::y\n\
            ERROR secret output\nother tests/a.py\n=== 2 failed ===";
        // However the output is cut up.
        for size in [1, 7, output.len()] {
            let mut scan = Scan::new("pytest");
            for chunk in output.as_bytes().chunks(size) {
                scan.feed(chunk);
            }
            scan.finish();
            let ids: Vec<_> = scan
                .lines
                .iter()
                .map(|l| pytest_failure(l, dir.path()))
                .collect();
            let want = [
                Some("tests/b - c.py".to_string()),
                Some("tests/d.py".into()),
                None,
            ];
            assert_eq!(ids, want, "chunks of {size}");
        }
        assert_eq!(pytest_failure("FAILED ../x.py::a", dir.path()), None);
    }

    #[test]
    fn go_fail_lines() {
        let packages: BTreeMap<String, String> = [("ex.com/m", "."), ("ex.com/m/a", "./a")]
            .map(|(k, v)| (k.into(), v.into()))
            .into();
        let mut scan = Scan::new("go");
        scan.feed(
            b"--- FAIL: TestA (0.00s)\nFAIL\nFAIL\tex.com/m/a\t0.009s\nok  \tex.com/m/b\t0.1s\n\
              FAIL\tex.com/m [build failed]\nFAIL\tother [setup failed]\nFAIL\n",
        );
        let found: Vec<_> = scan
            .lines
            .iter()
            .map(|l| go_failure(l, &packages))
            .collect();
        let want = [
            (Some("./a".to_string()), false),
            (Some(".".into()), true),
            (None, false),
        ];
        assert_eq!(found, want);
    }

    #[test]
    fn go_versions_with_skip() {
        for (version, want) in [
            ("go1.20\n", true),
            ("go1.27.5", true),
            ("go1.21rc2", true),
            ("go1.19.13", false),
            ("devel go1.22-abc", false),
            ("", false),
        ] {
            assert_eq!(go_can_skip(version), want, "{version:?}");
        }
    }

    #[test]
    fn go_rest_groups_packages_by_their_selected_functions() {
        let ids = go_package_ids(
            "m|/r/x\nm/a|/r/x/a\nm/b|/r/x/b\nm/c|/r/x/c\nm/d|/r/x/d\n",
            Path::new("/r/x"),
            "x",
        )
        .unwrap();
        assert_eq!(ids["m"], "x:.");
        assert_eq!(ids["m/a"], "x:./a");
        let suite = Suite {
            runner: "go",
            packages: ids,
            whole: set(&["x:./d"]),
            partial: [
                ("x:./a".to_string(), set(&["TestA", "TestB"])),
                ("x:./b".to_string(), set(&["TestA"])),
                ("x:./c".to_string(), set(&["TestA", "TestB"])),
            ]
            .into(),
            ..Suite::default()
        };
        let cmds = go_rest(&suite, &cmd("go", &["test", "./..."], &["x:."]));
        let got: Vec<(String, usize)> = cmds
            .iter()
            .map(|c| (c.args.join(" "), c.tests.len()))
            .collect();
        let want = [
            ("test m".to_string(), 1),
            ("test -skip ^(TestA)$ m/b".into(), 0),
            ("test -skip ^(TestA|TestB)$ m/a m/c".into(), 0),
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn failures_are_classified_by_what_the_step_ran() {
        let suite = Suite {
            runner: "go",
            whole: set(&["./w"]),
            partial: [("./p".to_string(), set(&["TestA"]))].into(),
            ..Suite::default()
        };
        let some = |id: &str| Some(id.to_string());
        for (part, failures, untied, selected_failed, want) in [
            // By step: the other half of a partly selected package.
            (
                Part::Skipped,
                vec![("./p", false)],
                false,
                true,
                vec![some("./p")],
            ),
            (Part::Skipped, vec![("./p", true)], false, true, vec![]),
            (
                Part::Skipped,
                vec![("./p", true)],
                false,
                false,
                vec![some("./p")],
            ),
            (
                Part::Skipped,
                vec![("./x", true)],
                true,
                true,
                vec![None, some("./x")],
            ),
            (
                Part::Unattributed,
                vec![("./w", false)],
                false,
                false,
                vec![],
            ),
            (
                Part::Unattributed,
                vec![("./w", false), ("./p", false), ("./x", false)],
                false,
                false,
                vec![None, some("./x")],
            ),
            // The whole suite after a split of which the selection failed.
            (
                Part::Unattributed,
                vec![("./w", false), ("./p", false), ("./x", false)],
                false,
                true,
                vec![some("./x")],
            ),
        ] {
            let ran = Ran {
                failed: true,
                failures: failures
                    .iter()
                    .map(|(id, broken)| (id.to_string(), *broken))
                    .collect(),
                untied,
                overlaps: false,
            };
            let got: Vec<_> = suite
                .outside(part, &ran, selected_failed)
                .into_iter()
                .collect();
            assert_eq!(got, want, "{part:?} {failures:?}");
        }
    }

    #[test]
    fn a_selected_test_that_fails_only_in_the_whole_suite_is_a_miss() {
        let ran = Ran {
            failed: true,
            failures: [("t/a.py".to_string(), false)].into(),
            ..Ran::default()
        };
        for (split, selected_failed, missed) in [
            (true, false, true),
            (true, true, false),
            // Never run alone: how the selection would have ended is unknown.
            (false, false, false),
        ] {
            let suite = Suite {
                runner: "pytest",
                whole: set(&["t/a.py"]),
                whole_suite: split.then(|| Step {
                    part: Part::Unattributed,
                    cmds: Vec::new(),
                    results: None,
                    may_be_empty: false,
                }),
                ..Suite::default()
            };
            let got = suite.outside(Part::Unattributed, &ran, selected_failed);
            let want: Vec<_> = missed
                .then(|| Some("t/a.py".to_string()))
                .into_iter()
                .collect();
            assert_eq!(
                got.into_iter().collect::<Vec<_>>(),
                want,
                "{split} {selected_failed}"
            );
        }
    }

    #[test]
    fn cargo_is_never_split_and_its_failure_is_a_possible_miss() {
        let dir = TempDir::new("learn-cargo");
        let ctx = ctx(dir.path(), &["tests/a.rs"]);
        let full = cmd("cargo", &["test"], &["tests/a.rs", "tests/b.rs"]);
        let selected = cmd("cargo", &["test", "--test", "a"], &["tests/a.rs"]);
        let suites = ctx.suites(vec![full.clone()], vec![selected]);
        assert_eq!(parts(&suites[0]), [Part::Unattributed]);
        assert_eq!(suites[0].steps[0].cmds, std::slice::from_ref(&full));
        // A failure names no test, whatever was selected.
        let ran = Ran {
            failed: true,
            untied: true,
            ..Ran::default()
        };
        let outside = suites[0].outside(Part::Unattributed, &ran, false);
        assert_eq!(outside.into_iter().collect::<Vec<_>>(), [None]);

        // The same command as `yonk verify` would run is the selection.
        let suites = ctx.suites(vec![full.clone()], vec![full]);
        assert_eq!(parts(&suites[0]), [Part::Selected]);
    }

    #[test]
    fn a_suite_that_runs_nested_selected_tests_claims_no_saving() {
        let dir = TempDir::new("learn-nested");
        let ctx = ctx(dir.path(), &[]);
        let root = cmd("./gradlew", &["test"], &["src/test/java/ATest.java"]);
        let nested = RunCmd {
            dir: "lib".into(),
            program: "../gradlew".into(),
            ..root.clone()
        };
        let mut selected = nested.clone();
        selected.args.extend(["--tests".into(), "BTest".into()]);
        let suites = ctx.suites(vec![root.clone(), nested.clone()], vec![selected]);
        assert_eq!(parts(&suites[0]), [Part::Unattributed]);
        assert_eq!(parts(&suites[1]), [Part::Unattributed]);
        // Nothing selected anywhere: all of it would have been skipped.
        let suites = ctx.suites(vec![root, nested], Vec::new());
        assert_eq!(parts(&suites[0]), [Part::Skipped]);
        assert_eq!(parts(&suites[1]), [Part::Skipped]);
    }

    #[test]
    fn vitest_splits_unless_it_is_unsafe() {
        let full = cmd("npx", &["--no-install", "vitest", "run"], &["a.test.ts"]);
        let split = |config: Option<(&str, &str)>, file: &str| {
            let dir = TempDir::new("learn-vitest");
            if let Some((name, text)) = config {
                std::fs::write(dir.join(name), text).unwrap();
            }
            let suite = Suite {
                runner: "vitest",
                whole: set(&[file]),
                ..Suite::default()
            };
            let ctx = ctx(dir.path(), &[]);
            let found = vec![file.to_string()];
            ctx.can_split(&suite)
                .then(|| ctx.rest(&suite, &full, found))
                .flatten()
        };
        let rest = split(None, "a.test.ts").unwrap();
        assert_eq!(rest.len(), 1);
        assert_eq!(
            rest[0].args.join(" "),
            "--no-install vitest run --exclude a.test.ts --passWithNoTests"
        );
        assert!(rest[0].tests.is_empty());
        for (config, file) in [
            (None, "[id].test.ts"),
            (
                Some(("vitest.config.ts", "test: { projects: [] }")),
                "a.test.ts",
            ),
            (
                Some(("vitest.workspace.ts", "export default []")),
                "a.test.ts",
            ),
            (Some(("vite.config.ts", "thresholds: {}")), "a.test.ts"),
            (Some(("package.json", "coverageThreshold")), "a.test.ts"),
        ] {
            assert_eq!(split(config, file), None, "{config:?} {file}");
        }
        let monorepo = split(Some(("package.json", "{\"workspaces\": []}")), "a.test.ts");
        assert!(monorepo.is_some());
        // Too many files for one command line.
        assert_eq!(split(None, &"x".repeat(MAX_ARG_BYTES)), None);
    }

    #[test]
    fn listings_of_the_runners() {
        let listing = "\u{1b}[32mtests/a.py::test_x[1::2]\u{1b}[0m\ntests/a.py::T::test_y\n\
            b.py::test_z\n\n3/4 tests collected (1 deselected) in 0.01s\n";
        assert_eq!(pytest_files(listing), ["b.py", "tests/a.py"]);
        assert!(pytest_files("tests/a.py: 3\n").is_empty());
        let listing = "a config's own output\n[\n  {\n    \"file\": \"/r/a.test.ts\"\n  }\n]\n";
        assert_eq!(vitest_files(listing).unwrap(), ["/r/a.test.ts"]);
        assert_eq!(vitest_files("[]\n").unwrap(), Vec::<String>::new());
        assert_eq!(vitest_files("a > test\n"), None);
        assert_eq!(vitest_files(""), None);
    }

    #[test]
    fn js_results_are_repo_paths() {
        let dir = TempDir::new("learn-js");
        std::fs::write(dir.join("a.test.js"), "").unwrap();
        let ctx = ctx(dir.path(), &[]);
        let results = dir.join("out.json");
        assert_eq!(ctx.js_results(&results), None);
        let report = json!({ "testResults": [
            { "name": ctx.canonical_root.join("a.test.js"), "status": "failed" },
            { "name": "/nowhere/b.test.js", "status": "failed" },
            { "name": ctx.canonical_root.join("a.test.js"), "status": "passed" },
        ]});
        std::fs::write(&results, report.to_string()).unwrap();
        let a = Some("a.test.js".to_string());
        assert_eq!(
            ctx.js_results(&results),
            Some(vec![(a.clone(), true), (None, true), (a, false)])
        );
        assert!(!results.exists());
    }
}
