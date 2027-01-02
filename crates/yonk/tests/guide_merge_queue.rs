//! The merge queue guide (`docs/guides/merge-queue.md`) and its script
//! (`docs/guides/merge-queue.sh`) stay true:
//!
//! - `merge_queue_guide_script` runs the script against the built binary in a
//!   temp directory, checks what landed by inspecting the remote it leaves,
//!   and checks that the output the guide shows is what the script prints.
//! - `guide_commands_exist` checks every `yonk` command and flag in the guide
//!   and the script against `--help`, also for the subcommands of `queue`.
//! - `guide_workflow_matches_the_action` checks that the workflow is the
//!   Action's own example plus the step that refuses forks.
//! - `guide_own_workflow_example` checks the section on `test-workflow`: its
//!   examples are valid YAML, with the trigger and the permissions they need.
//! - `guide_names_what_the_action_has` checks inputs and comment texts.
//! - `guide_links_resolve` checks the relative links.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use test_support::TempDir;
use yonk_core::queue::engine::Event;
use yonk_core::queue::size::sizes;

const YONK: &str = env!("CARGO_BIN_EXE_yonk");
const GUIDE: &str = "docs/guides/merge-queue.md";
const SCRIPT: &str = "docs/guides/merge-queue.sh";
const ACTION: &str = "action/queue/action.yml";

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    let path = repo_root().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

/// Keep the user's and system git config, any outer repository and the
/// identity of an agent out of the commands the test runs.
fn isolate<'a>(cmd: &'a mut Command, home: &Path) -> &'a mut Command {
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
        .env_remove("YONK_AGENT")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// `line` with every commit id (10 or more hex digits) replaced.
