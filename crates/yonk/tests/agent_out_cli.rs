//! Agent output mode end to end (bead yonk-5ns.1): agent output carries no
//! ANSI escapes even when colors are forced, and `--budget`/`--cursor` page
//! any command's stdout at line boundaries. Local files only, no network.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::{Command, Output};

const FIXTURE: &str = "tests/fixtures/ts_class_methods/expected.ts";
const OUTLINE: &str =
    "class Counter 1-15\n  method count 2-2\n  method inc 4-6\n  method dec 8-10\n  method reset 12-14\n";

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

/// Run yonk with a clean harness environment plus `env`.
fn yonk(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
    cmd.args(args).current_dir(repo_root());
    for k in [
        "CLAUDECODE",
        "CURSOR_AGENT",
        "GEMINI_CLI",
        "YONK_AGENT",
        "YONK_PAGE_CHILD",
        "YONK_PAGE_MODE",
        "YONK_AGENT_ID",
        "NO_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(k);
    }
    for (k, _) in std::env::vars() {
        if k.starts_with("CODEX_") || k.starts_with("AIDER_") {
            cmd.env_remove(k);
        }
    }
    cmd.envs(env.iter().copied());
    cmd.output().expect("yonk runs")
}

fn text(b: &[u8]) -> String {
    String::from_utf8(b.to_vec()).unwrap()
}

/// Snapshot: with colors forced (`CLICOLOR_FORCE=1`), human mode prints ANSI
/// escapes (the control) and agent mode, by harness marker, env or flag,
/// prints none, on stdout and stderr alike.
#[test]
fn agent_mode_output_has_no_ansi() {
    let force = ("CLICOLOR_FORCE", "1");
    let human = yonk(&["outline", "--help"], &[force]);
    assert!(
        text(&human.stdout).contains('\x1b'),
        "control: human help is colored"
    );
    let human_err = yonk(&["outline", "--bogus"], &[force]);
    assert!(
        text(&human_err.stderr).contains('\x1b'),
        "control: human error is colored"
    );

    type Case<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)]);
    let agents: &[Case] = &[
        (&[], &[force, ("CLAUDECODE", "1")]),
        (&[], &[force, ("CODEX_SANDBOX", "1")]),
        (&[], &[force, ("YONK_AGENT", "1")]),
        (&["--output-mode", "agent"], &[force]),
    ];
    for (flags, env) in agents {
        let run = |args: &[&str]| {
            let mut all: Vec<&str> = flags.to_vec();
            all.extend_from_slice(args);
            yonk(&all, env)
        };
        let out = run(&["outline", FIXTURE]);
        assert!(out.status.success(), "{env:?}");
        assert_eq!(text(&out.stdout), OUTLINE, "{env:?}: snapshot");
        let help = run(&["outline", "--help"]);
        assert!(!text(&help.stdout).contains('\x1b'), "{env:?}: help");
        assert!(text(&help.stdout).starts_with("List a file's entities"));
        let err = run(&["outline", "--bogus"]);
        assert_eq!(
            text(&err.stderr).lines().next(),
            Some("error: unexpected argument '--bogus' found"),
            "{env:?}: plain error"
        );
        let paged = run(&["outline", FIXTURE, "--budget", "3"]);
        assert!(!text(&paged.stdout).contains('\x1b'), "{env:?}: paged");
    }
    // YONK_AGENT=0 forces human even under a harness marker.
    let forced = yonk(
        &["outline", "--help"],
        &[force, ("CLAUDECODE", "1"), ("YONK_AGENT", "0")],
    );
    assert!(text(&forced.stdout).contains('\x1b'));
}

