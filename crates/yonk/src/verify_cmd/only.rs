//! `yonk verify --only <FILE>`: run exactly the listed tests, with the runners
//! `yonk verify` uses. Nothing is selected and no base is read. The queue uses
//! it to run a batch's failing tests on one pull request.
//!
//! One test per line:
//!
//! - a test file, as `--list` prints it: `tests/test_a.py`, `src/a.test.ts`
//! - a pytest node id: `tests/test_a.py::TestC::test_b[x]`
//! - a Go package as `--list` prints it (`./pkg`, `module:./pkg`), or one of
//!   its tests: `./pkg#TestA`, `example.com/mod/pkg#TestA`
//! - a libtest name after its target: `cargo -p a --test it name`
//!
//! The lines are data: they never go through a shell, and one that a runner
//! could read as a flag or as a path out of the repository stops the run
//! before anything starts.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};

use anyhow::{bail, Context, Result};
use yonk_core::verify::flaky::FlakyPolicy;
use yonk_core::verify::{Framework, TestFile};

use super::{
    announce, commands, git, nearest, not_started, pytest_args, record_outcome, regex_quote,
    run_recorded, warn_flaky, worktree_fingerprint, FlakyLog, Mode, Plan, RunCmd,
};

/// Endings that make a line a file rather than a Go package directory.
const FILE_EXTS: &[&str] = &[
    "py", "js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts", "rs", "java", "go",
];

/// What one line names.
#[derive(Debug, PartialEq, Eq)]
enum Entry {
    /// A test file, or a Go package directory: the checkout tells which.
    Path(String),
    Pytest {
        file: String,
        id: String,
    },
    /// One test of a Go package: `package` is as written.
    Go {
        package: String,
        test: String,
    },
    Cargo {
        target: Vec<String>,
        test: String,
    },
}

/// A line's meaning, or why it must not be run.
fn parse_line(line: &str) -> Result<Entry> {
    if line.starts_with('-') {
        bail!("`{line}` starts with `-`: a runner would read it as a flag");
    }
    if line
        .chars()
        .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}' || c == '\u{fffd}')
    {
        bail!("{line:?} holds a character that no test name has");
    }
    if let Some(rest) = line.strip_prefix("cargo ") {
        return parse_cargo(rest).with_context(|| {
            format!("`{line}` is not `cargo [-p PACKAGE] --lib|--doc|--test NAME|... TEST`")
        });
    }
    if let Some((file, rest)) = line.split_once("::") {
        if file.ends_with(".py") {
            let file = relative(file)?;
            if file.contains('[') {
                bail!("pytest can't run one test of `{file}`: its path holds a `[`");
            }
            let id = format!("{file}::{rest}");
            return Ok(Entry::Pytest { file, id });
        }
    }
    if let Some((package, test)) = line.rsplit_once('#') {
        let go_name = ["Test", "Example", "Fuzz"]
            .iter()
            .any(|k| test.starts_with(k))
            && test.chars().all(|c| c.is_alphanumeric() || c == '_');
        if go_name {
            if package.starts_with('-') || package.contains(char::is_whitespace) {
                bail!("`{package}` is not a Go package");
            }
            return Ok(Entry::Go {
                package: package.to_string(),
                test: test.to_string(),
            });
        }
    }
    Ok(Entry::Path(line.to_string()))
}

fn parse_cargo(rest: &str) -> Result<Entry> {
    let mut target = Vec::new();
    let mut rest = rest;
    let mut word = || -> Result<String> {
        let (first, tail) = rest.split_once(' ').context("a part is missing")?;
        rest = tail;
        if first.is_empty() {
            bail!("a part is empty");
        }
        Ok(first.to_string())
    };
    let name = |w: String| -> Result<String> {
        if w.starts_with('-') {
            bail!("`{w}` is not a name");
        }
        Ok(w)
    };
    let mut flag = word()?;
    if flag == "-p" {
        target.extend([flag, name(word()?)?]);
        flag = word()?;
    }
    match flag.as_str() {
        "--lib" | "--doc" => target.push(flag),
        "--bin" | "--test" | "--example" | "--bench" => {
            target.extend([flag, name(word()?)?]);
        }
        _ => bail!("`{flag}` selects no target"),
    }
    if rest.is_empty() || rest.starts_with('-') {
        bail!("no test name");
    }
    Ok(Entry::Cargo {
        target,
        test: rest.to_string(),
    })
}

