//! The harness table under "Works with your agents" in `README.md` says what
//! `yonk init` installs (bead yonk-1lwao). This runs `yonk init --harness` for
//! each supported harness in a temporary repository and compares, both ways:
//! what a row names must be on disk, and each kind of file on disk must be named.
//!
//! The evidence is the files themselves, not the receipt. The one exception is
//! Codex's "MCP command", which `yonk init` prints and does not run.
//!
//! When the table is wrong, fix `README.md`. A new wording needs a case in
//! [`check_item`]; a row for something `yonk init` never installs needs an entry
//! in [`NOT_INSTALLED`], with the reason.

#[path = "../src/test_support.rs"]
mod test_support;

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;

const HEADING: &str = "## Works with your agents";

/// Rows `yonk init` does not install: harness cell, what the row names, the file
/// that ships it, and why `yonk init` leaves it alone.
const NOT_INSTALLED: [(&str, &str, &str, &str); 2] = [
    (
        "Any agent that reads `AGENTS.md`",
        "Generic snippet",
        "integrations/agents-md/AGENTS.snippet.md",
        "not one harness `yonk init` could detect: the reader appends the snippet by hand",
    ),
    (
        "Conductor, Vibe Kanban, OpenHands, Claude Squad",
        "Worktree setup hook",
        "integrations/orchestrators/yonk-worktree.sh",
        "these create worktrees and run other agents; their hook goes in each tool's own setup",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Skill,
    Hook,
    Mcp,
    Instructions,
}

/// What `yonk init` left in an empty repository for one harness.
#[derive(Clone)]
struct Install {
    /// Repo-relative path (with `/`) to content.
    files: BTreeMap<String, String>,
    /// The same after `yonk init --orient-hook`.
    orient_files: BTreeMap<String, String>,
    /// The reasons the receipt gives for what it skipped.
    skipped: String,
}

type Installs = BTreeMap<String, Install>;

static INSTALLS: LazyLock<Installs> = LazyLock::new(|| {
    supported()
        .into_iter()
        .map(|name| {
            let (files, receipt) = init(&name, &[]);
            let (orient_files, _) = init(&name, &["--orient-hook"]);
            let skipped = receipt["skipped"].to_string();
            let install = Install {
                files,
                orient_files,
                skipped,
            };
            (name, install)
        })
        .collect()
});

fn readme() -> String {
    std::fs::read_to_string(test_support::manifest_dir().join("../../README.md")).unwrap()
}

/// `PATH` with the built `yonk` first: `yonk setup` and `yonk init` refuse
/// without one.
fn path_with_built_yonk() -> std::ffi::OsString {
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_yonk"))
        .parent()
        .unwrap();
    let system = std::env::var_os("PATH").unwrap_or_default();
    std::env::join_paths(std::iter::once(bin.to_path_buf()).chain(std::env::split_paths(&system)))
        .unwrap()
}

fn command(program: &str, dir: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir)
        .env("PATH", path_with_built_yonk())
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
        .env("YONK_AGENT", "0");
    for var in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
    ] {
        cmd.env_remove(var);
    }
    cmd
}

