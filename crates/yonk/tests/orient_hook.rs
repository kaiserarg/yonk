//! `yonk orient` as a harness session-start hook (bead yonk-cm1v): the
//! shipped configs, the docs that describe them, and
//! the hook command itself, run through `sh` the way the harness runs it.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use test_support::TempDir;

/// The command both plain-text configs run, and the one `integrations/README.md` shows.
const HOOK_COMMAND: &str = "yonk orient --budget 300 2>/dev/null || true";

/// (config file, `SessionStart` matcher).
const CONFIGS: &[(&str, &str)] = &[
    (
        "integrations/claude-code/hooks/orient.json",
        "startup|resume|clear|compact",
    ),
    (
        "integrations/codex/hooks/orient.json",
        "startup|resume|clear",
    ),
];

const JSON_COMMAND: &str = "yonk orient --from-hook 2>/dev/null || echo '{}'";
const JSON_CONFIGS: &[(&str, &str, u64)] = &[
    (
        "integrations/gemini-cli/hooks/orient.json",
        "SessionStart",
        30000,
    ),
    ("integrations/cursor/hooks/orient.json", "sessionStart", 30),
];

#[test]
fn json_configs_register_session_start() {
    for &(rel, event, max_timeout) in JSON_CONFIGS {
        let config: Value = serde_json::from_str(&read(rel)).unwrap();
        assert_eq!(config["hooks"].as_object().unwrap().len(), 1);
        let entries = config["hooks"][event].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        let hook = if event == "SessionStart" {
            assert!(entries[0].get("matcher").is_none());
            let commands = entries[0]["hooks"].as_array().unwrap();
            assert_eq!(commands.len(), 1);
            assert_eq!(commands[0]["name"], "yonk-orient");
            assert_eq!(commands[0]["type"], "command");
            &commands[0]
        } else {
            assert_eq!(config["version"], 1);
            &entries[0]
        };
        assert_eq!(hook["command"], JSON_COMMAND);
        assert!((1..=max_timeout).contains(&hook["timeout"].as_u64().unwrap()));
    }
}

/// Instruction files that tell the agent to run `yonk orient` itself.
const INSTRUCTIONS: &[&str] = &[
    "integrations/claude-code/skills/yonk/SKILL.md",
    "integrations/claude-plugin/skills/yonk/SKILL.md",
    "integrations/codex/AGENTS.snippet.md",
    "integrations/cursor/rules/yonk.mdc",
    "integrations/opencode/yonk.md",
    "integrations/agents-md/AGENTS.snippet.md",
    "integrations/gemini-cli/GEMINI.snippet.md",
    "integrations/grok-build/yonk.md",
];

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    let path = repo_root().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