/// `path` without a leading `./`, if it stays inside the repository.
fn relative(path: &str) -> Result<String> {
    let path = path.strip_prefix("./").unwrap_or(path);
    let leaves = path.split(['/', '\\']).any(|part| part == "..");
    if leaves || Path::new(path).is_absolute() || path.starts_with(['/', '\\']) {
        bail!("`{path}` is a path outside the repository");
    }
    if path.starts_with('-') {
        bail!("`{path}` starts with `-`: a runner would read it as a flag");
    }
    Ok(path.to_string())
}

/// Whether `rel` is here, and refuses one that a link leads out of the
/// repository.
fn exists(root: &Path, rel: &str) -> Result<bool> {
    let Ok(full) = root.join(rel).canonicalize() else {
        return Ok(false);
    };
    let root = root.canonicalize().context("reading the repository root")?;
    if !full.starts_with(root) {
        bail!("`{rel}` leads outside the repository");
    }
    Ok(true)
}

/// Go packages of one module.
#[derive(Debug, Default)]
struct GoModule {
    whole: BTreeSet<String>,
    /// Package item (`./pkg`) to the tests asked of it.
    funcs: BTreeMap<String, BTreeSet<String>>,
}

/// Everything listed that this checkout has, by how it runs.
#[derive(Debug, Default)]
struct Wanted {
    /// Files of runners other than pytest and Go.
    files: Vec<TestFile>,
    pytest_files: BTreeSet<String>,
    pytest_ids: BTreeMap<String, BTreeSet<String>>,
    go: BTreeMap<String, GoModule>,
    cargo: BTreeMap<Vec<String>, BTreeSet<String>>,
    /// The lines kept, and those left out with the reason.
    kept: Vec<String>,
    left_out: Vec<(String, &'static str)>,
}

impl Wanted {
    fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }
}

/// The repository's test files, read once and only if a line needs them.
type Tests = Option<Vec<TestFile>>;

/// The module dir and package item of a Go package written as `--list` does
/// (`./pkg`, `module:./pkg`) or as an import path.
fn go_package(root: &Path, written: &str) -> Result<(String, String)> {
    let local = |p: &str| p == "." || p.starts_with("./");
    let (module, package) = match written.split_once(':') {
        Some((module, package)) if local(package) => (relative(module)?, package.to_string()),
        _ if local(written) => (String::new(), written.to_string()),
        _ => return import_path(root, written),
    };
    relative(&package)?;
    Ok((module, package))
}

/// Find the `go.mod` whose module `import` belongs to, the longest first.
fn import_path(root: &Path, import: &str) -> Result<(String, String)> {
    let listed = git(
        root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )?;
    let mut best: Option<(usize, String, String)> = None;
    for path in listed.split('\0') {
        let dir = match path.strip_suffix("go.mod") {
            Some("") => "",
            Some(d) if d.ends_with('/') => d.trim_end_matches('/'),
            _ => continue,
        };
        let text = std::fs::read_to_string(root.join(path)).unwrap_or_default();
        let Some(name) = text
            .lines()
            .find_map(|l| l.trim().strip_prefix("module "))
            .map(|m| m.trim().trim_matches('"'))
        else {
            continue;
        };
        let item = match import.strip_prefix(name) {
            Some("") => ".".to_string(),
            Some(rest) if rest.starts_with('/') => format!(".{rest}"),
            _ => continue,
        };
        if !matches!(&best, Some((len, ..)) if *len >= name.len()) {
            best = Some((name.len(), dir.to_string(), item));
        }
    }
    let (_, module, item) =
        best.with_context(|| format!("no go.mod here has the package `{import}`"))?;
    relative(&item)?;
    Ok((module, item))
}

/// The directory of a package item, relative to the repository.
fn go_dir(module: &str, item: &str) -> String {
    let item = item
        .strip_prefix('.')
        .unwrap_or(item)
        .trim_start_matches('/');
    match (module, item) {
        ("", "") => ".".to_string(),
        ("", i) => i.to_string(),
        (m, "") => m.to_string(),
        (m, i) => format!("{m}/{i}"),
    }
}