fn stdout(mut cmd: Command) -> String {
    let out = cmd.output().unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
    assert!(
        out.status.success(),
        "{cmd:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// The harness names `yonk init --harness` takes, from its help.
fn supported() -> Vec<String> {
    let tmp = test_support::TempDir::new("readme-harness-help");
    let mut cmd = command(env!("CARGO_BIN_EXE_yonk"), tmp.path(), tmp.path());
    cmd.args(["init", "--help"]);
    let help = stdout(cmd);
    let (_, rest) = help.split_once("--harness <NAME>").expect("--harness");
    let (_, rest) = rest.split_once("[possible values:").expect("its values");
    let (values, _) = rest.split_once(']').unwrap();
    values.split(',').map(|v| v.trim().to_owned()).collect()
}

/// Runs `yonk init --harness <name>` in a new repository.
fn init(name: &str, flags: &[&str]) -> (BTreeMap<String, String>, Value) {
    let tmp = test_support::TempDir::new("readme-harness");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let mut git = command("git", &repo, tmp.path());
    git.args(["init", "-q"]);
    stdout(git);
    let mut cmd = command(env!("CARGO_BIN_EXE_yonk"), &repo, tmp.path());
    cmd.args(["init", "--harness", name]).args(flags);
    let receipt = serde_json::from_str(&stdout(cmd)).expect("the receipt is JSON");
    let mut files = BTreeMap::new();
    collect(&repo, "", &mut files);
    // The merge driver's, not a harness's.
    files.remove(".gitattributes");
    (files, receipt)
}

fn collect(dir: &Path, prefix: &str, files: &mut BTreeMap<String, String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let rel = format!("{prefix}{}", entry.file_name().to_str().unwrap());
        if rel == ".git" {
            continue;
        }
        if entry.file_type().unwrap().is_dir() {
            collect(&entry.path(), &format!("{rel}/"), files);
        } else {
            files.insert(rel, std::fs::read_to_string(entry.path()).unwrap());
        }
    }
}

/// What a file `yonk init` wrote is for. Empty: a kind this test doesn't know.
fn kinds(path: &str, text: &str) -> BTreeSet<Kind> {
    let mut kinds = BTreeSet::new();
    if path.contains("/skills/") {
        kinds.insert(Kind::Skill);
    } else if path.contains("/hooks/") {
        kinds.insert(Kind::Hook);
    } else if path.ends_with(".md") || path.ends_with(".mdc") {
        kinds.insert(Kind::Instructions);
    } else if let Ok(json) = serde_json::from_str::<Value>(text) {
        if json["mcpServers"]["yonk"].is_object() || json["mcp"]["yonk"].is_object() {
            kinds.insert(Kind::Mcp);
        }
        if json["hooks"].is_object() {
            kinds.insert(Kind::Hook);
        }
    }
    kinds
}

fn has(files: &BTreeMap<String, String>, kind: Kind) -> bool {
    files.iter().any(|(p, t)| kinds(p, t).contains(&kind))
}

/// Whether a config file runs `command` on `event` (any letter case).
fn runs_on(files: &BTreeMap<String, String>, event: &str, command: &str) -> bool {
    files
        .values()
        .filter_map(|text| serde_json::from_str::<Value>(text).ok())
        .any(|json| {
            json["hooks"].as_object().is_some_and(|hooks| {
                hooks.iter().any(|(name, groups)| {
                    name.eq_ignore_ascii_case(event) && groups.to_string().contains(command)
                })
            })
        })
}

/// The rows of the harness table, as (harness, what Yonk installs).
fn rows(readme: &str) -> Vec<(String, String)> {
    let (_, section) = readme
        .split_once(HEADING)
        .unwrap_or_else(|| panic!("README.md has no {HEADING:?}"));
    let section = section.split("\n## ").next().unwrap();
    let mut table = section
        .lines()
        .map(str::trim)
        .skip_while(|l| !l.starts_with('|'))
        .take_while(|l| l.starts_with('|'))
        .map(|line| {
            let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
            assert_eq!(cells.len(), 2, "README.md harness table: {line}");
            (cells[0].to_owned(), cells[1].to_owned())
        });
    let header = table.next().expect("README.md has a harness table");
    assert_eq!(header.0, "Harness");
    assert_eq!(header.1, "What Yonk installs");
    table.skip(1).collect()
}

/// Splits a cell at commas and "and", but not inside parentheses.
fn items(cell: &str) -> Vec<String> {
    let mut depth = 0;
    let mut flat = String::new();
    for c in cell.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        flat.push(if c == ',' && depth == 0 { '\n' } else { c });
    }
    flat.lines()
        .flat_map(|part| part.split(" and "))
        .map(|item| item.trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect()
}

/// Checks that one thing a row names is installed. Returns the kinds it
/// accounts for, or what is wrong.
fn check_item(item: &str, install: &Install) -> Result<BTreeSet<Kind>, String> {
    let files = &install.files;
    let need = |ok: bool, kind: Kind| {
        ok.then(|| BTreeSet::from([kind]))
            .ok_or_else(|| "`yonk init` does not install it".to_owned())
    };
    match item {
        "Skill" => need(files.keys().any(|p| p.ends_with("/SKILL.md")), Kind::Skill),
        "Pre-edit hook" | "pre-edit hook" | "radar pre-edit hook" => need(
            files.keys().any(|p| p.ends_with("/yonk-radar.py"))
                // Gemini CLI calls its pre-edit event `BeforeTool`.
                && ["PreToolUse", "BeforeTool"]
                    .iter()
                    .any(|event| runs_on(files, event, "yonk-radar.py")),
            Kind::Hook,
        ),
        "MCP server" | "MCP config" => need(has(files, Kind::Mcp), Kind::Mcp),
        // The plugin is the other way to get the same files, not `yonk init`'s.
        "MCP server (or the bundled plugin)" => {
            let plugin = test_support::manifest_dir().join("../../integrations/claude-plugin");
            if !plugin.is_dir() {
                return Err("integrations/claude-plugin does not exist".to_owned());
            }
            need(has(files, Kind::Mcp), Kind::Mcp)
        }
        // For a server that lives in user-global config: `yonk init` prints it.
        "MCP command" => {
            if install.skipped.contains("mcp add yonk -- yonk mcp") {
                Ok(BTreeSet::new())
            } else {
                Err("`yonk init` does not print it".to_owned())
            }
        }
        "Project rule" => need(
            files.keys().any(|p| p.ends_with(".mdc")),
            Kind::Instructions,
        ),
        "Instructions file" => need(has(files, Kind::Instructions), Kind::Instructions),
        "session-start brief (opt-in: `--orient-hook`)" => {
            if runs_on(files, "SessionStart", "yonk orient") {
                Err("it is installed without `--orient-hook`, so it is not opt-in".to_owned())
            } else if !runs_on(&install.orient_files, "SessionStart", "yonk orient") {
                Err("`yonk init --orient-hook` does not install it".to_owned())
            } else {
                Ok(BTreeSet::new())
            }
        }
        _ => {
            let named = item
                .strip_prefix('`')
                .and_then(|rest| rest.split_once('`'))
                .filter(|(_, tail)| ["", " snippet"].contains(tail));
            let Some((file, tail)) = named else {
                return Err("this test does not know it: add a case to `check_item`".to_owned());
            };
            let text = files
                .get(file)
                .ok_or_else(|| format!("`yonk init` does not write {file}"))?;
            if !tail.is_empty() && !text.contains("<!-- yonk: begin") {
                return Err(format!("{file} has no Yonk snippet"));
            }
            Ok(kinds(file, text))
        }
    }
}

/// Everything the table gets wrong, one message each.
fn problems(readme: &str, installs: &Installs) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen = BTreeSet::new();
    for (harness, cell) in rows(readme) {
        let row = format!("README.md harness table, row {harness:?}");
        if !seen.insert(harness.clone()) {
            problems.push(format!("{row}: listed twice"));
        }
        if let Some((_, what, _, why)) = NOT_INSTALLED.iter().find(|r| r.0 == harness) {
            if *what != cell {
                problems.push(format!("{row}: names {cell:?}, expected {what:?} ({why})"));
            }
            continue;
        }
        let Some(install) = installs.get(&slug(&harness)) else {
            problems.push(format!(
                "{row}: `yonk init` does not support it (if that is right, add it to NOT_INSTALLED)"
            ));
            continue;
        };
        let mut named = BTreeSet::new();
        for item in items(&cell) {
            match check_item(&item, install) {
                Ok(kinds) => named.extend(kinds),
                Err(why) => problems.push(format!("{row}: names {item:?}, but {why}")),
            }
        }
        for (path, text) in &install.files {
            let kinds = kinds(path, text);
            if kinds.is_empty() {
                problems.push(format!("{row}: `kinds` does not know what {path} is"));
            }
            for kind in kinds.difference(&named) {
                problems.push(format!(
                    "{row}: `yonk init` installs {path} ({kind:?}), which the row does not name"
                ));
            }
        }
    }
    for name in installs.keys() {
        if !seen.iter().any(|harness| slug(harness) == *name) {
            problems.push(format!(
                "README.md harness table: no row for {name:?}, which `yonk init` supports"
            ));
        }
    }
    for (harness, ..) in NOT_INSTALLED {
        if !seen.contains(harness) {
            problems.push(format!(
                "README.md harness table: no row {harness:?}; remove it from NOT_INSTALLED"
            ));
        }
    }
    problems
}