fn without_ids(line: &str) -> String {
    line.split(' ')
        .map(|word| {
            let id = word.trim_end_matches([':', ';']);
            let hex = id.len() >= 10 && id.bytes().all(|b| b.is_ascii_hexdigit());
            match hex {
                true => format!("<id>{}", &word[id.len()..]),
                false => word.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The contents of the guide's fenced blocks of language `lang`.
fn fences(text: &str, lang: &str) -> Vec<String> {
    let open = format!("```{lang}");
    let mut found = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if line.starts_with("```") {
            let body: Vec<&str> = lines.by_ref().take_while(|l| *l != "```").collect();
            if line == open {
                found.push(body.join("\n") + "\n");
            }
        }
    }
    found
}

#[test]
fn merge_queue_guide_script() {
    let tmp = TempDir::new("guide-mq");
    let home = tmp.join("home");
    let work = tmp.join("work");
    std::fs::create_dir_all(&home).unwrap();

    let mut cmd = Command::new("bash");
    cmd.arg(repo_root().join(SCRIPT))
        .arg(&work)
        .current_dir(tmp.path())
        .env("YONK", YONK);
    let out = isolate(&mut cmd, &home).output().expect("bash runs");
    let text = stdout(&out);
    assert!(
        out.status.success(),
        "script failed:\n{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        text.lines().last(),
        Some("RESULT landed=1,2,3,4,5,6 left=7"),
        "{text}"
    );

    // Independently of what the script printed: what is on the remote's main.
    let origin = work.join("origin.git");
    let git = |args: &[&str]| {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(&origin).args(args);
        isolate(&mut cmd, &home).output().expect("git runs")
    };
    for n in 1..=7 {
        let head = format!("refs/pull/{n}/head");
        assert!(git(&["rev-parse", "--verify", &head]).status.success());
        let merged = git(&["merge-base", "--is-ancestor", &head, "main"]);
        assert_eq!(merged.status.success(), n != 7, "#{n}");
    }
    let cart = stdout(&git(&["show", "main:src/cart.ts"]));
    for f in ["subtotal", "tax", "shipping", "discount", "gift", "broken"] {
        let function = format!("export function {f}(");
        assert_eq!(cart.matches(&function).count(), 1, "{f}:\n{cart}");
    }
    assert!(!cart.contains("NaN") && !cart.contains("points"), "{cart}");

    // The output shown in the guide is real.
    let printed: Vec<String> = text.lines().map(without_ids).collect();
    let shown = fences(&read(GUIDE), "text");
    assert!(shown.len() >= 4, "{shown:?}");
    for block in shown {
        let block: Vec<String> = block.lines().map(without_ids).collect();
        assert!(
            printed.windows(block.len()).any(|w| w == block),
            "the script doesn't print:\n{}\n\nit prints:\n{text}",
            block.join("\n")
        );
    }
}

fn help(sub: &str) -> String {
    let out = Command::new(YONK)
        .args(sub.split_whitespace())
        .arg("--help")
        .output()
        .expect("run yonk --help");
    assert!(out.status.success(), "`yonk {sub} --help` failed");
    stdout(&out)
}

/// Subcommands listed by `yonk <sub> --help`, minus clap's `help`.
fn subcommands(sub: &str) -> BTreeSet<String> {
    help(sub)
        .lines()
        .skip_while(|l| l.trim() != "Commands:")
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|c| *c != "help")
        .map(str::to_string)
        .collect()
}

/// `--pr`, `--pr=1`, `--json)` -> the bare flag; anything else -> None.
fn flag_of(word: &str) -> Option<String> {
    let name: String = word
        .strip_prefix("--")?
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    name.starts_with(|c: char| c.is_ascii_lowercase())
        .then(|| format!("--{name}"))
}

/// The flags `yonk <sub>` defines: those that start a line of its help, not
/// those its prose mentions.
fn defined_flags(sub: &str) -> BTreeSet<String> {
    help(sub)
        .lines()
        .map(str::trim_start)
        .filter(|l| l.starts_with('-'))
        .filter_map(|l| l.split([' ', ',']).find_map(flag_of))
        .collect()
}

/// Code in a markdown file: fenced blocks (a line that ends in `\` goes on in
/// the next) and inline spans, which may wrap, also inside a quote.
fn markdown_code(text: &str) -> Vec<String> {
    let mut code = Vec::new();
    let mut prose = String::new();
    let mut in_fence = false;
    for line in text.lines() {
        if line.starts_with("```") {
            in_fence = !in_fence;
        } else if in_fence {
            code.push(line.to_string());
        } else {
            prose.push_str(line.strip_prefix("> ").unwrap_or(line));
            prose.push('\n');
        }
    }
    let spans = prose.split('`').skip(1).step_by(2);
    code.extend(spans.map(|s| s.replace('\n', " ")));
    code
}

/// Every `yonk <command>` in a line of code, `queue` with its subcommand, and
/// the long flags given to it. The script calls the binary as `"$YONK"`.
fn invocations(line: &str) -> Vec<(String, Vec<String>)> {
    let words: Vec<&str> = line
        .split_whitespace()
        .take_while(|w| !w.starts_with('#'))
        .collect();
    let is_yonk = |w: &str| w == "yonk" || w == "\"$YONK\"";
    let is_name = |w: &&&str| w.starts_with(|c: char| c.is_ascii_lowercase());
    let mut found = Vec::new();
    for (at, _) in words.iter().enumerate().filter(|(_, w)| is_yonk(w)) {
        let rest = &words[at + 1..];
        let depth = if rest.first() == Some(&"queue") { 2 } else { 1 };
        let sub: Vec<&str> = rest.iter().take(depth).take_while(is_name).copied().collect();
        if sub.is_empty() {
            continue; // `cargo install yonk`
        }
        let end = |w: &&&str| !is_yonk(w) && !["|", "||", "&&", ";", "--test-cmd"].contains(*w);
        let mut flags: Vec<String> = rest.iter().take_while(end).filter_map(|w| flag_of(w)).collect();
        // What follows it is a command of its own.
        if rest.iter().take_while(|w| !is_yonk(w)).any(|w| *w == "--test-cmd") {
            flags.push("--test-cmd".into());
        }
        found.push((sub.join(" "), flags));
    }
    found
}

#[test]
fn guide_commands_exist() {
    let script = read(SCRIPT).replace("\\\n", " ");
    let mut code = markdown_code(&read(GUIDE));
    code.extend(script.lines().map(str::to_string));
    let found: Vec<_> = code.iter().flat_map(|line| invocations(line)).collect();

    let mut known = subcommands("");
    assert!(known.contains("queue"), "{known:?}");
    known.extend(subcommands("queue").iter().map(|c| format!("queue {c}")));
    let mut flags: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (sub, used) in &found {
        assert!(known.contains(sub), "there is no `yonk {sub}`");
        let defined = flags.entry(sub).or_insert_with(|| defined_flags(sub));
        for flag in used {
            assert!(defined.contains(flag), "`yonk {sub}` has no {flag}");
        }
    }
    for sub in ["enqueue", "dequeue", "status", "wait", "run"] {
        let sub = format!("queue {sub}");
        assert!(flags.contains_key(sub.as_str()), "`yonk {sub}` is not shown");
    }
    // Flags the prose names on their own.
    let queue: BTreeSet<String> = ["run", "wait", "status", "pause", "recheck"]
        .iter()
        .flat_map(|c| defined_flags(&format!("queue {c}")))
        .collect();
    for flag in code.iter().filter(|c| c.starts_with("--")) {
        assert!(queue.contains(&flag_of(flag).unwrap()), "no queue command has {flag}");
    }
}

#[test]
fn invocation_parser_reads_commands_and_flags() {
    let got = |line: &str| -> Vec<String> {
        let found = invocations(line).into_iter();
        found.map(|(sub, flags)| format!("{sub} {}", flags.join(" "))).collect()
    };
    for (line, want) in [
        ("yonk queue wait --pr 1 --json # yonk who", vec!["queue wait --pr --json"]),
        ("expect 1 \"$YONK\" queue run --once --test-cmd \"npm --x\"", vec!["queue run --once --test-cmd"]),
        ("npm ci && yonk verify --base x || yonk who", vec!["verify --base", "who "]),
        ("yonk queue --remote origin", vec!["queue --remote"]),
        ("cargo install yonk", vec![]),
    ] {
        assert_eq!(got(line), want, "{line}");
    }
    let code = markdown_code("a `yonk queue\nwait` b\n> c `yonk\n> who`\n```bash\nyonk x\n```\n");
    assert_eq!(code, ["yonk x", "yonk queue wait", "yonk who"]);
    assert_eq!(without_ids("main is broken at 886292a831: x"), "main is broken at <id>: x");
}

/// `yaml` without comments and blank lines.
fn yaml_lines(yaml: &str) -> Vec<String> {
    yaml.lines()
        .map(|l| l.split("  #").next().unwrap().trim_end().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

const FORK_STEP: &str = r#"      - name: Refuse a pull request from a fork
        if: github.event.action == 'labeled' && github.event.pull_request.head.repo.full_name != github.repository
        run: |
          echo "::error::The merge queue does not take pull requests from forks."
          exit 1
"#;

#[test]
fn guide_workflow_matches_the_action() {
    let guide = read(GUIDE);
    let workflows = fences(&guide, "yaml");
    let workflow = &workflows[0];
    // Before anything is checked out or queued.
    let first = format!("    steps:\n{FORK_STEP}      - uses: actions/checkout@");
    let entry = workflow.split("\n  run:").next().unwrap();
    assert!(entry.contains(&first), "forks are not refused first:\n{entry}");
    assert!(guide.contains("never queue a pull request from a fork"));

    let example: String = read(ACTION)
        .lines()
        .skip_while(|l| *l != "#   on:")
        .take_while(|l| l.starts_with("#   "))
        .map(|l| l[4..].to_string() + "\n")
        .collect();
    let rest = workflow.replacen(FORK_STEP, "", 1);
    let rest = rest.strip_prefix("name: Yonk queue\n").expect("a name");
    // The example spells out an input that is on by default; the guide need not.
    assert!(read(ACTION).contains("`false` turns it off.\n    required: false\n    default: \"true\"\n"));
    let lines = |yaml: &str| -> Vec<String> {
        let lines = yaml_lines(yaml).into_iter();
        lines.filter(|l| l.trim() != "strict-check: true").collect()
    };
    assert_eq!(lines(rest), lines(&example));
}

/// `yaml` as a real parser reads it, all scalars as strings. `None` (skip)
/// without python3 or PyYAML.
fn parse_yaml(yaml: &str) -> Option<serde_json::Value> {
    const PARSE: &str = "import sys\ntry:\n  import yaml\nexcept ImportError:\n  sys.exit(3)\n\
        import json\nprint(json.dumps(yaml.load(sys.argv[1], yaml.BaseLoader)))";
    let out = Command::new("python3").args(["-c", PARSE, yaml]).output();
    let Some(out) = out.ok().filter(|o| o.status.code() != Some(3)) else {
        eprintln!("skipping: python3 or PyYAML is not installed");
        return None;
    };
    assert!(out.status.success(), "{}\n{yaml}", String::from_utf8_lossy(&out.stderr));
    Some(serde_json::from_slice(&out.stdout).unwrap())
}

#[test]
fn guide_own_workflow_example() {
    let guide = read(GUIDE);
    let examples = fences(&guide, "yaml");
    let [workflow, doctor, ci, queue, _approved, _pause] = &examples[..] else {
        panic!("six examples, not {}", examples.len());
    };

    // "Check your setup": run by hand, and it can only read.
    if let Some(doctor) = parse_yaml(doctor) {
        assert!(doctor["on"] == "workflow_dispatch", "{doctor}");
        assert_eq!(
            doctor["permissions"],
            serde_json::json!({"contents": "read", "pull-requests": "read"})
        );
        let steps = &doctor["jobs"]["doctor"]["steps"];
        assert_eq!(steps[1]["with"], serde_json::json!({"command": "doctor"}));
    }

    // The first workflow with two more permissions, and the other input.
    let lines = yaml_lines(workflow);
    let at = |line: &str| lines.iter().position(|l| l == line).expect(line);
    let mut want = lines[at("permissions:")..at("env:")].to_vec();
    want.push("  actions: write".into());
    want.push("  checks: read".into());
    want.extend_from_slice(&lines[at("env:")..at("jobs:")]);
    want.push("jobs:".into());
    want.extend_from_slice(&lines[at("  run:")..]);
    let command = want.pop().unwrap();
    assert!(command.starts_with("          test-command: "), "{command}");
    want.push("          test-workflow: ci.yml".into());
    assert_eq!(yaml_lines(queue), want);
    assert!(yaml_lines(ci).contains(&"  workflow_dispatch:".to_string()));

    let (Some(ci), Some(queue)) = (parse_yaml(ci), parse_yaml(queue)) else {
        return;
    };
    assert!(ci["on"].get("workflow_dispatch").is_some(), "{ci}");
    let write = "write";
    assert_eq!(
        queue["permissions"],
        serde_json::json!({
            "contents": write, "pull-requests": write, "actions": write, "checks": "read"
        })
    );
    let step = &queue["jobs"]["run"]["steps"][1];
    assert_eq!(
        step["with"],
        serde_json::json!({"command": "run", "test-workflow": "ci.yml"})
    );
    let action = parse_yaml(&read(ACTION)).unwrap();
    for (input, _) in step["with"].as_object().unwrap() {
        assert!(action["inputs"].get(input).is_some(), "{input}");
    }
}

#[test]
fn guide_starts_the_queue_after_an_approval() {
    let guide = read(GUIDE);
    let examples = fences(&guide, "yaml");
    let workflow = &examples[4];
    assert!(workflow.contains("gh workflow run yonk-queue.yml "), "{workflow}");
    let Some(workflow) = parse_yaml(workflow) else { return };
    let on = serde_json::json!({"pull_request_review": {"types": ["submitted"]}});
    assert_eq!(workflow["on"], on);
    // It runs in the pull request's own version: no right to write code.
    assert_eq!(workflow["permissions"], serde_json::json!({"actions": "write"}));
}

/// The workflow that pauses the queue gives the Action inputs that it has, has
/// the rights for all it does, and never puts the reason into a script.
#[test]
fn guide_pause_workflow() {
    let guide = read(GUIDE);
    let examples = fences(&guide, "yaml");
    let text = &examples[5];
    let Some(workflow) = parse_yaml(text) else { return };
    let choice = &workflow["on"]["workflow_dispatch"]["inputs"]["do"];
    let options = serde_json::json!(["pause", "drain", "resume"]);
    assert_eq!(choice["options"], options);
    let rights =
        serde_json::json!({"contents": "write", "pull-requests": "write", "actions": "write"});
    assert_eq!(workflow["permissions"], rights);
    let steps = workflow["jobs"]["switch"]["steps"].as_array().unwrap();
    let action = parse_yaml(&read(ACTION)).unwrap();
    for (input, _) in steps[1]["with"].as_object().unwrap() {
        assert!(action["inputs"].get(input).is_some(), "{input}");
    }
    for step in steps {
        let run = step["run"].as_str().unwrap_or_default();
        assert!(!run.contains("${{"), "{run}");
    }
}

#[test]
fn guide_names_what_the_action_has() {
    let (guide, action) = (read(GUIDE), read(ACTION));
    for input in [
        "max-batch",
        "quick-command",
        "strict-check",
        "test-timeout",
        "retries",
    ] {
        assert!(guide.contains(&format!("| `{input}` |")), "{input}");
        assert!(action.contains(&format!("\n  {input}:\n")), "{input}");
    }
    let batch = action.split("\n  max-batch:\n").nth(1).unwrap();
    assert!(batch.split("\n  strict-check:").next().unwrap().contains("default: \"8\""));
    // The guide says that these inputs do what the flags of `queue run` do.
    assert!(action.contains("--retries \"$RETRIES\""));
    assert!(action.contains("--test-timeout \"$TEST_TIMEOUT\""));

    let action = action.replace("\\`$MAIN\\`", "`main`");
    for text in [
        "In the merge queue. This comment changes when the pull request lands or is sent back.",
        "Landed on `main` by the merge queue as",
        "Sent back by the merge queue.",
        "In the merge queue, which is paused.",
        "Taken out of the merge queue:",
        "Not queued:",
    ] {
        assert!(guide.contains(text), "the guide doesn't quote: {text}");
        assert!(action.contains(text), "the Action doesn't write: {text}");
    }
}

/// The table of `--adaptive-batch` is what the queue computes from 20 pull
/// requests, with ceilings high enough not to show.
#[test]
fn guide_adaptive_batch_table_is_what_the_queue_does() {
    let guide = read(GUIDE);
    let rows: Vec<&str> = guide
        .lines()
        .skip_while(|l| !l.starts_with("| Failed, of the last 20 |"))
        .skip(2)
        .take_while(|l| l.starts_with('|'))
        .collect();
    let mut covered = Vec::new();
    for row in rows {
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        let (failed, batch, train) = (cells[1], cells[2], cells[3]);
        let number = |s: &str| s.parse::<usize>().unwrap();
        let (from, to) = match failed.split_once(' ') {
            None => (number(failed), number(failed)),
            Some((from, rest)) => {
                let to = rest.split(' ').next_back().unwrap();
                (number(from), if to == "more" { 20 } else { number(to) })
            }
        };
        for k in from..=to {
            let log: Vec<Event> = (0..20)
                .map(|pr| match pr < k {
                    true => Event::Ejected {
                        pr: pr as u64,
                        reason: "tests failed (exit status: 1)".into(),
                    },
                    false => Event::Landed {
                        prs: vec![pr as u64],
                        commit: String::new(),
                        base: String::new(),
                        yonk_version: None,
                    },
                })
                .collect();
            let got = sizes(&log, 100, 4);
            if k == 0 {
                assert_eq!((batch, train), ("`max-batch`", "N"));
                assert_eq!((got.batch, got.train), (100, 4));
            } else {
                assert_eq!((got.batch, got.train), (number(batch), number(train)), "{k}");
            }
            covered.push(k);
        }
    }
    assert_eq!(covered, (0..=20).collect::<Vec<_>>());
}

/// The command that brings the heads of squash landings works in git: it is
/// run here against a remote with a pull request.
#[test]
fn guide_fetches_the_pull_request_heads() {
    let guide = read(GUIDE);
    let section = guide
        .split_once("landings need their heads:")
        .expect("the guide says how to get the heads")
        .1;
    let command = section.split('`').nth(1).expect("a command");
    assert!(command.starts_with("git fetch origin "), "{command}");

    let tmp = TempDir::new("guide-fetch-heads");
    let sh = |script: &str| {
        let mut cmd = Command::new("bash");
        cmd.args(["-ec", script]).current_dir(tmp.path());
        let out = isolate(&mut cmd, tmp.path()).output().expect("bash runs");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{script}: {err}");
        stdout(&out).trim().to_string()
    };
    let head = sh("git init -q --bare remote && git init -q seed && cd seed
        git -c user.name=a -c user.email=a@example.com commit -q --allow-empty -m one
        git push -q ../remote HEAD:refs/pull/7/head
        git rev-parse HEAD");
    sh("git init -q clone && git -C clone remote add origin ../remote");
    sh(&format!("cd clone && {command}"));
    assert_eq!(sh(&format!("git -C clone cat-file -t {head}")), "commit");
}

#[test]
fn guide_links_resolve() {
    let guide = read(GUIDE);
    let dir = repo_root().join("docs/guides");
    let links: Vec<&str> = guide
        .split("](")
        .skip(1)
        .filter_map(|l| l.split(')').next())
        .collect();
    assert!(links.contains(&"merge-queue.sh"), "{links:?}");
    for link in links.iter().filter(|l| !l.contains("://")) {
        let (file, anchor) = link.split_once('#').unwrap_or((link, ""));
        let text = std::fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{link}: {e}"));
        let heading = |l: &str| {
            let title = l.trim_start_matches('#').trim().to_lowercase();
            l.starts_with('#') && title.replace('`', "").replace(' ', "-") == anchor
        };
        assert!(anchor.is_empty() || text.lines().any(heading), "{link}");
    }
}