fn sort_entry(
    root: &Path,
    line: &str,
    entry: Entry,
    tests: &mut Tests,
    wanted: &mut Wanted,
) -> Result<()> {
    let missing = |wanted: &mut Wanted, why| wanted.left_out.push((line.to_string(), why));
    match entry {
        Entry::Pytest { file, id } => {
            if !exists(root, &file)? {
                missing(wanted, "its file is not here");
                return Ok(());
            }
            wanted.pytest_ids.entry(file).or_default().insert(id);
        }
        Entry::Go { package, test } => {
            let (module, item) = go_package(root, &package)?;
            if !exists(root, &go_dir(&module, &item))? {
                missing(wanted, "its package is not here");
                return Ok(());
            }
            let go = wanted.go.entry(module).or_default();
            go.funcs.entry(item).or_default().insert(test);
        }
        Entry::Cargo { target, test } => {
            if !root.join("Cargo.toml").is_file() {
                bail!("no Cargo.toml at the repository root to run `{line}` with");
            }
            wanted.cargo.entry(target).or_default().insert(test);
        }
        Entry::Path(written) => {
            let is_package = written == "."
                || (written.starts_with("./")
                    && !Path::new(&written)
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| FILE_EXTS.contains(&e)))
                || written.contains(":./")
                || written.ends_with(":.");
            if is_package {
                let (module, item) = go_package(root, &written)?;
                let dir = go_dir(&module, &item);
                if !exists(root, &dir)? {
                    missing(wanted, "its package is not here");
                    return Ok(());
                }
                if !root.join(&dir).is_dir() {
                    bail!("no runner found for `{line}`");
                }
                wanted.go.entry(module).or_default().whole.insert(item);
            } else {
                let file = relative(&written)?;
                if !exists(root, &file)? {
                    missing(wanted, "its file is not here");
                    return Ok(());
                }
                if file.ends_with(".py") {
                    wanted.pytest_files.insert(file);
                } else if file.ends_with("_test.go") {
                    let dir = super::parent(&file);
                    let module = nearest(root, dir, "go.mod");
                    let rest = dir
                        .strip_prefix(module.as_str())
                        .unwrap_or(dir)
                        .trim_start_matches('/');
                    let item = match rest {
                        "" => ".".to_string(),
                        r => format!("./{r}"),
                    };
                    wanted.go.entry(module).or_default().whole.insert(item);
                } else {
                    if tests.is_none() {
                        let map = crate::daemon::test_map(root).with_context(|| {
                            format!("building the test map for {}", root.display())
                        })?;
                        *tests = Some(map.tests().to_vec());
                    }
                    let found: Vec<TestFile> = tests
                        .iter()
                        .flatten()
                        .filter(|t| t.path == file)
                        .cloned()
                        .collect();
                    if found.is_empty() {
                        bail!("no runner found for `{file}`");
                    }
                    wanted.files.extend(found);
                }
            }
        }
    }
    wanted.kept.push(line.to_string());
    Ok(())
}

/// A `go test` command; `funcs` limits it to those tests.
fn go_cmd(module: &str, items: &[String], funcs: Vec<String>) -> RunCmd {
    let ids = items
        .iter()
        .map(|item| match module {
            "" => item.clone(),
            m => format!("{m}:{item}"),
        })
        .collect();
    let mut args = vec!["test".to_string()];
    if !funcs.is_empty() {
        let names: Vec<String> = funcs.iter().map(|f| regex_quote(f)).collect();
        args.push("-run".into());
        args.push(format!("^({})$", names.join("|")));
    }
    args.extend(items.iter().cloned());
    RunCmd {
        dir: module.to_string(),
        program: "go".into(),
        args,
        tests: ids,
        exact: true,
        funcs,
        run_ids: Vec::new(),
    }
}

/// The commands for everything but pytest and named libtest tests.
fn plain_commands(root: &Path, wanted: &Wanted) -> Vec<RunCmd> {
    let total_tests = wanted.files.len();
    let plan = Plan {
        base: String::new(),
        mode: Mode::Selected,
        reason: None,
        changed: Vec::new(),
        unmapped: Vec::new(),
        tests: wanted
            .files
            .iter()
            .filter(|t| !matches!(t.framework, Framework::Pytest | Framework::GoTest))
            .cloned()
            .collect(),
        total_tests,
    };
    let mut cmds = commands(root, &plan);
    for (module, go) in &wanted.go {
        let whole: Vec<String> = go.whole.iter().cloned().collect();
        if !whole.is_empty() {
            cmds.push(go_cmd(module, &whole, Vec::new()));
        }
        // One command per package, so none runs another package's names.
        for (item, funcs) in &go.funcs {
            if !go.whole.contains(item) {
                let funcs = funcs.iter().cloned().collect();
                cmds.push(go_cmd(module, std::slice::from_ref(item), funcs));
            }
        }
    }
    cmds
}

