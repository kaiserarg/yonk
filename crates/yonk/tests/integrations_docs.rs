//! Keeps the Claude Code skill and the generic AGENTS.md snippet in step with
//! the CLI flags: every `--flag` the docs use for a `yonk <subcommand>` must be
//! listed by `yonk <subcommand> --help`. Renaming or removing a flag fails this
//! test until the docs are updated. (Which subcommands exist is checked by
//! `integrations_drift.rs`.)
//!
//! Attribution rule: inside a code span that runs `yonk <sub> ...`, flags belong
//! to `<sub>`. A code span that is just a flag (`--ttl 30m`) belongs to the
//! `yonk <sub>` commands named in code on the same line, and must be accepted by
//! at least one of them; a bare flag on a line with no command is an error, so
//! the docs always say which command a flag is for.

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

const DOCS: &[&str] = &[
    "integrations/claude-code/skills/yonk/SKILL.md",
    "integrations/agents-md/AGENTS.snippet.md",
    "integrations/claude-plugin/skills/yonk/SKILL.md",
    "llms-full.txt",
];

fn read(rel: &str) -> String {
    let path = test_support::manifest_dir().join("../..").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

/// Long flags (`--name`) listed in a `--help` text.
fn parse_flags(help: &str) -> BTreeSet<String> {
    help.split_whitespace().filter_map(flag_of).collect()
}

/// `--ttl`, `--agent=x`, `--json)` -> the bare flag; anything else -> None.
fn flag_of(word: &str) -> Option<String> {
    let rest = word.strip_prefix("--")?;
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    name.starts_with(|c: char| c.is_ascii_lowercase())
        .then(|| format!("--{name}"))
}

/// Flags accepted by `yonk <sub> --help` (`sub` empty = top level).
fn cli_flags(sub: &str, cache: &mut BTreeMap<String, BTreeSet<String>>) -> BTreeSet<String> {
    cache
        .entry(sub.to_string())
        .or_insert_with(|| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
            if !sub.is_empty() {
                cmd.arg(sub);
            }
            let out = cmd.arg("--help").output().expect("run yonk --help");
            assert!(out.status.success(), "`yonk {sub} --help` failed");
            parse_flags(&String::from_utf8_lossy(&out.stdout))
        })
        .clone()
}

/// One flag use found in the docs: the commands it may belong to (empty
/// string = top-level `yonk`), the flag, and the 1-based line.
#[derive(Debug, PartialEq)]
struct Use {
    cmds: Vec<String>,
    flag: String,
    line: usize,
}

/// Code spans per line: inline spans, or the whole line inside a fence.
fn code_spans(text: &str) -> Vec<(usize, Vec<&str>)> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for (i, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        } else if in_fence {
            // Drop shell comments so prose after `#` is not read as flags.
            out.push((i + 1, vec![line.split(" #").next().unwrap_or(line)]));
        } else {
            out.push((i + 1, line.split('`').skip(1).step_by(2).collect()));
        }
    }
    out
}

fn flag_uses(text: &str) -> Vec<Use> {
    let mut uses = Vec::new();
    for (line, spans) in code_spans(text) {
        let mut line_cmds = Vec::new();
        let mut bare = Vec::new();
        for span in spans {
            let words: Vec<&str> = span.split_whitespace().collect();
            match words.iter().position(|w| *w == "yonk") {
                Some(at) => {
                    let sub = words
                        .get(at + 1)
                        .filter(|w| w.starts_with(|c: char| c.is_ascii_lowercase()))
                        .map(|w| w.to_string())
                        .unwrap_or_default();
                    line_cmds.push(sub.clone());
                    for w in &words[at + 1..] {
                        if let Some(flag) = flag_of(w) {
                            uses.push(Use {
                                cmds: vec![sub.clone()],
                                flag,
                                line,
                            });
                        }
                    }
                }
                None => {
                    if let Some(flag) = words.first().and_then(|w| flag_of(w)) {
                        bare.push(flag);
                    }
                }
            }
        }
        for flag in bare {
            uses.push(Use {
                cmds: line_cmds.clone(),
                flag,
                line,
            });
        }
    }
    uses
}

