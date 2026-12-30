//! `yonk ci init --workflow`: write a GitHub Actions workflow that runs
//! `yonk ci run` on every pull request (bead yonk-mub.6).
//!
//! The toolchains and installs come from the commands `yonk verify` would run
//! for the whole suite, so CI prepares exactly what the `verify` step needs.
//! Everything taken from the repository (directories, the main branch) enters
//! the YAML through [`quote`], and pull request fields reach the shell only
//! through `env:`.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::Path;
use std::process::ExitCode;

use anyhow::{bail, Context as _, Result};
use yonk_core::ci::config::CONFIG_PATH;
use yonk_core::ci::{Config, StepKind};
use yonk_core::verify::TestMap;

use crate::ci_cmd::TEMPLATE;
use crate::verify_cmd::{commands, Mode, Plan, RunCmd};

/// The workflow file, relative to the repository root.
const WORKFLOW_PATH: &str = ".github/workflows/yonk-ci.yml";

/// Lockfiles and the install they call for, in order of preference.
const LOCKFILES: [(&str, &str); 4] = [
    ("package-lock.json", "npm ci"),
    ("npm-shrinkwrap.json", "npm ci"),
    (
        "pnpm-lock.yaml",
        "corepack enable && pnpm install --frozen-lockfile",
    ),
    (
        "yarn.lock",
        "corepack enable && yarn install --frozen-lockfile",
    ),
];

/// Writes the workflow, and the pipeline config if there is none. `force`
/// replaces only the workflow. `dry_run` prints it and writes nothing.
pub(crate) fn run(root: &Path, force: bool, dry_run: bool) -> Result<ExitCode> {
    let config_path = root.join(CONFIG_PATH);
    let has_config = exists(&config_path)?;
    let config = if has_config {
        Config::load(root).with_context(|| format!("reading {}", config_path.display()))?
    } else {
        Config::parse(TEMPLATE).context("parsing the built-in pipeline")?
    };
    let cmds = test_commands(root)?;
    let workflow = render(root, &config, &cmds)?;

    if dry_run {
        print!("{workflow}");
        if !has_config {
            eprintln!("yonk ci init: would also write {CONFIG_PATH}");
        }
        notes(&config, &cmds);
        return Ok(ExitCode::SUCCESS);
    }

    let path = root.join(WORKFLOW_PATH);
    write_workflow(&path, &workflow, force)?;
    println!("wrote {}", path.display());
    if !has_config {
        create(&config_path, TEMPLATE)?;
        println!("wrote {}", config_path.display());
    }
    notes(&config, &cmds);
    Ok(ExitCode::SUCCESS)
}

/// Writes a workflow file. Replaces one only with `force`, and never anything
/// but a regular file, so never through a symlink.
pub(crate) fn write_workflow(path: &Path, text: &str, force: bool) -> Result<()> {
    if !exists(path)? {
        return create(path, text);
    }
    if !fs::symlink_metadata(path)
        .with_context(|| format!("reading {}", path.display()))?
        .is_file()
    {
        bail!("{} is not a regular file; remove it first", path.display());
    }
    if !force {
        bail!("{} exists (pass --force to overwrite it)", path.display());
    }
    fs::write(path, text).with_context(|| format!("writing {}", path.display()))
}

/// Whether anything is at `path`, a dangling symlink included.
fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Writes a new file; never replaces one or follows a symlink.
fn create(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .with_context(|| format!("writing {}", path.display()))
}

/// What `yonk verify` runs for the whole suite. The map is built without its
/// cache: a dry run must not write one.
pub(crate) fn test_commands(root: &Path) -> Result<Vec<RunCmd>> {
    let tests = TestMap::build(root, None)
        .context("looking for tests")?
        .tests();
    let plan = Plan {
        base: String::new(),
        mode: Mode::Full,
        reason: None,
        changed: Vec::new(),
        unmapped: Vec::new(),
        total_tests: tests.len(),
        tests,
    };
    Ok(commands(root, &plan))
}

/// What the workflow can't do for this repository, on stderr.
fn notes(config: &Config, cmds: &[RunCmd]) {
    if cmds.is_empty() {
        eprintln!(
            "yonk ci init: note: no tests found, so the workflow installs no toolchain; \
             rerun with --workflow --force once there are some"
        );
    }
    if config.steps.iter().any(|s| s.kind == StepKind::Queue) {
        eprintln!(
            "yonk ci init: note: {CONFIG_PATH} has a queue step, but the workflow's token is \
             read-only, so it can't land changes"
        );
    }
    if let Some(remote) = config.remote.as_deref().filter(|r| *r != "origin") {
        eprintln!(
            "yonk ci init: note: {CONFIG_PATH} reads main from the remote {remote:?}, but a CI \
             checkout only has `origin`"
        );
    }
}

