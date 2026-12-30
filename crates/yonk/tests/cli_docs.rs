//! Generates `docs/CLI.md`, the command reference, from the built binary's
//! `--help` output, and fails when the committed file drifts from it.
//!
//! Regenerate after changing any command's help (or adding a command):
//!
//! ```text
//! UPDATE_CLI_DOCS=1 cargo test -p yonk --test cli_docs
//! ```
//!
//! Each command gets one section: its description, its usage and options
//! (verbatim from `--help`), and one example. Examples live in [`EXAMPLES`];
//! a command without one gets a `--help` example, so a new subcommand only
//! needs the regenerate command above, not an edit to this file.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

/// The command that rewrites `docs/CLI.md`. Every failure message prints it.
const REGENERATE: &str = "UPDATE_CLI_DOCS=1 cargo test -p yonk --test cli_docs";

/// One example per command, keyed by the command path after `yonk`.
const EXAMPLES: &[(&str, &str)] = &[
    ("setup", "yonk setup"),
    (
        "merge",
        "yonk merge --marker-size 7 base.ts ours.ts theirs.ts src/app.ts",
    ),
    ("bench", "yonk bench --limit 200"),
    ("bench compare", "yonk bench compare old.json new.json"),
    ("claim", "yonk claim src/auth.ts::login --ttl 30m"),
    ("who", "yonk who src/auth.ts"),
    ("mcp", "yonk mcp --repo ."),
    ("stats", "yonk stats --badge"),
    ("radar", "yonk radar src/auth.ts::login"),
    ("init", "yonk init --agent"),
    ("demo", "yonk demo --speed 2"),
    ("blame", "yonk blame src/auth.ts::login --limit 10"),
    ("log", "yonk log -n 10 --entities -- src/auth.ts::login"),
    (
        "check",
        "yonk check --base origin/main --head HEAD --format github",
    ),
    ("outline", "yonk outline src/auth.ts"),
    ("preview", "yonk preview feature-branch --into main"),
    ("show", "yonk show src/auth.ts::login --with-callers"),
    ("verify", "yonk verify --base origin/main --list"),
    ("status", "yonk status --json"),
    ("find", "yonk find 'get_*' src --limit 20"),
    (
        "refactor",
        "yonk refactor signature src/api.ts::load --add 0 'ctx: Ctx' 'ctx' --commit",
    ),
];

fn docs_path() -> PathBuf {
    test_support::manifest_dir().join("../../docs/CLI.md")
}