/// "Claude Code" is `--harness claude-code`.
fn slug(harness: &str) -> String {
    harness.to_lowercase().replace(' ', "-")
}

#[test]
fn table_matches_what_init_installs() {
    let problems = problems(&readme(), &INSTALLS);
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn rows_init_does_not_install_ship_elsewhere() {
    for (harness, _, file, why) in NOT_INSTALLED {
        assert!(
            test_support::manifest_dir()
                .join("../..")
                .join(file)
                .is_file(),
            "{harness}: {file} is missing"
        );
        assert!(!why.is_empty(), "{harness}: no reason");
    }
}

/// Each wrong table is caught, with a message that names the row.
#[test]
fn a_wrong_table_fails_and_names_the_row() {
    const GOOD: &str = "\
## Works with your agents

| Harness | What Yonk installs |
| --- | --- |
| Claude Code | Skill, radar pre-edit hook, MCP server (or the bundled plugin) |
| Codex | `AGENTS.md` snippet, pre-edit hook, MCP command |
| Cursor | Project rule, MCP config, pre-edit hook |
| OpenCode | Instructions file and `opencode.json` |
| Grok Build | Pre-edit hook |
| Gemini CLI | `GEMINI.md` snippet, radar pre-edit hook, MCP server, session-start brief (opt-in: `--orient-hook`) |
| Any agent that reads `AGENTS.md` | Generic snippet |
| Conductor, Vibe Kanban, OpenHands, Claude Squad | Worktree setup hook |

## Next
";
    // Limited to the harnesses above, so a new one fails only the README test.
    let known: Installs = [
        "claude-code",
        "codex",
        "cursor",
        "opencode",
        "grok-build",
        "gemini-cli",
    ]
    .iter()
    .map(|name| ((*name).to_owned(), INSTALLS[*name].clone()))
    .collect();
    assert_eq!(problems(GOOD, &known), Vec::<String>::new());

    // (text to replace, replacement, what the one message must contain)
    let cases: [(&str, &str, &[&str]); 12] = [
        // A supported harness without a row.
        ("| Grok Build | Pre-edit hook |\n", "", &["\"grok-build\""]),
        // Something named that is not installed, for each kind.
        (
            "| Pre-edit hook |",
            "| Pre-edit hook, Skill |",
            &["\"Grok Build\"", "\"Skill\""],
        ),
        (
            "| Pre-edit hook |",
            "| Pre-edit hook, MCP config |",
            &["\"Grok Build\"", "\"MCP config\""],
        ),
        (
            "| Pre-edit hook |",
            "| Pre-edit hook, `AGENTS.md` snippet |",
            &["\"Grok Build\"", "AGENTS.md"],
        ),
        (
            "and `opencode.json`",
            "and `opencode.json`, pre-edit hook",
            &["\"OpenCode\"", "\"pre-edit hook\""],
        ),
        (
            "| Pre-edit hook |",
            "| Pre-edit hook, session-start brief (opt-in: `--orient-hook`) |",
            &["\"Grok Build\"", "session-start brief"],
        ),
        (
            "hook, MCP command",
            "hook, MCP config",
            &["\"Codex\"", "\"MCP config\""],
        ),
        // Something installed that the row leaves out.
        (
            "Project rule, MCP config,",
            "Project rule,",
            &["\"Cursor\"", ".cursor/mcp.json"],
        ),
        // Wording and rows the test doesn't know.
        (
            "| Pre-edit hook |",
            "| Pre-edit hook, telepathy |",
            &["\"Grok Build\"", "\"telepathy\""],
        ),
        (
            "| Grok Build |",
            "| Aider | Skill |\n| Grok Build |",
            &["\"Aider\""],
        ),
        // The rows `yonk init` does not install.
        (
            "| Generic snippet |",
            "| Skill |",
            &["\"Any agent that reads `AGENTS.md`\"", "\"Skill\""],
        ),
        (
            "| Any agent that reads `AGENTS.md` | Generic snippet |\n",
            "",
            &["\"Any agent that reads `AGENTS.md`\"", "NOT_INSTALLED"],
        ),
    ];
    for (from, to, wants) in cases {
        assert!(GOOD.contains(from), "{from:?}");
        let found = problems(&GOOD.replacen(from, to, 1), &known);
        assert_eq!(found.len(), 1, "{from:?} -> {to:?}: {found:#?}");
        for want in wants {
            assert!(found[0].contains(want), "{want:?} not in {:?}", found[0]);
        }
    }
}