/// `s` as a double-quoted YAML scalar on one line. An error if `s` holds
/// `${{`, which GitHub would expand even inside quotes.
pub(crate) fn quote(s: &str) -> Result<String> {
    if s.contains("${{") {
        bail!("{s:?} contains `${{{{`, which GitHub Actions would expand; rename it");
    }
    let mut out = String::new();
    for c in serde_json::to_string(s)?.chars() {
        // JSON leaves these bare; YAML forbids them or reads a line break.
        if c.is_control()
            || matches!(
                c,
                '\u{2028}' | '\u{2029}' | '\u{feff}' | '\u{fffe}' | '\u{ffff}'
            )
        {
            write!(out, "\\u{:04x}", u32::from(c))?;
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

fn render(root: &Path, config: &Config, cmds: &[RunCmd]) -> Result<String> {
    let mut found = String::new();
    for cmd in cmds {
        let line = format!("{} {}", cmd.program, cmd.args.join(" "));
        write!(found, "#   {}", quote(line.trim_end())?)?;
        if !cmd.dir.is_empty() {
            write!(found, " in {}", quote(&cmd.dir)?)?;
        }
        found.push('\n');
    }
    if found.is_empty() {
        found.push_str("#   none\n");
    }
    let main = quote(&config.main)?;
    let toolchains = toolchain_steps(root, cmds)?.concat();
    Ok(format!(
        r#"# Runs the pipeline of {CONFIG_PATH} on every pull request.
# Written by `yonk ci init --workflow`; add --force to write it again.
#
# Test commands found in this repository:
{found}
name: yonk ci

on: pull_request

permissions:
  contents: read

jobs:
  yonk-ci:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
          ref: ${{{{ github.event.pull_request.head.sha }}}}
      # `yonk ci run` compares with a local main branch and tests in place only
      # when the checkout is clean, so installed files must be ignored.
      - name: Prepare the repository
        env:
          BASE_REF: ${{{{ github.base_ref }}}}
          YONK_MAIN: {main}
        run: |
          git fetch --no-tags origin "+refs/heads/$BASE_REF:refs/heads/$YONK_MAIN"
          mkdir -p .git/info
          printf '%s\n' 'node_modules/' '*.egg-info/' >> .git/info/exclude
{toolchains}      - uses: kaiserarg/yonk/setup-action@main
      - name: Run the pipeline
        env:
          HEAD_REF: ${{{{ github.head_ref }}}}
        run: yonk ci run --branch="$HEAD_REF"
"#
    ))
}

/// The steps that install what `cmds` need, each once.
pub(crate) fn toolchain_steps(root: &Path, cmds: &[RunCmd]) -> Result<Vec<String>> {
    let mut steps: Vec<String> = Vec::new();
    let mut add = |step: String| {
        if !steps.contains(&step) {
            steps.push(step);
        }
    };
    let mut go = false;
    for cmd in cmds {
        match cmd.program.as_str() {
            "npx" => {
                add(uses("actions/setup-node@v4", &[("node-version", "22")]));
                let (dir, install) = js_install(root, &cmd.dir);
                add(install_step("JavaScript", dir, install)?);
            }
            "pytest" => {
                add(uses(
                    "actions/setup-python@v5",
                    &[("python-version", "\"3.x\"")],
                ));
                let install = python_install(&root.join(&cmd.dir))?;
                add(install_step("Python", &cmd.dir, &install)?);
            }
            // One Go is enough: it fetches a newer one a module asks for.
            "go" if !go => {
                go = true;
                let module = join(&cmd.dir, "go.mod");
                add(if root.join(&module).is_file() {
                    uses(
                        "actions/setup-go@v5",
                        &[("go-version-file", &quote(&module)?)],
                    )
                } else {
                    uses("actions/setup-go@v5", &[("go-version", "stable")])
                });
            }
            // A Gradle wrapper may be a parent's: `../gradlew`.
            p if matches!(p, "mvn" | "gradle") || p.ends_with("/gradlew") => add(uses(
                "actions/setup-java@v4",
                &[("distribution", "temurin"), ("java-version", "\"21\"")],
            )),
            // cargo is on the runner.
            _ => {}
        }
    }
    Ok(steps)
}

fn uses(action: &str, with: &[(&str, &str)]) -> String {
    let mut s = format!("      - uses: {action}\n        with:\n");
    for (key, value) in with {
        s.push_str(&format!("          {key}: {value}\n"));
    }
    s
}

/// `run` is one of this module's own commands; the directory, which comes
/// from the repository, never enters it.
fn install_step(what: &str, dir: &str, run: &str) -> Result<String> {
    let mut s = format!("      - name: Install {what} dependencies\n");
    if !dir.is_empty() {
        writeln!(s, "        working-directory: {}", quote(dir)?)?;
    }
    writeln!(s, "        run: {run}")?;
    Ok(s)
}

/// Where to install the packages of `dir`, and how: the nearest lockfile at
/// or above it, which for a workspace is at its root.
pub(crate) fn js_install<'a>(root: &Path, dir: &'a str) -> (&'a str, &'static str) {
    let mut at = dir;
    loop {
        for (file, install) in LOCKFILES {
            if root.join(at).join(file).is_file() {
                return (at, install);
            }
        }
        if at.is_empty() {
            return (dir, "npm install --no-package-lock");
        }
        at = at.rfind('/').map_or("", |i| &at[..i]);
    }
}

pub(crate) fn python_install(dir: &Path) -> Result<String> {
    let mut install = String::from("pip install pytest");
    if dir.join("requirements.txt").is_file() {
        install.push_str(" -r requirements.txt");
    }
    let pyproject = dir.join("pyproject.toml");
    // A pyproject.toml of tool settings alone is not installable.
    let installable = dir.join("setup.py").is_file()
        || (pyproject.is_file()
            && fs::read_to_string(&pyproject)
                .with_context(|| format!("reading {}", pyproject.display()))?
                .lines()
                .any(is_package_table));
    if installable {
        install.push_str(" -e .");
    }
    Ok(install)
}

/// Whether a TOML line opens `[project]` or `[build-system]`.
fn is_package_table(line: &str) -> bool {
    line.trim()
        .strip_prefix('[')
        .and_then(|l| l.split_once(']'))
        .is_some_and(|(name, _)| matches!(name.trim(), "project" | "build-system"))
}

fn join(dir: &str, file: &str) -> String {
    if dir.is_empty() {
        file.to_string()
    } else {
        format!("{dir}/{file}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_keeps_any_name_on_one_line_and_refuses_expressions() {
        for (raw, want) in [
            ("main", r#""main""#),
            ("a # b: c", r#""a # b: c""#),
            ("a\"b\\c", r#""a\"b\\c""#),
            ("a\nb", r#""a\nb""#),
            ("a\u{85}b\u{2028}c\u{7f}", r#""a\u0085b\u2028c\u007f""#),
            ("a\u{fffe}b\u{ffff}", r#""a\ufffeb\uffff""#),
            ("$HOME {{ x }}", r#""$HOME {{ x }}""#),
        ] {
            assert_eq!(quote(raw).unwrap(), want, "{raw:?}");
        }
        let err = quote("x${{ github.token }}").unwrap_err().to_string();
        assert!(err.contains("`${{`"), "{err}");
    }

    #[test]
    fn package_tables_are_told_from_tool_settings() {
        for (line, want) in [
            ("[project]", true),
            ("[ build-system ]  # pep 517", true),
            ("[project.scripts]", false),
            ("[tool.pytest.ini_options]", false),
            ("# [project]", false),
            ("name = \"[project]\"", false),
        ] {
            assert_eq!(is_package_table(line), want, "{line}");
        }
    }
}

/// Property tests: whatever the repository's directories and main branch are
/// called, the workflow says exactly what [`expected`] builds from a model of
/// the repository. Unix only: Windows can't create most of these names.
#[cfg(all(test, unix))]
mod property {
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        sample::{select, subsequence, Index},
        test_runner::{Config, RngSeed, TestCaseError, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};
    use yonk_core::ci::Config as Pipeline;
    use yonk_core::structured::{yaml, Structured};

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

    /// How often each interesting case came up, so no test passes vacuously.
    #[derive(Default)]
    struct Counts(RefCell<BTreeMap<String, usize>>);

    impl Counts {
        fn hit_if(&self, cond: bool, name: &str) {
            if cond {
                *self.0.borrow_mut().entry(name.to_string()).or_default() += 1;
            }
        }

        fn at_least(&self, floor: usize, names: &[&str]) {
            let counts = self.0.borrow();
            println!("{counts:?}");
            for name in names {
                let n = counts.get(*name).copied().unwrap_or(0);
                assert!(n >= floor, "{name}: {n} < {floor} in {counts:?}");
            }
        }
    }

    /// Runs `test` on [`config`]'s cases; a failure prints the shrunk input.
    fn check<S: Strategy>(strategy: S, test: impl Fn(S::Value) -> Result<(), TestCaseError>) {
        if let Err(e) = TestRunner::new(config()).run(&strategy, test) {
            panic!("{e}");
        }
    }

    // --- A strict reader of the YAML subset the workflow uses ---

    /// `Quoted` is always a string; `Plain` may be a bool, a null, ...
    #[derive(Debug, Clone, PartialEq)]
    enum Yaml {
        Plain(String),
        Quoted(String),
        Block(String),
        Seq(Vec<Yaml>),
        Map(Vec<(String, Yaml)>),
    }

    type Read<T> = std::result::Result<T, String>;

    /// Reads `text`, or says why it isn't in the subset. Anything doubtful is
    /// an error: a lenient reader would hide an injection.
    fn read(text: &str) -> Read<Yaml> {
        let bad = |c: &char| {
            (c.is_control() && *c != '\n')
                || matches!(
                    c,
                    '\u{2028}' | '\u{2029}' | '\u{feff}' | '\u{fffe}' | '\u{ffff}'
                )
        };
        if let Some(c) = text.chars().find(bad) {
            return Err(format!("raw {c:?}"));
        }
        let body = text.strip_suffix('\n').ok_or("no final newline")?;
        let mut reader = Reader {
            lines: body.split('\n').map(String::from).collect(),
            at: 0,
        };
        let doc = reader.node(0)?;
        match reader.peek() {
            Some(_) => Err(format!("line {}: left over", reader.at + 1)),
            None => Ok(doc),
        }
    }

    fn indent(line: &str) -> usize {
        line.len() - line.trim_start_matches(' ').len()
    }

    struct Reader {
        lines: Vec<String>,
        at: usize,
    }

    impl Reader {
        /// The next line that isn't blank or a comment, and its indentation.
        fn peek(&mut self) -> Option<(usize, String)> {
            while let Some(line) = self.lines.get(self.at) {
                let n = indent(line);
                if n < line.len() && !line[n..].starts_with('#') {
                    return Some((n, line[n..].to_string()));
                }
                self.at += 1;
            }
            None
        }

        fn fail<T>(&self, why: &str) -> Read<T> {
            Err(format!("line {}: {why}", self.at + 1))
        }

        /// The sequence or mapping whose entries start at column `n`.
        fn node(&mut self, n: usize) -> Read<Yaml> {
            match self.peek() {
                Some((_, s)) if s.starts_with("- ") => self.seq(n),
                _ => self.map(n),
            }
        }

        fn seq(&mut self, n: usize) -> Read<Yaml> {
            let mut items = Vec::new();
            while let Some((at, s)) = self.peek() {
                if at < n {
                    break;
                }
                if at > n || !s.starts_with("- ") {
                    return self.fail("not an item of this sequence");
                }
                // The item is a mapping that starts after the dash.
                self.lines[self.at].replace_range(n..=n, " ");
                items.push(self.map(n + 2)?);
            }
            Ok(Yaml::Seq(items))
        }

        fn map(&mut self, n: usize) -> Read<Yaml> {
            let mut entries: Vec<(String, Yaml)> = Vec::new();
            while let Some((at, s)) = self.peek() {
                if at < n {
                    break;
                }
                if at > n {
                    return self.fail("unexpected indentation");
                }
                let Some((key, value)) = s.split_once(':') else {
                    return self.fail("no key");
                };
                let word = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
                if key.is_empty() || key.starts_with('-') || !key.chars().all(word) {
                    return self.fail("not a plain key");
                }
                if entries.iter().any(|(k, _)| k == key) {
                    return self.fail("duplicate key");
                }
                self.at += 1;
                let value = match value.strip_prefix(' ') {
                    Some("|") => self.block(n)?,
                    Some(v) => match scalar(v) {
                        Ok(v) => v,
                        Err(why) => return self.fail(&why),
                    },
                    None if value.is_empty() => match self.peek() {
                        Some((deeper, _)) if deeper > n => self.node(deeper)?,
                        _ => return self.fail("no value"),
                    },
                    None => return self.fail("no space after the key"),
                };
                entries.push((key.to_string(), value));
            }
            match entries.is_empty() {
                true => self.fail("empty mapping"),
                false => Ok(Yaml::Map(entries)),
            }
        }

        /// The lines of a `|` scalar whose key is at column `n`.
        fn block(&mut self, n: usize) -> Read<Yaml> {
            let m = self.lines.get(self.at).map_or(0, |l| indent(l));
            if m <= n {
                return self.fail("empty block scalar");
            }
            let mut text = String::new();
            while let Some(line) = self.lines.get(self.at) {
                let blank = indent(line) == line.len();
                if !blank && indent(line) < m {
                    break;
                }
                text.push_str(line.get(m..).unwrap_or(""));
                text.push('\n');
                self.at += 1;
            }
            Ok(Yaml::Block(format!("{}\n", text.trim_end_matches('\n'))))
        }
    }

    fn scalar(s: &str) -> Read<Yaml> {
        if s.starts_with('"') {
            return match unquote(s)? {
                (value, "") => Ok(Yaml::Quoted(value)),
                (_, rest) => Err(format!("{rest:?} after the closing quote")),
            };
        }
        if s.is_empty() || s.starts_with(|c| "-?:,[]{}#&*!|>'%@` ".contains(c)) {
            return Err("not a plain scalar".into());
        }
        if s.contains(": ") || s.contains(" #") || s.ends_with([':', ' ']) {
            return Err("a plain scalar YAML would split".into());
        }
        Ok(Yaml::Plain(s.to_string()))
    }

    /// Decodes the double-quoted scalar at the start of `s`; also returns what
    /// follows it.
    fn unquote(s: &str) -> Read<(String, &str)> {
        let mut rest = s.strip_prefix('"').ok_or("no opening quote")?.chars();
        let mut out = String::new();
        loop {
            match rest.next().ok_or("no closing quote")? {
                '"' => return Ok((out, rest.as_str())),
                '\\' => out.push(match rest.next().ok_or("cut escape")? {
                    c @ ('"' | '\\' | '/') => c,
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'u' => {
                        let hex = rest.as_str().get(..4).ok_or("cut escape")?;
                        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                            return Err(format!("bad escape \\u{hex}"));
                        }
                        rest = rest.as_str()[4..].chars();
                        let code = u32::from_str_radix(hex, 16).map_err(|e| e.to_string())?;
                        char::from_u32(code).ok_or("surrogate escape")?
                    }
                    c => return Err(format!("unknown escape \\{c}")),
                }),
                c => out.push(c),
            }
        }
    }

    // --- The model of a repository, and the workflow it calls for ---

    const WITH_PACKAGE: &str = "[tool.x]\ny = 1\n\n[project]\nname = \"p\"\n";
    const TOOLS_ONLY: &str = "# [project]\n[tool.x]\ny = \"[project]\"\n";
    const EXPRESSION: &str = "${{";

    /// Repo-relative path -> text.
    type Files = BTreeMap<String, String>;

    fn write_files(root: &Path, files: &Files) {
        for (path, text) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
        }
    }

    fn plain(s: &str) -> Yaml {
        Yaml::Plain(s.to_string())
    }

    fn quoted(s: &str) -> Yaml {
        Yaml::Quoted(s.to_string())
    }

    fn map<const N: usize>(entries: [(&str, Yaml); N]) -> Yaml {
        Yaml::Map(entries.map(|(k, v)| (k.to_string(), v)).into())
    }

    fn setup<const N: usize>(action: &str, with: [(&str, Yaml); N]) -> Yaml {
        map([("uses", plain(action)), ("with", map(with))])
    }

    /// Where `npx` in `dir` installs, and the lockfile it uses.
    fn js_lock(files: &Files, dir: &str) -> (String, Option<&'static str>) {
        let parts: Vec<&str> = dir.split('/').collect();
        for n in (0..=parts.len()).rev() {
            let at = parts[..n].join("/");
            for lock in [
                "package-lock.json",
                "npm-shrinkwrap.json",
                "pnpm-lock.yaml",
                "yarn.lock",
            ] {
                if files.contains_key(&join(&at, lock)) {
                    return (at, Some(lock));
                }
            }
        }
        (dir.to_string(), None)
    }

    /// The steps that install what `cmds` need. A second implementation, on
    /// the model alone: it never calls the code under test.
    fn expected_toolchains(files: &Files, cmds: &[RunCmd]) -> Vec<Yaml> {
        let mut steps = Vec::new();
        let mut seen = BTreeSet::new();
        for RunCmd { dir, program, .. } in cmds {
            let mut install = None;
            let (tool, step) = match program.as_str() {
                "npx" => {
                    let (at, lock) = js_lock(files, dir);
                    let run = match lock {
                        Some("pnpm-lock.yaml") => {
                            "corepack enable && pnpm install --frozen-lockfile"
                        }
                        Some("yarn.lock") => "corepack enable && yarn install --frozen-lockfile",
                        Some(_) => "npm ci",
                        None => "npm install --no-package-lock",
                    };
                    install = Some(("Install JavaScript dependencies", at, run.to_string()));
                    let with = [("node-version", plain("22"))];
                    ("node", setup("actions/setup-node@v4", with))
                }
                "pytest" => {
                    let has = |f: &str| files.get(&join(dir, f));
                    let mut run = "pip install pytest".to_string();
                    if has("requirements.txt").is_some() {
                        run += " -r requirements.txt";
                    }
                    if has("setup.py").is_some()
                        || has("pyproject.toml").is_some_and(|t| t == WITH_PACKAGE)
                    {
                        run += " -e .";
                    }
                    install = Some(("Install Python dependencies", dir.clone(), run));
                    let with = [("python-version", quoted("3.x"))];
                    ("python", setup("actions/setup-python@v5", with))
                }
                "go" => {
                    let module = join(dir, "go.mod");
                    let with = match files.contains_key(&module) {
                        true => [("go-version-file", quoted(&module))],
                        false => [("go-version", plain("stable"))],
                    };
                    ("go", setup("actions/setup-go@v5", with))
                }
                "mvn" | "gradle" | "./gradlew" | "../gradlew" => {
                    let with = [
                        ("distribution", plain("temurin")),
                        ("java-version", quoted("21")),
                    ];
                    ("java", setup("actions/setup-java@v4", with))
                }
                "cargo" => continue,
                other => panic!("no model of {other}"),
            };
            if seen.insert((tool, String::new(), String::new())) {
                steps.push(step);
            }
            if let Some((name, at, run)) = install {
                if seen.insert((name, at.clone(), run.clone())) {
                    steps.push(match at.as_str() {
                        "" => map([("name", plain(name)), ("run", plain(&run))]),
                        at => map([
                            ("name", plain(name)),
                            ("working-directory", quoted(at)),
                            ("run", plain(&run)),
                        ]),
                    });
                }
            }
        }
        steps
    }

    /// The whole workflow.
    fn expected(files: &Files, cmds: &[RunCmd], main: &str) -> Yaml {
        let mut steps = vec![
            setup(
                "actions/checkout@v4",
                [
                    ("fetch-depth", plain("0")),
                    ("ref", plain("${{ github.event.pull_request.head.sha }}")),
                ],
            ),
            map([
                ("name", plain("Prepare the repository")),
                (
                    "env",
                    map([
                        ("BASE_REF", plain("${{ github.base_ref }}")),
                        ("YONK_MAIN", quoted(main)),
                    ]),
                ),
                (
                    "run",
                    Yaml::Block(
                        [
                            r#"git fetch --no-tags origin "+refs/heads/$BASE_REF:refs/heads/$YONK_MAIN""#,
                            "mkdir -p .git/info",
                            r"printf '%s\n' 'node_modules/' '*.egg-info/' >> .git/info/exclude",
                            "",
                        ]
                        .join("\n"),
                    ),
                ),
            ]),
        ];
        steps.extend(expected_toolchains(files, cmds));
        steps.push(map([("uses", plain("kaiserarg/yonk/setup-action@main"))]));
        steps.push(map([
            ("name", plain("Run the pipeline")),
            ("env", map([("HEAD_REF", plain("${{ github.head_ref }}"))])),
            ("run", plain(r#"yonk ci run --branch="$HEAD_REF""#)),
        ]));
        let job = map([
            ("runs-on", plain("ubuntu-latest")),
            ("steps", Yaml::Seq(steps)),
        ]);
        map([
            ("name", plain("yonk ci")),
            ("on", plain("pull_request")),
            ("permissions", map([("contents", plain("read"))])),
            ("jobs", map([("yonk-ci", job)])),
        ])
    }

    /// The commands the header comment lists: (command, directory).
    fn header(text: &str) -> Read<Vec<(String, String)>> {
        let mut found = Vec::new();
        let list = text
            .split_once("# Test commands found in this repository:\n")
            .ok_or("no list")?
            .1;
        for line in list.lines().take_while(|l| !l.is_empty()) {
            let item = line.strip_prefix("#   ").ok_or("not a comment")?;
            if item == "none" {
                continue;
            }
            let (cmd, rest) = unquote(item)?;
            let dir = match rest {
                "" => String::new(),
                _ => match unquote(rest.strip_prefix(" in ").ok_or("no directory")?)? {
                    (dir, "") => dir,
                    (_, rest) => return Err(format!("{rest:?} after the directory")),
                },
            };
            found.push((cmd, dir));
        }
        Ok(found)
    }

    // --- Generators ---

    /// Odd names. All lowercase, so no two differ only by case (macOS).
    fn name() -> impl Strategy<Value = String> {
        let odd = select(vec![
            "\"",
            "'",
            "$",
            "{{",
            "}}",
            "#",
            " #",
            ": ",
            ":",
            "\n",
            "\r",
            "\t",
            "\\",
            "\\n",
            "- ",
            "-",
            "*",
            "&a",
            "!",
            "|",
            "%",
            ".",
            " ",
            "yes",
            "null",
            "~",
            "é",
            "日本",
            "😀",
            "\u{85}",
            "\u{7f}",
            "\u{2028}",
            "\u{feff}",
            "\u{fffe}",
            "\n      - run: x",
        ]);
        let fragment = prop_oneof![
            60 => odd,
            20 => select(vec!["app", "web", "lib", "x1"]),
            3 => select(vec![EXPRESSION, "${{ github.token }}"]),
        ];
        let whole = select(vec![
            "yes", "null", "~", "true", "no", "on", "1e3", "-", "*", "- a", "-a", "*a", "main",
        ]);
        prop_oneof![
            5 => prop::collection::vec(fragment, 1..=4).prop_map(|f| f.concat()),
            1 => whole.prop_map(String::from),
        ]
    }

    /// `s` as one path component that names no other directory.
    fn component(s: &str) -> String {
        match s.replace(['/', '\0'], "_") {
            s if matches!(s.as_str(), "" | "." | "..") => format!("d{s}"),
            s => s,
        }
    }

    /// What a package has, whichever tool runs its tests.
    #[derive(Debug, Clone)]
    struct Package {
        /// 0 to 2 of the repository's names.
        dir: String,
        program: &'static str,
        files: Vec<(&'static str, &'static str)>,
    }

    /// 0 to 5 packages on a few shared names, so that some hold others.
    fn packages(
        programs: &'static [&'static str],
        fix: fn(&str) -> String,
    ) -> impl Strategy<Value = Vec<Package>> {
        let locks = LOCKFILES.map(|(f, _)| (f, "")).to_vec();
        let python = vec![("requirements.txt", ""), ("setup.py", "")];
        let pyproject = select(vec![None, Some(WITH_PACKAGE), Some(TOOLS_ONLY)]);
        let package = (
            prop::collection::vec(any::<Index>(), 0..=2),
            select(programs),
            // Mostly one lockfile: with more, the last ones never win.
            prop_oneof![
                3 => subsequence(locks.clone(), 1),
                2 => Just(Vec::new()),
                1 => subsequence(locks, 2..=4),
            ],
            subsequence(python, 0..=2),
            pyproject,
            any::<bool>(),
        );
        (
            prop::collection::vec(name(), 1..=3),
            prop::collection::vec(package, 0..=5),
        )
            .prop_map(move |(names, packages)| {
                let names: Vec<String> = names.iter().map(|n| fix(n)).collect();
                packages
                    .into_iter()
                    .map(|(at, program, mut files, python, pyproject, go_mod)| {
                        let at: Vec<&str> = at.iter().map(|i| i.get(&names).as_str()).collect();
                        files.extend(python);
                        files.extend(pyproject.map(|text| ("pyproject.toml", text)));
                        if go_mod {
                            files.push(("go.mod", "module example.com/m\n\ngo 1.22\n"));
                        }
                        Package {
                            dir: at.join("/"),
                            program,
                            files,
                        }
                    })
                    .collect()
            })
    }

    fn files_of(packages: &[Package]) -> Files {
        packages
            .iter()
            .flat_map(|p| {
                let files = p.files.iter();
                files.map(|(f, text)| (join(&p.dir, f), text.to_string()))
            })
            .collect()
    }

    fn pipeline(main: &str) -> Pipeline {
        Pipeline {
            main: main.to_string(),
            remote: None,
            steps: Vec::new(),
        }
    }

    fn run_cmd(dir: &str, program: &str, args: &[&str]) -> RunCmd {
        RunCmd {
            dir: dir.to_string(),
            program: program.to_string(),
            args: args.iter().map(|a| a.to_string()).collect(),
            tests: Vec::new(),
            exact: false,
            funcs: Vec::new(),
            run_ids: Vec::new(),
        }
    }

    // --- The checks ---

    /// Renders the workflow for `cmds` in the repository `files` describes,
    /// already written to `root`, and checks all of it.
    fn check_workflow(
        root: &Path,
        files: &Files,
        cmds: &[RunCmd],
        main: &str,
        counts: &Counts,
    ) -> Result<(), TestCaseError> {
        let names: Vec<&str> = cmds
            .iter()
            .map(|c| c.dir.as_str())
            .chain([main])
            .filter(|n| !n.is_empty())
            .collect();
        let rendered = render(root, &pipeline(main), cmds);
        if names.iter().any(|n| n.contains(EXPRESSION)) {
            counts.hit_if(true, "refused");
            let err = rendered.expect_err("an expression in a name").to_string();
            prop_assert!(err.contains("`${{`"), "{}", err);
            return Ok(());
        }
        let text = rendered.map_err(|e| TestCaseError::fail(format!("{e:#}")))?;
        prop_assert_eq!(&render(root, &pipeline(main), cmds).unwrap(), &text);

        // The whole tree, so no name can add a key or a step.
        let tree = read(&text).map_err(|e| TestCaseError::fail(format!("{e}\n{text}")))?;
        prop_assert_eq!(&tree, &expected(files, cmds, main), "{}", text);
        let want: Vec<(String, String)> = cmds
            .iter()
            .map(|c| {
                let line = [vec![c.program.clone()], c.args.clone()].concat();
                (line.join(" "), c.dir.clone())
            })
            .collect();
        prop_assert_eq!(header(&text), Ok(want));
        // The head SHA, the base ref and the head ref.
        prop_assert_eq!(text.matches(EXPRESSION).count(), 3, "{}", text);

        // Each toolchain once, exactly when a command needs it.
        let runs = |programs: &[&str]| {
            let runs = cmds.iter().filter(|c| programs.contains(&&*c.program));
            runs.count()
        };
        let java = ["mvn", "gradle", "./gradlew", "../gradlew"];
        for (tool, n) in [
            ("node", runs(&["npx"])),
            ("python", runs(&["pytest"])),
            ("go", runs(&["go"])),
            ("java", runs(&java)),
        ] {
            let uses = format!("      - uses: actions/setup-{tool}@");
            prop_assert_eq!(text.matches(&uses).count(), n.min(1), "{}\n{}", tool, text);
            counts.hit_if(n > 0, tool);
            counts.hit_if(n > 1, "shared toolchain");
        }

        // The workspace's own YAML parser agrees that this is a workflow. Not
        // the comments: it takes the text of some for an alias (`: *x`).
        let bare: String = text
            .split_inclusive('\n')
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect();
        prop_assert_eq!(
            yaml::merge(&bare, &bare, &bare),
            Structured::Clean(bare.clone())
        );

        counts.hit_if(true, "rendered");
        counts.hit_if(runs(&["cargo"]) > 0, "cargo");
        counts.hit_if(text.contains("go-version-file: "), "go-version-file");
        for c in cmds.iter().filter(|c| c.program == "npx") {
            let (at, lock) = js_lock(files, &c.dir);
            counts.hit_if(true, lock.unwrap_or("no lockfile"));
            counts.hit_if(at != c.dir, "install in a parent");
        }
        let any = |f: fn(&str) -> bool| names.iter().any(|n| f(n));
        counts.hit_if(any(|n| n.contains('\n')), "newline");
        counts.hit_if(any(|n| n.contains('"')), "quote");
        counts.hit_if(any(|n| n.contains('\\')), "backslash");
        counts.hit_if(any(|n| n.contains('#')), "#");
        counts.hit_if(any(|n| n.contains(": ")), ": ");
        counts.hit_if(any(|n| n.starts_with(['-', '*'])), "leading - or *");
        counts.hit_if(any(|n| matches!(n, "yes" | "null" | "~")), "keyword");
        counts.hit_if(any(|n| n.contains(['é', '日'])), "non-ASCII letter");
        Ok(())
    }

    /// What both repository tests must reach.
    const REACHED: [&str; 20] = [
        "rendered",
        "refused",
        "node",
        "python",
        "go",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "no lockfile",
        "install in a parent",
        "go-version-file",
        "newline",
        "quote",
        "backslash",
        "#",
        ": ",
        "leading - or *",
        "keyword",
        "non-ASCII letter",
    ];

    #[test]
    fn workflow_reads_back_exactly() {
        const PROGRAMS: &[&str] = &[
            "npx",
            "npx",
            "npx",
            "pytest",
            "pytest",
            "go",
            "go",
            "mvn",
            "gradle",
            "./gradlew",
            "../gradlew",
            "cargo",
        ];
        let counts = Counts::default();
        check(
            (packages(PROGRAMS, component), name()),
            |(packages, main)| {
                let files = files_of(&packages);
                let root = TempDir::new("ci-init-prop");
                write_files(&root, &files);
                let cmds: Vec<RunCmd> = packages
                    .iter()
                    .map(|p| {
                        let args: &[&str] = match p.program {
                            "npx" => &["--no-install", "jest"],
                            "pytest" => &[],
                            "go" => &["test", "./..."],
                            _ => &["test"],
                        };
                        run_cmd(&p.dir, p.program, args)
                    })
                    .collect();
                check_workflow(&root, &files, &cmds, &main, &counts)
            },
        );
        counts.at_least(10, &REACHED);
        counts.at_least(10, &["java", "cargo", "shared toolchain"]);
    }

    /// The same with the commands `yonk verify` finds in real test files.
    #[test]
    fn real_repositories_read_back() {
        // The walk skips hidden directories.
        fn visible(s: &str) -> String {
            match component(s) {
                s if s.starts_with('.') => format!("d{s}"),
                s => s,
            }
        }
        let counts = Counts::default();
        let strategy = (
            packages(&["npx", "npx", "pytest", "go"], visible),
            name(),
            name().prop_map(|n| visible(&n)),
        );
        check(strategy, |(packages, main, file)| {
            let mut files = files_of(&packages);
            // The package directories each program must run in.
            let mut dirs: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
            for p in &packages {
                let mut add = |name: String, text: &str| {
                    files.insert(join(&p.dir, &name), text.to_string());
                };
                let mut dir = p.dir.as_str();
                match p.program {
                    "npx" => {
                        add(
                            "package.json".into(),
                            r#"{"devDependencies":{"jest":"29"}}"#,
                        );
                        add(format!("{file}.test.js"), "test('a', () => {});\n");
                    }
                    "go" => {
                        add("go.mod".into(), "module example.com/m\n\ngo 1.22\n");
                        add(
                            format!("{file}_test.go"),
                            "package m\n\nfunc TestA(t *testing.T) {}\n",
                        );
                    }
                    _ => {
                        add(format!("test_{file}.py"), "def test_a():\n    pass\n");
                        dir = ""; // pytest runs once, from the root
                    }
                }
                dirs.entry(p.program).or_default().insert(dir);
            }
            let root = TempDir::new("ci-init-prop");
            write_files(&root, &files);
            let cmds = test_commands(&root).unwrap();
            for program in ["npx", "pytest", "go"] {
                let got = cmds.iter().filter(|c| c.program == program);
                let got: BTreeSet<&str> = got.map(|c| c.dir.as_str()).collect();
                let want = dirs.remove(program).unwrap_or_default();
                prop_assert_eq!(got, want, "{}", program);
            }
            check_workflow(&root, &files, &cmds, &main, &counts)
        });
        counts.at_least(10, &REACHED);
        counts.at_least(10, &["shared toolchain"]);
    }

    #[test]
    fn quote_round_trips_or_refuses() {
        let counts = Counts::default();
        let expression = (any::<String>(), any::<String>())
            .prop_map(|(before, after)| format!("{before}{EXPRESSION}{after}"));
        let strategy = prop_oneof![4 => name(), 4 => any::<String>(), 1 => expression];
        check(strategy, |s| {
            let refused = s.contains(EXPRESSION);
            counts.hit_if(true, if refused { "refused" } else { "quoted" });
            match quote(&s) {
                Err(e) => prop_assert!(refused, "{}", e),
                Ok(q) => {
                    prop_assert!(!refused, "{}", q);
                    prop_assert!(!q.contains('\n'), "{}", q);
                    // Through the reader, which refuses what YAML does.
                    let want = map([("k", quoted(&s))]);
                    prop_assert_eq!(read(&format!("k: {q}\n")), Ok(want));
                }
            }
            Ok(())
        });
        counts.at_least(10, &["refused"]);
        counts.at_least(100, &["quoted"]);
    }

    #[test]
    fn garbage_never_panics() {
        let counts = Counts::default();
        let bytes = || {
            prop_oneof![
                prop::collection::vec(any::<u8>(), 0..60),
                (name(), name()).prop_map(|(a, b)| format!("{a}\n[project]{b}").into_bytes()),
            ]
        };
        let strategy = (
            (name(), name(), any::<Index>(), any::<Index>()),
            (bytes(), bytes(), bytes()),
            any::<Index>(),
        );
        check(strategy, |((dir, main, a, b), garbage, cut)| {
            // Cut after any character, inside `${{` or before a quote.
            let cut_name = |s: &str, at: Index| -> String {
                s.chars().take(at.index(s.chars().count() + 1)).collect()
            };
            let dir = component(&cut_name(&dir, a));
            let main = cut_name(&main, b);
            let root = TempDir::new("ci-init-prop");
            let package = root.join(&dir);
            fs::create_dir_all(&package).unwrap();
            for (file, text) in [
                ("pyproject.toml", &garbage.0),
                ("package.json", &garbage.1),
                ("go.mod", &garbage.2),
                ("a.test.js", &garbage.0),
                ("a_test.go", &garbage.1),
                ("test_a.py", &garbage.2),
            ] {
                fs::write(package.join(file), text).unwrap();
            }
            let mut cmds = test_commands(&root).unwrap_or_default();
            cmds.push(run_cmd(&dir, "pytest", &[]));
            let Ok(text) = render(&root, &pipeline(&main), &cmds) else {
                counts.hit_if(true, "refused");
                return Ok(());
            };
            counts.hit_if(true, "rendered");
            prop_assert!(read(&text).is_ok(), "{:?}\n{}", read(&text), text);
            // The reader is held to the same rule.
            let _ = read(&cut_name(&text, cut));
            let _ = header(&cut_name(&text, cut));
            Ok(())
        });
        counts.at_least(10, &["rendered", "refused"]);
    }

    /// The reader and the model would notice what the tests above look for.
    #[test]
    fn reader_rejects_injection() {
        let root = TempDir::new("ci-init-prop");
        let files = Files::from([("web/yarn.lock".to_string(), String::new())]);
        write_files(&root, &files);
        let cmds = [run_cmd("web", "npx", &["--no-install", "jest"])];
        let good = render(&root, &pipeline("main"), &cmds).unwrap();
        let want = expected(&files, &cmds, "main");
        assert_eq!(read(&good), Ok(want.clone()));
        let dir = "        working-directory: \"web\"\n";
        // (what, from, to, whether it is still YAML)
        for (what, from, to, parses) in [
            (
                "extra key",
                dir,
                "        shell: x\n        working-directory: \"web\"\n",
                true,
            ),
            (
                "extra step",
                dir,
                "        run: x\n      - working-directory: \"web\"\n",
                true,
            ),
            (
                "other value",
                "\"web\"\n        run",
                "\"wEb\"\n        run",
                true,
            ),
            ("bare value", "YONK_MAIN: \"main\"", "YONK_MAIN: main", true),
            (
                "bare keyword",
                "YONK_MAIN: \"main\"",
                "YONK_MAIN: null",
                true,
            ),
            ("unescaped quote", "\"main\"", "\"ma\"in\"", false),
            ("unclosed quote", "\"main\"", "\"main", false),
            ("unknown escape", "\"main\"", "\"ma\\qin\"", false),
            ("trailing comment", "\"main\"", "\"main\" # x", false),
            (
                "duplicate key",
                dir,
                "        run: x\n        working-directory: \"web\"\n",
                false,
            ),
            ("raw newline", "\"main\"", "\"ma\nin\"", false),
            ("raw line separator", "\"main\"", "\"ma\u{2028}in\"", false),
            ("raw next line", "\"main\"", "\"ma\u{85}in\"", false),
            ("raw noncharacter", "\"main\"", "\"ma\u{fffe}in\"", false),
            ("tab", dir, "\t\tworking-directory: \"web\"\n", false),
            ("alias", "\"main\"", "*main", false),
            ("nested value", "\"main\"", "a: b", false),
            (
                "indentation",
                dir,
                "         working-directory: \"web\"\n",
                false,
            ),
        ] {
            assert!(good.contains(from), "{what}");
            let got = read(&good.replace(from, to));
            assert_eq!(got.is_ok(), parses, "{what}: {got:?}");
            assert_ne!(got, Ok(want.clone()), "{what}");
        }
    }
}
