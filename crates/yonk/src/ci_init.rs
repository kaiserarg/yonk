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
    let replace = exists(&path)?;
    if replace {
        if !fs::symlink_metadata(&path)
            .with_context(|| format!("reading {}", path.display()))?
            .is_file()
        {
            bail!("{} is not a regular file; remove it first", path.display());
        }
        if !force {
            bail!("{} exists (pass --force to overwrite it)", path.display());
        }
        fs::write(&path, &workflow).with_context(|| format!("writing {}", path.display()))?;
    } else {
        create(&path, &workflow)?;
    }
    println!("wrote {}", path.display());
    if !has_config {
        create(&config_path, TEMPLATE)?;
        println!("wrote {}", config_path.display());
    }
    notes(&config, &cmds);
    Ok(ExitCode::SUCCESS)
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
fn test_commands(root: &Path) -> Result<Vec<RunCmd>> {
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
fn quote(s: &str) -> Result<String> {
    if s.contains("${{") {
        bail!("{s:?} contains `${{{{`, which GitHub Actions would expand; rename it");
    }
    let mut out = String::new();
    for c in serde_json::to_string(s)?.chars() {
        // JSON leaves these bare; YAML forbids them or reads a line break.
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}') {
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
{toolchains}      - uses: kaiserarg/yonk/setup-action@v0
      - name: Run the pipeline
        env:
          HEAD_REF: ${{{{ github.head_ref }}}}
        run: yonk ci run --branch="$HEAD_REF"
"#
    ))
}

/// The steps that install what `cmds` need, each once.
fn toolchain_steps(root: &Path, cmds: &[RunCmd]) -> Result<Vec<String>> {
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
            "mvn" | "gradle" | "./gradlew" => add(uses(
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
fn js_install<'a>(root: &Path, dir: &'a str) -> (&'a str, &'static str) {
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

fn python_install(dir: &Path) -> Result<String> {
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