/// `--budget` cuts at a line and says how to continue; following the cursors
/// yields the unbudgeted output exactly once.
#[test]
fn budget_pages_and_cursor_resumes() {
    let first = yonk(&["outline", FIXTURE, "--budget", "10"], &[]);
    assert!(first.status.success());
    let first = text(&first.stdout);
    let mut lines: Vec<&str> = first.lines().collect();
    let trailer = lines.pop().unwrap();
    assert_eq!(lines, ["class Counter 1-15", "  method count 2-2"]);
    assert!(
        trailer.starts_with("... truncated, 3 more; next: --cursor "),
        "{trailer}"
    );

    let mut all = String::new();
    let mut cursor: Option<String> = None;
    for _ in 0..10 {
        let mut args = vec!["outline", FIXTURE, "--budget", "3"];
        if let Some(c) = &cursor {
            args.extend(["--cursor", c.as_str()]);
        }
        let out = yonk(&args, &[]);
        assert!(out.status.success(), "{}", text(&out.stderr));
        let page = text(&out.stdout);
        cursor = None;
        for l in page.lines() {
            match l.split_once("; next: --cursor ") {
                Some((_, c)) => cursor = Some(c.to_string()),
                None => {
                    all.push_str(l);
                    all.push('\n');
                }
            }
        }
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(all, OUTLINE);

    // A large budget prints everything with no trailer.
    let whole = yonk(&["outline", FIXTURE, "--budget", "1000"], &[]);
    assert_eq!(text(&whole.stdout), OUTLINE);
}

/// A cursor replayed on another command, or a malformed one, is an error
/// (exit 2), never a silently wrong page; the child's exit code passes
/// through; `--budget 0` is rejected.
#[test]
fn budget_errors_and_exit_codes() {
    let first = text(&yonk(&["outline", FIXTURE, "--budget", "3"], &[]).stdout);
    let cursor = first.rsplit("--cursor ").next().unwrap().trim().to_string();
    let other = yonk(
        &[
            "outline",
            "tests/fixtures/ts_class_methods/base.ts",
            "--cursor",
            &cursor,
        ],
        &[],
    );
    assert_eq!(other.status.code(), Some(2));
    assert!(text(&other.stderr).contains("different command"));
    assert!(other.stdout.is_empty());

    let bad = yonk(&["outline", FIXTURE, "--cursor", "nope"], &[]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(text(&bad.stderr).contains("invalid --cursor"));

    let zero = yonk(&["outline", FIXTURE, "--budget", "0"], &[]);
    assert_eq!(zero.status.code(), Some(2));

    let plain = yonk(&["show", &format!("{FIXTURE}::Nope")], &[]);
    let paged = yonk(
        &["show", &format!("{FIXTURE}::Nope"), "--budget", "50"],
        &[],
    );
    assert_ne!(plain.status.code(), Some(0));
    assert_eq!(
        paged.status.code(),
        plain.status.code(),
        "exit code passes through"
    );
    assert_eq!(paged.stderr, plain.stderr, "stderr passes through");
}

/// Regression (yonk-re52): the paging child keeps the caller's `YONK_AGENT`,
/// so an agent id taken from it is not replaced by the mode (`0`/`1`).
#[test]
fn budget_keeps_yonk_agent_as_agent_id() {
    let dir = std::env::temp_dir().join(format!("yonk-agent-out-id-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let st = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .expect("git is installed");
    assert!(st.success());
    let run = |args: &[&str], env: &[(&str, &str)]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
        cmd.args(args)
            .current_dir(&dir)
            .env_remove("YONK_AGENT_ID")
            .env_remove("YONK_PAGE_CHILD")
            .env_remove("YONK_PAGE_MODE")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap());
        cmd.envs(env.iter().copied());
        cmd.output().expect("yonk runs")
    };
    // Human (no harness) and agent (harness marker) parents alike.
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("a.ts", &[("YONK_AGENT", "carol"), ("CLAUDECODE", "")]),
        ("b.ts", &[("YONK_AGENT", "carol"), ("CLAUDECODE", "1")]),
    ];
    for (file, env) in cases {
        let out = run(&["claim", file, "--budget", "1000"], env);
        assert!(out.status.success(), "{env:?}: {}", text(&out.stderr));
        let o = text(&out.stdout);
        assert!(o.contains(&format!("{file} as carol")), "{env:?}: {o}");
    }
    let who = run(&["who", "--json"], &[]);
    let v: serde_json::Value = serde_json::from_slice(&who.stdout).unwrap();
    let agents: Vec<&str> = v["claims"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["agent"].as_str().unwrap())
        .collect();
    assert_eq!(agents, ["carol", "carol"]);
    let _ = std::fs::remove_dir_all(&dir);
}
