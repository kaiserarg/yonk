//! The parallel-agents launch guide (`docs/guides/parallel-agents.md`) and its
//! script (`docs/guides/parallel-agents.sh`) stay true:
//!
//! - `parallel_agents_guide_script` runs the script against the built binary
//!   in a temp directory and checks the final merge is clean with Yonk and
//!   conflicted with plain git, by inspecting the repositories it leaves.
//! - `guide_commands_exist` checks every `yonk <command>` the guide or the
//!   script uses is a real subcommand, and every `--flag` given to it is
//!   accepted by that subcommand.

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const GUIDE: &str = "docs/guides/parallel-agents.md";
const SCRIPT: &str = "docs/guides/parallel-agents.sh";
const AGENTS: [&str; 4] = ["tax", "discount", "shipping", "total"];

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    let path = repo_root().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

/// Removes the temp directory even when an assertion fails.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Keep the user's and system git config, and any outer repository, out of
/// the commands the test runs.
fn isolate(cmd: &mut Command, home: &Path) {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", home)
        .env("GIT_CONFIG_GLOBAL", home.join(".no-global-config"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("YONK_AGENT_ID")
        .env_remove("YONK_AGENT");
}

fn git(dir: &Path, home: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir).args(args);
    isolate(&mut cmd, home);
    cmd.output().expect("git runs")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[cfg(unix)]
#[test]
fn parallel_agents_guide_script() {
    let tmp = std::env::temp_dir().join(format!("yonk-guide-pa-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let tmp = TempDir(tmp);
    let home = tmp.0.join("home");
    let work = tmp.0.join("work");
    std::fs::create_dir_all(&home).unwrap();

    // The script runs `yonk` from PATH, and so does the merge driver that
    // `yonk setup` registers; put the freshly built binary first.
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_yonk"));
    let bin_dir = bin.parent().unwrap();
    let path = std::env::join_paths(std::iter::once(bin_dir.to_path_buf()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();

    let mut cmd = Command::new("bash");
    cmd.arg(repo_root().join(SCRIPT))
        .arg(&work)
        .current_dir(&tmp.0)
        .env("PATH", path)
        .env_remove("YONK");
    isolate(&mut cmd, &home);
    let out = cmd.output().expect("bash runs");
    let text = stdout(&out);
    assert!(
        out.status.success(),
        "script failed:\n{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        text.lines().last(),
        Some("RESULT yonk=clean plain-git=conflict"),
        "unexpected verdict:\n{text}"
    );

    // Yonk: main merged every agent branch, has no unmerged paths, and keeps
    // every agent's function.
    let app = work.join("app");
    let status = git(&app, &home, &["status", "--porcelain"]);
    assert!(status.status.success());
    assert_eq!(stdout(&status), "", "yonk repo is not clean");
    for a in AGENTS {
        let anc = git(
            &app,
            &home,
            &["merge-base", "--is-ancestor", &format!("agent/{a}"), "main"],
        );
        assert!(anc.status.success(), "agent/{a} was not merged into main");
    }
    let cart = std::fs::read_to_string(app.join("src/cart.ts")).unwrap();
    assert!(
        !cart.contains("<<<<<<<"),
        "conflict markers on main:\n{cart}"
    );
    for f in ["subtotal", "tax", "discount", "shipping", "total"] {
        assert_eq!(
            cart.matches(&format!("export function {f}(")).count(),
            1,
            "function {f} should appear once on main:\n{cart}"
        );
    }

    // Plain git: in the clone without the yonk driver, the same merges
    // conflict. Check it independently of what the script printed.
    let plain = work.join("plain");
    assert!(
        git(&plain, &home, &["config", "--get", "merge.yonk.driver"])
            .stdout
            .is_empty(),
        "the plain clone must not have the yonk driver"
    );
    let first = git(
        &plain,
        &home,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "merge",
            "--no-edit",
            "origin/agent/tax",
        ],
    );
    assert!(first.status.success(), "first plain merge should be clean");
    let second = git(
        &plain,
        &home,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "merge",
            "--no-edit",
            "origin/agent/discount",
        ],
    );
    assert!(
        !second.status.success(),
        "plain git merged without conflict"
    );
    let unmerged = git(&plain, &home, &["diff", "--name-only", "--diff-filter=U"]);
    assert_eq!(stdout(&unmerged).trim(), "src/cart.ts");
    assert!(
        text.contains("plain git: 3 of 4 merges conflicted"),
        "{text}"
    );
    assert!(
        text.contains("yonk:      0 of 4 merges conflicted"),
        "{text}"
    );
}

/// Subcommands listed by `yonk --help`, minus clap's `help`.
fn help_commands() -> BTreeSet<String> {
    let help = stdout(&yonk_help(""));
    help.lines()
        .skip_while(|l| l.trim() != "Commands:")
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|c| *c != "help")
        .map(str::to_string)
        .collect()
}

fn yonk_help(sub: &str) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
    if !sub.is_empty() {
        cmd.arg(sub);
    }
    let out = cmd.arg("--help").output().expect("run yonk --help");
    assert!(out.status.success(), "`yonk {sub} --help` failed");
    out
}

/// Long flags (`--name`) a `--help` text lists.
fn help_flags(sub: &str, cache: &mut BTreeMap<String, BTreeSet<String>>) -> BTreeSet<String> {
    cache
        .entry(sub.to_string())
        .or_insert_with(|| {
            stdout(&yonk_help(sub))
                .split_whitespace()
                .filter_map(flag_of)
                .collect()
        })
        .clone()
}

/// `--ttl`, `--agent=x`, `--json)` -> the bare flag; `--` or anything else -> None.
fn flag_of(word: &str) -> Option<String> {
    let rest = word.strip_prefix("--")?;
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    name.starts_with(|c: char| c.is_ascii_lowercase())
        .then(|| format!("--{name}"))
}

/// Code in a markdown file: each line of a fenced block and each inline span.
fn markdown_code(text: &str) -> Vec<&str> {
    let mut spans = Vec::new();
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        } else if in_fence {
            spans.push(line);
        } else {
            spans.extend(line.split('`').skip(1).step_by(2));
        }
    }
    spans
}