/// `yonk <path...> --help`, with trailing whitespace trimmed from each line.
fn help(path: &[String]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(path)
        .arg("--help")
        .env_remove("CLICOLOR_FORCE")
        .output()
        .expect("run yonk --help");
    assert!(
        out.status.success(),
        "`yonk {} --help` failed: {}",
        path.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// Subcommand names from a help text's `Commands:` section, minus `help`.
fn subcommands(help: &str) -> Vec<String> {
    help.lines()
        .skip_while(|l| l.trim() != "Commands:")
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        // Subcommand rows are indented by two spaces; wrapped descriptions by more.
        .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|c| *c != "help")
        .map(str::to_string)
        .collect()
}

/// Every command (nested ones included) with its help, depth first, in the
/// order `yonk --help` lists them. Index 0 is `yonk` itself (empty path).
fn collect_helps() -> Vec<(Vec<String>, String)> {
    fn walk(path: Vec<String>, out: &mut Vec<(Vec<String>, String)>) {
        let text = help(&path);
        let subs = subcommands(&text);
        out.push((path.clone(), text));
        for sub in subs {
            let mut child = path.clone();
            child.push(sub);
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(Vec::new(), &mut out);
    out
}

/// Helps collected once per test binary run.
fn helps() -> &'static [(Vec<String>, String)] {
    static HELPS: OnceLock<Vec<(Vec<String>, String)>> = OnceLock::new();
    HELPS.get_or_init(collect_helps)
}

fn example(cmd: &str) -> String {
    EXAMPLES
        .iter()
        .find(|(c, _)| *c == cmd)
        .map(|(_, e)| e.to_string())
        .unwrap_or_else(|| format!("yonk {cmd} --help"))
}

/// Splits a help text into its description (before `Usage:`) and the rest.
fn split_help(help: &str) -> (&str, &str) {
    match help.find("Usage:") {
        Some(i) => (help[..i].trim(), help[i..].trim()),
        None => ("", help.trim()),
    }
}

/// Renders `docs/CLI.md` from the collected helps.
fn render(helps: &[(Vec<String>, String)]) -> String {
    let mut md = String::new();
    md.push_str("# Yonk CLI reference\n\n");
    md.push_str(&format!(
        "<!-- Generated from `yonk --help` by crates/yonk/tests/cli_docs.rs. \
         Do not edit by hand; regenerate with: {REGENERATE} -->\n\n"
    ));
    md.push_str(
        "This describes `main`, which can be ahead of the last release; \
         `yonk --version` tells you yours.\n\n",
    );
    let mut commands = Vec::new();
    for (path, text) in helps {
        if path.is_empty() {
            let (about, rest) = split_help(text);
            if !about.is_empty() {
                md.push_str(about);
                md.push_str("\n\n");
            }
            md.push_str("```text\n");
            md.push_str(rest);
            md.push_str("\n```\n\n");
        } else {
            commands.push((path.join(" "), text));
        }
    }
    md.push_str("## Commands\n\n");
    for (cmd, text) in &commands {
        let (about, _) = split_help(text);
        let summary = about.lines().next().unwrap_or("");
        let anchor = format!("yonk-{}", cmd.replace(' ', "-"));
        md.push_str(&format!("- [`yonk {cmd}`](#{anchor}): {summary}\n"));
    }
    for (cmd, text) in &commands {
        let (about, rest) = split_help(text);
        md.push_str(&format!("\n## `yonk {cmd}`\n\n"));
        if !about.is_empty() {
            md.push_str(about);
            md.push_str("\n\n");
        }
        md.push_str("```text\n");
        md.push_str(rest);
        md.push_str("\n```\n\n");
        md.push_str("Example:\n\n```bash\n");
        md.push_str(&example(cmd));
        md.push_str("\n```\n");
    }
    md
}

/// Ok when `committed` matches `generated`; otherwise a message that names the
/// first differing line and the exact regenerate command.
fn check(committed: &str, generated: &str) -> Result<(), String> {
    let committed = committed.replace("\r\n", "\n");
    if committed == generated {
        return Ok(());
    }
    let (n, old, new) = committed
        .lines()
        .map(Some)
        .chain(std::iter::repeat(None))
        .zip(generated.lines().map(Some).chain(std::iter::repeat(None)))
        .take(committed.lines().count().max(generated.lines().count()) + 1)
        .enumerate()
        .find(|(_, (a, b))| a != b)
        .map(|(i, (a, b))| {
            (
                i + 1,
                a.unwrap_or("<end of file>"),
                b.unwrap_or("<end of file>"),
            )
        })
        .unwrap_or((0, "<trailing newline>", "<trailing newline>"));
    Err(format!(
        "docs/CLI.md is out of date with the CLI's --help.\n\
         First difference at line {n}:\n  docs/CLI.md: {old}\n  --help:      {new}\n\n\
         Fix it in one step (then commit docs/CLI.md):\n\n    {REGENERATE}\n"
    ))
}

/// `UPDATE_CLI_DOCS=1` (or `UPDATE_AGENT_DOCS=1`, the variable that
/// regenerates the agent docs, so one habit fixes both) asks for a rewrite.
fn update_requested() -> bool {
    ["UPDATE_CLI_DOCS", "UPDATE_AGENT_DOCS"]
        .iter()
        .any(|k| std::env::var_os(k).is_some_and(|v| v != "0" && !v.is_empty()))
}

/// The committed `docs/CLI.md`. With `UPDATE_CLI_DOCS=1` it is rewritten first
/// (once per run, so tests running in parallel never see a half-written file).
fn committed_docs() -> &'static str {
    static DOCS: OnceLock<String> = OnceLock::new();
    DOCS.get_or_init(|| {
        let path = docs_path();
        if update_requested() {
            let generated = render(helps());
            if std::fs::read_to_string(&path).ok().as_deref() != Some(generated.as_str()) {
                std::fs::write(&path, &generated)
                    .unwrap_or_else(|e| panic!("writing {}: {e}", path.display()));
            }
            return generated;
        }
        std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!(
                "reading {}: {e}\nGenerate it with:\n\n    {REGENERATE}\n",
                path.display()
            )
        })
    })
}