/// Run `cmd`, passing its stderr through and keeping the end of it.
fn run_keeping_stderr(root: &Path, cmd: &RunCmd) -> Result<(ExitStatus, String)> {
    const KEPT: usize = 1 << 20;
    announce(cmd);
    let mut child = Command::new(&cmd.program)
        .args(&cmd.args)
        .current_dir(root.join(&cmd.dir))
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| not_started(&cmd.program, e))?;
    let mut kept = Vec::new();
    if let Some(mut pipe) = child.stderr.take() {
        let mut chunk = [0u8; 8192];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let _ = io::stderr().write_all(&chunk[..n]);
                    kept.extend_from_slice(&chunk[..n]);
                    if kept.len() > 2 * KEPT {
                        kept.drain(..kept.len() - KEPT);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    }
    let status = child
        .wait()
        .with_context(|| format!("waiting for {}", cmd.program))?;
    Ok((status, String::from_utf8_lossy(&kept).into_owned()))
}

fn pytest_cmd(args: Vec<String>, tests: Vec<String>, exact: bool) -> RunCmd {
    RunCmd {
        dir: String::new(),
        program: "pytest".into(),
        args,
        tests,
        exact,
        funcs: Vec::new(),
        run_ids: Vec::new(),
    }
}

/// The ids pytest said it can't find, relative to the repository. Its report
/// leaves out a parameter: `.../t.py::test_a` for `t.py::test_a[gone]`.
fn not_found(root: &Path, stderr: &str) -> Vec<String> {
    let roots: Vec<PathBuf> = [Some(root.to_path_buf()), root.canonicalize().ok()]
        .into_iter()
        .flatten()
        .collect();
    stderr
        .lines()
        .filter_map(|l| l.trim_end().strip_prefix("ERROR: not found: "))
        .filter_map(|full| {
            roots.iter().find_map(|r| {
                full.strip_prefix(r.to_str()?)
                    .map(|rest| rest.trim_start_matches(['/', '\\']).to_string())
            })
        })
        .collect()
}

/// The ids among `ids` that pytest's `reported` may stand for.
fn meant<'a>(ids: &'a BTreeSet<String>, reported: &str) -> Vec<&'a String> {
    ids.iter()
        .filter(|id| {
            id.strip_prefix(reported).is_some_and(|rest| {
                rest.is_empty() || rest.starts_with('[') || rest.starts_with("::")
            })
        })
        .collect()
}

/// A test no file has, asked for after each id of [`absent`].
const NO_TEST: &str = "::yonk_no_such_test_";

/// Which of `ids` pytest can't find, with one collection however many they are.
/// Its report names a test without its parameter but follows the order of the
/// arguments, so a missing test of its own after each id says whose a line is.
fn absent<'a>(root: &Path, ids: &BTreeSet<&'a String>) -> Result<Vec<&'a String>> {
    // `--keepduplicates`: else pytest drops an id another one covers.
    let mut args: Vec<String> = ["--collect-only", "-q", "--keepduplicates"]
        .map(String::from)
        .to_vec();
    for (n, id) in ids.iter().enumerate() {
        let file = id.split("::").next().unwrap_or(id);
        args.push((*id).clone());
        args.push(format!("{file}{NO_TEST}{n}"));
    }
    eprintln!(
        "yonk verify: asking pytest which of {} tests are here",
        ids.len()
    );
    let output = Command::new("pytest")
        .args(&args)
        .current_dir(root)
        .output()
        .map_err(|e| not_started("pytest", e))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut reports = stderr.lines().filter_map(|l| {
        l.strip_prefix("ERROR: not found: ")
            .or_else(|| l.strip_prefix("ERROR: found no collectors for "))
    });
    let mut gone = Vec::new();
    for (n, id) in ids.iter().enumerate() {
        let end = format!("{NO_TEST}{n}");
        let mut missing = false;
        loop {
            let Some(report) = reports.next() else {
                let _ = io::stderr().write_all(&output.stderr);
                bail!("pytest did not say which of the listed tests are here");
            };
            if report.trim_end().ends_with(&end) {
                break;
            }
            missing = true;
        }
        if missing {
            gone.push(*id);
        }
    }
    Ok(gone)
}