#[test]
fn every_documented_flag_is_accepted_by_the_cli() {
    let mut cache = BTreeMap::new();
    let mut checked = 0;
    for rel in DOCS {
        for u in flag_uses(&read(rel)) {
            assert!(
                !u.cmds.is_empty(),
                "{rel}:{}: `{}` is not on a line with a `yonk <command>`, so it cannot be checked",
                u.line,
                u.flag
            );
            let ok = u
                .cmds
                .iter()
                .any(|c| cli_flags(c, &mut cache).contains(&u.flag));
            assert!(
                ok,
                "{rel}:{}: `{}` is not accepted by `yonk {}` (see --help)",
                u.line,
                u.flag,
                u.cmds.join("` / `yonk ")
            );
            checked += 1;
        }
    }
    // The docs teach these flags; if the scanner stops finding them, it broke.
    assert!(checked >= 10, "only {checked} flag uses found");
}

#[test]
fn docs_teach_claim_who_release_and_mcp() {
    // The AGENTS.md snippet is always loaded, so it is lean: it names a few
    // commands and points at `yonk capabilities --json` (its flags are still
    // checked above).
    for rel in DOCS.iter().filter(|r| !r.contains("agents-md")) {
        let text = read(rel);
        let uses = flag_uses(&text);
        let has = |cmd: &str, flag: &str| uses.iter().any(|u| u.cmds == [cmd] && u.flag == flag);
        for needle in [
            "`yonk who`",
            "`yonk claim ",
            "`yonk claim --release`",
            "`yonk mcp`",
        ] {
            assert!(text.contains(needle), "{rel} does not mention {needle}");
        }
        assert!(
            has("claim", "--release"),
            "{rel}: no `yonk claim --release`"
        );
        assert!(has("claim", "--ttl"), "{rel}: no `--ttl` for `yonk claim`");
        assert!(
            text.contains("exits with") && text.contains("code 4"),
            "{rel}: exit code 4 not explained"
        );
        assert!(
            text.contains("YONK_AGENT"),
            "{rel}: YONK_AGENT not explained"
        );
    }
}

#[test]
fn skill_has_front_matter() {
    let text = read("integrations/claude-code/skills/yonk/SKILL.md");
    let mut parts = text.splitn(3, "---\n");
    assert_eq!(parts.next(), Some(""), "SKILL.md must start with ---");
    let front = parts.next().expect("front matter");
    assert!(
        front.lines().any(|l| l == "name: yonk"),
        "front matter: name"
    );
    let desc = front
        .lines()
        .find_map(|l| l.strip_prefix("description: "))
        .expect("front matter: description");
    assert!(
        desc.contains("Use "),
        "description must say when to use the skill"
    );
}

#[test]
fn snippet_has_begin_and_end_markers() {
    let text = read("integrations/agents-md/AGENTS.snippet.md");
    assert!(text.starts_with("<!-- yonk: begin"));
    assert!(text.trim_end().ends_with("<!-- yonk: end -->"));
}

/// (commands a flag may belong to, flag) as `flag_scanner_table` expects them.
type Expected<'a> = &'a [(&'a [&'a str], &'a str)];

#[test]
fn flag_scanner_table() {
    let cases: &[(&str, Expected)] = &[
        ("prose --force without code", &[]),
        ("`git config --get x`", &[]),
        ("run `yonk who --json`", &[(&["who"], "--json")]),
        ("`yonk --help`", &[(&[""], "--help")]),
        (
            "`yonk claim a.ts --ttl 4h`, `--release`",
            &[(&["claim"], "--ttl"), (&["claim"], "--release")],
        ),
        (
            "| `yonk setup` | (`--global`) |",
            &[(&["setup"], "--global")],
        ),
        ("pass `--force` alone", &[(&[], "--force")]),
        (
            "```bash\nyonk claim a.ts --ttl 1d  # not --this\n```",
            &[(&["claim"], "--ttl")],
        ),
        (
            "`yonk who` or `yonk claim` with `--agent <id>`",
            &[(&["who", "claim"], "--agent")],
        ),
    ];
    for (text, want) in cases {
        let got: Vec<(Vec<String>, String)> = flag_uses(text)
            .into_iter()
            .map(|u| (u.cmds, u.flag))
            .collect();
        let want: Vec<(Vec<String>, String)> = want
            .iter()
            .map(|(c, f)| (c.iter().map(|s| s.to_string()).collect(), f.to_string()))
            .collect();
        assert_eq!(got, want, "for {text:?}");
    }
}

#[test]
fn help_flag_parser() {
    let help = "Options:\n      --release        Release\n      --ttl <TTL>      How long [default: 2h]\n  -h, --help           Print help\n";
    let got: Vec<_> = parse_flags(help).into_iter().collect();
    assert_eq!(got, ["--help", "--release", "--ttl"]);
}