/// One `yonk` invocation found in code: the subcommand ("" for a top-level
/// flag such as `yonk --version`) and the long flags passed to it.
#[derive(Debug)]
struct Invocation {
    sub: String,
    flags: Vec<String>,
    line: String,
}

/// Finds `yonk <sub> [--flags]` in a line of code. The script calls the
/// binary as `"$YONK"`, which counts as `yonk`. Flags end at a shell operator,
/// or the next `yonk`; a shell comment ends the line.
fn invocations(span: &str, out: &mut Vec<Invocation>) {
    // Shell comments are prose, not commands.
    let words: Vec<&str> = span
        .split_whitespace()
        .take_while(|w| !w.starts_with('#'))
        .collect();
    let is_yonk = |w: &str| w == "yonk" || w == "\"$YONK\"";
    let mut i = 0;
    while i < words.len() {
        if !is_yonk(words[i]) {
            i += 1;
            continue;
        }
        let mut inv = Invocation {
            sub: String::new(),
            flags: Vec::new(),
            line: span.trim().to_string(),
        };
        let mut j = i + 1;
        match words.get(j) {
            Some(w) if w.starts_with(|c: char| c.is_ascii_lowercase()) => {
                inv.sub = w
                    .trim_end_matches(|c: char| !c.is_ascii_alphanumeric())
                    .to_string();
                j += 1;
            }
            Some(w) if flag_of(w).is_some() => {}
            // `cargo install yonk`, `yonk -- ...` from another tool's command line.
            _ => {
                i += 1;
                continue;
            }
        }
        while let Some(w) = words.get(j) {
            if is_yonk(w) || ["|", "||", "&&", ";", ">", "2>&1"].contains(w) || w.starts_with('>') {
                break;
            }
            if let Some(f) = flag_of(w) {
                inv.flags.push(f);
            }
            j += 1;
        }
        out.push(inv);
        i = j;
    }
}

#[test]
fn guide_commands_exist() {
    let cli = help_commands();
    assert!(cli.contains("setup") && cli.contains("claim"), "{cli:?}");

    let guide = read(GUIDE);
    let script = read(SCRIPT);
    let mut found = Vec::new();
    for span in markdown_code(&guide) {
        invocations(span, &mut found);
    }
    for line in script.lines() {
        let code = line.trim_start();
        if !code.starts_with('#') {
            invocations(code, &mut found);
        }
    }

    // The guide walks through setup, claims, the claim board and radar.
    let used: BTreeSet<&str> = found.iter().map(|i| i.sub.as_str()).collect();
    for c in ["setup", "init", "claim", "who", "radar"] {
        assert!(used.contains(c), "the guide no longer shows `yonk {c}`");
    }

    let mut cache = BTreeMap::new();
    let mut errors = Vec::new();
    for inv in &found {
        if !inv.sub.is_empty() && !cli.contains(&inv.sub) {
            errors.push(format!(
                "unknown command `yonk {}` in: {}",
                inv.sub, inv.line
            ));
            continue;
        }
        let accepted = help_flags(&inv.sub, &mut cache);
        for f in &inv.flags {
            // clap adds --version at the top level only, and --help everywhere.
            let builtin = f == "--help" || (inv.sub.is_empty() && f == "--version");
            if !builtin && !accepted.contains(f) {
                errors.push(format!(
                    "`yonk {}` has no flag {f}, in: {}",
                    inv.sub, inv.line
                ));
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn invocation_parser_reads_commands_and_flags() {
    let mut found = Vec::new();
    invocations(
        "yonk init --agent --dry-run   # and yonk who --json | cargo install yonk",
        &mut found,
    );
    invocations("codex mcp add yonk -- yonk mcp", &mut found);
    invocations(
        "(cd x && \"$YONK\" claim --release) && yonk --version",
        &mut found,
    );
    let got: Vec<(String, Vec<String>)> = found.into_iter().map(|i| (i.sub, i.flags)).collect();
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(
        got,
        vec![
            ("init".into(), s(&["--agent", "--dry-run"])),
            ("mcp".into(), s(&[])),
            ("claim".into(), s(&["--release"])),
            ("".into(), s(&["--version"])),
        ]
    );
}