/// Run the ids; those pytest can't find are left out and the rest run again.
/// Returns whether all that ran passed, and the command that ran (`None`: no
/// id is left). pytest starts at most three times: a run, one collection for
/// what its report can't tell apart, and a run.
fn run_ids(root: &Path, mut ids: BTreeSet<String>) -> Result<(bool, Option<RunCmd>)> {
    while !ids.is_empty() {
        let listed: Vec<String> = ids.iter().cloned().collect();
        let cmd = pytest_cmd(listed.clone(), listed, true);
        let (status, stderr) = run_keeping_stderr(root, &cmd)?;
        match status.code() {
            // 5: nothing to run.
            Some(0 | 5) => return Ok((true, Some(cmd))),
            Some(4) => {}
            // 3 is pytest's own fault, not a test's.
            Some(3) => bail!("pytest had an internal error"),
            _ => return Ok((false, Some(cmd))),
        }
        // A file that does not import is a failure of the tests in it.
        if stderr.contains("ERROR: found no collectors for ") {
            return Ok((false, Some(cmd)));
        }
        let mut gone = BTreeSet::new();
        // Tests a report may stand for, asked about together.
        let mut unsure = BTreeSet::new();
        for reported in not_found(root, &stderr) {
            match meant(&ids, &reported).as_slice() {
                [one] => {
                    gone.insert((*one).clone());
                }
                several => unsure.extend(several.iter().copied()),
            }
        }
        if !unsure.is_empty() {
            gone.extend(absent(root, &unsure)?.into_iter().cloned());
        }
        if gone.is_empty() {
            bail!("pytest could not run the listed tests (exit code 4)");
        }
        for id in &gone {
            eprintln!("yonk verify: left out {id}: pytest finds no such test");
            ids.remove(id);
        }
    }
    Ok((true, None))
}

/// Run the libtest names of one target. A target or package this checkout
/// does not have is left out.
fn run_cargo(
    root: &Path,
    target: &[String],
    names: &BTreeSet<String>,
) -> Result<(bool, Option<RunCmd>)> {
    let mut args = vec!["test".to_string()];
    args.extend(target.iter().cloned());
    args.extend(["--".to_string(), "--exact".to_string()]);
    args.extend(names.iter().cloned());
    let line = target.join(" ");
    let cmd = RunCmd {
        dir: String::new(),
        program: "cargo".into(),
        args,
        tests: names.iter().map(|n| format!("cargo {line} {n}")).collect(),
        exact: true,
        funcs: Vec::new(),
        run_ids: Vec::new(),
    };
    let (status, stderr) = run_keeping_stderr(root, &cmd)?;
    if status.success() {
        return Ok((true, Some(cmd)));
    }
    let absent = stderr.lines().any(|l| {
        (l.starts_with("error: no ") && l.contains(" target named "))
            || l.starts_with("error: no library targets found")
            || (l.starts_with("error: package ID specification ")
                && l.contains("did not match any packages"))
    });
    if absent {
        eprintln!("yonk verify: left out the tests of `{line}`: that target is not here");
        return Ok((true, None));
    }
    Ok((false, Some(cmd)))
}