#[test]
fn configs_run_orient_at_session_start() {
    for (rel, matcher) in CONFIGS {
        let v: Value = serde_json::from_str(&read(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let hooks = v["hooks"].as_object().expect("hooks object");
        let events: Vec<&String> = hooks.keys().collect();
        assert_eq!(events, ["SessionStart"], "{rel}: only a SessionStart hook");
        let groups = hooks["SessionStart"].as_array().expect("groups");
        assert_eq!(groups.len(), 1, "{rel}: one matcher group");
        assert_eq!(groups[0]["matcher"], *matcher, "{rel}: matcher");
        let inner = groups[0]["hooks"].as_array().expect("hooks array");
        assert_eq!(inner.len(), 1, "{rel}: one hook");
        assert_eq!(inner[0]["type"], "command", "{rel}");
        assert_eq!(inner[0]["command"], HOOK_COMMAND, "{rel}: command");
        assert!(
            inner[0]["timeout"].as_u64().is_some_and(|t| t <= 30),
            "{rel}: a session-start hook needs a short timeout"
        );
    }
}

#[test]
fn readme_documents_the_hook() {
    let readme = read("integrations/README.md");
    let start = readme
        .find("## Session-start hook: `yonk orient`")
        .expect("integrations/README.md has a session-start hook section");
    let rest = &readme[start + 3..];
    let section = &rest[..rest.find("\n## ").unwrap_or(rest.len())];
    assert!(
        section.contains(HOOK_COMMAND),
        "the section shows the exact hook command"
    );
    assert!(section.contains(JSON_COMMAND));
    for (rel, _, _) in JSON_CONFIGS {
        assert!(section.contains(rel.trim_start_matches("integrations/")));
    }
    for (rel, _) in CONFIGS {
        let name = rel.trim_start_matches("integrations/");
        assert!(section.contains(name), "the section links {name}");
    }
    assert!(
        readme.contains("(#session-start-hook-yonk-orient)"),
        "the README links the section from its overview"
    );
}

#[test]
fn instructions_tell_the_agent_to_orient_first() {
    for rel in INSTRUCTIONS {
        let text = read(rel);
        // Outside the generated command table, which lists every command.
        let prose = match text.find("<!-- yonk:commands:begin -->") {
            Some(i) => &text[..i],
            None => &text,
        };
        assert!(
            prose.contains("**At the start of a session**, run `yonk orient`"),
            "{rel}: tells the agent to run `yonk orient` at the start of a session"
        );
        assert!(
            prose.contains("session-start hook"),
            "{rel}: says a session-start hook may already have run it"
        );
    }
}

/// Runs the hook command with `sh -c` in `dir`, with `path` as `PATH`.
#[cfg(unix)]
fn run_hook(command: &str, dir: &Path, path: &str) -> Output {
    Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .current_dir(dir)
        .env("PATH", path)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CEILING_DIRECTORIES", std::env::temp_dir())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("run /bin/sh")
}

/// A `bin/` with only `yonk` (the built binary), ahead of the test's `PATH`.
#[cfg(unix)]
fn path_with_yonk(tmp: &Path) -> String {
    let bin = tmp.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_yonk"), bin.join("yonk")).unwrap();
    format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    )
}

#[cfg(unix)]
fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("git is installed");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[cfg(unix)]
#[test]
fn hook_prints_the_brief_in_a_repo() {
    let tmp = TempDir::new("orient-hook");
    let repo = tmp.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.py"), "def hello():\n    return 1\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "add hello"]);
    std::fs::write(repo.join("a.py"), "def hello():\n    return 2\n").unwrap();

    let path = path_with_yonk(&tmp);
    use std::os::unix::ffi::OsStrExt;
    std::fs::write(
        repo.join(std::ffi::OsStr::from_bytes(b"odd\"\n\xff.py")),
        "x",
    )
    .unwrap();
    git(&repo, &["add", "-A"]);
    for command in [JSON_COMMAND, "yonk orient --from-hook --budget 1"] {
        let out = run_hook(command, &repo, &path);
        assert!(out.status.success() && out.stderr.is_empty());
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(stdout.lines().count(), 1);
        assert!(stdout.ends_with('\n'));
        let v: Value = serde_json::from_str(&stdout).unwrap();
        let hook = &v["hookSpecificOutput"];
        assert_eq!(hook["hookEventName"], "SessionStart");
        assert_eq!(hook["additionalContext"], v["additional_context"]);
        let text = v["additional_context"].as_str().unwrap();
        assert!(
            text.starts_with("main ") && text.contains("a.py") && text.contains("add hello"),
            "{text}"
        );
    }
    let out = run_hook(HOOK_COMMAND, &repo, &path);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.starts_with("main "), "brief header: {stdout}");
    assert!(stdout.contains("a.py"), "changed file listed: {stdout}");
    assert!(stdout.contains("add hello"), "log listed: {stdout}");
    // `--budget 300` keeps it to about 300 tokens (~4 bytes each).
    assert!(stdout.len() <= 1300, "{} bytes", stdout.len());
}

/// Fails open: outside a repository, or with no `yonk` installed, the hook
/// prints nothing and exits 0, so it never disturbs a session.
#[cfg(unix)]
#[test]
fn hook_fails_open() {
    let tmp = TempDir::new("orient-hook-open");
    let plain = tmp.join("not-a-repo");
    std::fs::create_dir_all(&plain).unwrap();
    let empty_bin = tmp.join("empty-bin");
    std::fs::create_dir_all(&empty_bin).unwrap();

    let cases = [
        ("outside a repository", path_with_yonk(&tmp)),
        ("no yonk on PATH", empty_bin.display().to_string()),
    ];
    for (label, path) in cases {
        let json = run_hook(JSON_COMMAND, &plain, &path);
        assert!(json.status.success() && json.stderr.is_empty());
        assert_eq!(json.stdout, b"{}\n");
        let out = run_hook(HOOK_COMMAND, &plain, &path);
        assert!(out.status.success(), "{label}: exit 0");
        assert!(out.stdout.is_empty(), "{label}: no stdout");
        assert!(
            out.stderr.is_empty(),
            "{label}: no stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn hook_conflicts_with_json() {
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["orient", "--from-hook", "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[cfg(unix)]
#[test]
fn hook_without_git_returns_empty_object() {
    let tmp = TempDir::new("orient-no-git");
    let path = path_with_yonk(&tmp);
    let out = run_hook(
        "yonk orient --from-hook",
        &tmp,
        path.split(':').next().unwrap(),
    );
    assert!(out.status.success() && out.stderr.is_empty());
    assert_eq!(out.stdout, b"{}\n");
}