/// `## \`yonk <cmd>\`` headings in a rendered reference.
fn sections(md: &str) -> Vec<String> {
    md.lines()
        .filter_map(|l| l.strip_prefix("## `yonk ")?.strip_suffix('`'))
        .map(str::to_string)
        .collect()
}

#[test]
fn cli_docs_up_to_date() {
    if let Err(msg) = check(committed_docs(), &render(helps())) {
        panic!("{msg}");
    }
}

#[test]
fn cli_docs_lists_every_subcommand() {
    let cli: Vec<String> = helps()
        .iter()
        .filter(|(p, _)| !p.is_empty())
        .map(|(p, _)| p.join(" "))
        .collect();
    for core in ["setup", "merge", "claim", "who"] {
        assert!(
            cli.iter().any(|c| c == core),
            "`{core}` missing from {cli:?}"
        );
    }
    let documented = sections(committed_docs());
    let missing: Vec<_> = cli.iter().filter(|c| !documented.contains(c)).collect();
    let unknown: Vec<_> = documented.iter().filter(|c| !cli.contains(c)).collect();
    assert!(
        missing.is_empty() && unknown.is_empty(),
        "docs/CLI.md sections differ from the CLI's subcommands: \
         missing {missing:?}, unknown {unknown:?}.\n\
         Fix it in one step (then commit docs/CLI.md):\n\n    {REGENERATE}\n"
    );
    assert_eq!(documented, cli, "sections must follow `yonk --help` order");
}

#[test]
fn changed_help_without_regenerating_fails_the_check() {
    let real = helps();
    let generated = render(real);
    assert_eq!(check(&generated, &generated), Ok(()));
    // CRLF checkouts (Windows autocrlf) are not drift.
    assert_eq!(check(&generated.replace('\n', "\r\n"), &generated), Ok(()));

    // A subcommand gains an option: the old reference must fail, and the
    // message must hand the author the exact regenerate command.
    let mut changed = real.to_vec();
    let (_, text) = changed
        .iter_mut()
        .find(|(p, _)| p.len() == 1 && p[0] == "setup")
        .expect("setup subcommand");
    text.push_str("\n      --brand-new  A flag added without regenerating");
    let err = check(&generated, &render(&changed)).expect_err("drift must fail");
    assert!(err.contains(REGENERATE), "{err}");
    assert!(err.contains("--brand-new"), "{err}");

    // A new subcommand appears: its section is missing from the old reference.
    let mut added = real.to_vec();
    added.push((
        vec!["newcmd".to_string()],
        "Does something new\n\nUsage: yonk newcmd".to_string(),
    ));
    let rendered = render(&added);
    assert!(check(&generated, &rendered).is_err());
    assert!(sections(&rendered).contains(&"newcmd".to_string()));
    assert!(rendered.contains("yonk newcmd --help"), "fallback example");
}

#[test]
fn every_section_has_usage_options_and_an_example() {
    let md = render(helps());
    for cmd in sections(&md) {
        let start = md.find(&format!("## `yonk {cmd}`")).unwrap();
        let body = &md[start..];
        let end = body[3..].find("\n## ").map_or(body.len(), |i| i + 3);
        let body = &body[..end];
        assert!(
            body.contains(&format!("Usage: yonk {cmd}")),
            "{cmd}: {body}"
        );
        assert!(body.contains("Options:"), "{cmd}: {body}");
        assert!(body.contains("Example:\n\n```bash\nyonk "), "{cmd}: {body}");
    }
    for (cmd, ex) in EXAMPLES {
        let text = helps()
            .iter()
            .find(|(p, _)| p.join(" ") == *cmd)
            .map(|(_, t)| t)
            .unwrap_or_else(|| panic!("example for unknown command `{cmd}`"));
        assert!(
            ex.starts_with(&format!("yonk {cmd}")),
            "example for `{cmd}` runs another command: {ex}"
        );
        // Every long flag an example uses must still exist in the command's help.
        for flag in ex.split_whitespace().filter(|w| w.starts_with("--")) {
            assert!(
                text.contains(&format!("{flag} ")) || text.contains(&format!("{flag}\n")),
                "example for `{cmd}` uses `{flag}`, which `yonk {cmd} --help` no longer lists"
            );
        }
    }
}