pub(super) fn run(list: &Path, dry_run: bool) -> Result<ExitCode> {
    let text = std::fs::read_to_string(list)
        .with_context(|| format!("reading the test list {}", list.display()))?;
    let cwd = std::env::current_dir().context("reading current directory")?;
    let root = PathBuf::from(git(&cwd, &["rev-parse", "--show-toplevel"])?.trim());
    let mut wanted = Wanted::default();
    let mut tests = None;
    let mut seen = BTreeSet::new();
    // Every line is checked before anything runs.
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        if seen.insert(line) {
            sort_entry(&root, line, parse_line(line)?, &mut tests, &mut wanted)?;
        }
    }
    for (line, why) in &wanted.left_out {
        eprintln!("yonk verify: left out {line}: {why}");
    }
    if wanted.is_empty() {
        eprintln!("yonk verify: none of the listed tests is here; ran nothing");
        return Ok(ExitCode::SUCCESS);
    }
    if dry_run {
        for line in &wanted.kept {
            println!("{line}");
        }
        eprintln!("ran nothing: list only");
        return Ok(ExitCode::SUCCESS);
    }

    let mut log = FlakyLog::load(&root);
    let flaky = log
        .history
        .flaky_among(&wanted.kept, &FlakyPolicy::default());
    warn_flaky(&flaky);
    // Taken before anything runs: the inputs the tests see.
    let fingerprint = worktree_fingerprint(&root);
    let fingerprint = fingerprint.as_deref();
    let mut passed = true;
    let mut ran = Vec::new();

    let files: Vec<String> = wanted.pytest_files.iter().cloned().collect();
    if !files.is_empty() {
        let exact = !files.iter().any(|f| f.contains('['));
        let cmd = pytest_cmd(pytest_args(&files), files, exact);
        let (status, _) = run_keeping_stderr(&root, &cmd)?;
        let ok = matches!(status.code(), Some(0 | 5));
        passed &= ok;
        ran.push((cmd, ok));
    }
    // A listed file already runs every test of it.
    let ids: BTreeSet<String> = wanted
        .pytest_ids
        .iter()
        .filter(|(file, _)| !wanted.pytest_files.contains(*file))
        .flat_map(|(_, ids)| ids.iter().cloned())
        .collect();
    let (ok, cmd) = run_ids(&root, ids)?;
    passed &= ok;
    ran.extend(cmd.map(|c| (c, ok)));
    for (target, names) in &wanted.cargo {
        let (ok, cmd) = run_cargo(&root, target, names)?;
        passed &= ok;
        ran.extend(cmd.map(|c| (c, ok)));
    }
    if let Some(fp) = fingerprint {
        for (cmd, ok) in &ran {
            record_outcome(&mut log.history, cmd, *ok, fp);
        }
    }
    // Saves the history, with what is recorded above.
    let cmds = plain_commands(&root, &wanted);
    passed &= run_recorded(&root, &cmds, &mut log, &flaky, fingerprint)?;
    if ran.is_empty() && cmds.is_empty() {
        eprintln!("yonk verify: none of the listed tests is here");
    }
    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_read_by_their_form() {
        let ok = |line: &str| parse_line(line).unwrap();
        assert_eq!(
            ok("./t/test_a.py::T::test_b[x - y]"),
            Entry::Pytest {
                file: "t/test_a.py".into(),
                id: "t/test_a.py::T::test_b[x - y]".into()
            }
        );
        assert_eq!(
            ok("example.com/m/p#TestA"),
            Entry::Go {
                package: "example.com/m/p".into(),
                test: "TestA".into()
            }
        );
        assert_eq!(
            ok("cargo -p a --test it t::u"),
            Entry::Cargo {
                target: ["-p", "a", "--test", "it"].map(String::from).to_vec(),
                test: "t::u".into()
            }
        );
        assert_eq!(
            ok("cargo --doc src/lib.rs - f (line 1)"),
            Entry::Cargo {
                target: vec!["--doc".into()],
                test: "src/lib.rs - f (line 1)".into()
            }
        );
        for path in ["src/a#b.test.ts", "./pkg", "mod:./pkg", "a b.test.js"] {
            assert_eq!(ok(path), Entry::Path(path.into()));
        }
        for bad in [
            "-x",
            "--co::a",
            "t.py::a\u{1b}",
            "../t.py::a",
            "a/[x]/t.py::a",
            "-exec=x#TestA",
            "cargo --config x=1 t",
            "cargo --lib --nocapture",
            "cargo --test -x t",
            "cargo --lib",
        ] {
            assert!(parse_line(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn pytest_reports_are_matched_to_the_ids() {
        let ids: BTreeSet<String> = ["t.py::a[1]", "t.py::a[2]", "t.py::ab", "t.py::C::m"]
            .map(String::from)
            .into();
        let names = |r| meant(&ids, r).into_iter().cloned().collect::<Vec<_>>();
        assert_eq!(names("t.py::a"), ["t.py::a[1]", "t.py::a[2]"]);
        assert_eq!(names("t.py::ab"), ["t.py::ab"]);
        assert_eq!(names("t.py::C"), ["t.py::C::m"]);
        let root = Path::new("/no/such/repo");
        let stderr = "ERROR: not found: /no/such/repo/t.py::a\n(no match in any of [<Module t.py>])\n\nERROR: not found: /elsewhere/t.py::b\n";
        assert_eq!(not_found(root, stderr), ["t.py::a"]);
    }
}
