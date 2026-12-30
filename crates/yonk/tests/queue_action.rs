//! The queue Action (`action/queue/action.yml`): its scripts, run as GitHub
//! runs them (bash, the inputs only in the environment) with the real `yonk`
//! against a local bare remote, and the example workflow in its header. The
//! comments go through the real `gh` to a fake GitHub API on 127.0.0.1. No
//! network.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use test_support::TempDir;

const YONK: &str = env!("CARGO_BIN_EXE_yonk");

fn action() -> String {
    let path = test_support::manifest_dir().join("../../action/queue/action.yml");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The lines nested under the first line that is `key` (trimmed), dedented.
fn block(text: &str, key: &str) -> String {
    let mut lines = text.lines().skip_while(|l| l.trim() != key);
    let outer = indent(lines.next().unwrap_or_else(|| panic!("no `{key}`")));
    let body: Vec<&str> = lines
        .take_while(|l| l.trim().is_empty() || indent(l) > outer)
        .collect();
    let first = body.iter().find(|l| !l.trim().is_empty());
    let cut = indent(first.unwrap_or_else(|| panic!("`{key}` is empty")));
    body.iter()
        .map(|l| l.get(cut..).unwrap_or("").to_string() + "\n")
        .collect()
}

const QUEUE: &str = "- name: yonk queue";
const COMMENT: &str = "- name: Comment on the pull requests";

/// The environment of `step` for these inputs (the others get their defaults)
/// and this output of the queue step.
fn step_env(step: &str, inputs: &[(&str, &str)], before: &str) -> Vec<(String, String)> {
    let declared = block(&action(), "inputs:");
    let value = |expr: &str| {
        match expr {
            "${{ steps.install.outputs.bin }}" => return YONK.to_string(),
            "${{ steps.queue.outputs.before }}" | "${{ steps.mark.outputs.before }}" => {
                return before.to_string()
            }
            // A test that needs it sets `OUT` itself.
            "${{ steps.queue.outputs.out }}" => return String::new(),
            _ => {}
        }
        // Only in a trial; a test of one sets them itself.
        if expr.starts_with("${{ steps.trial.outputs.") {
            return String::new();
        }
        if let Some(file) = expr.strip_prefix("${{ github.action_path }}/") {
            let script = test_support::manifest_dir()
                .join("../../action/queue")
                .join(file);
            return script.to_str().unwrap().to_string();
        }
        // The one condition: the token, only with `test-workflow`.
        let mut expr = expr;
        if expr == "${{ inputs.test-workflow != '' && inputs.token || '' }}" {
            if !inputs
                .iter()
                .any(|(k, v)| *k == "test-workflow" && !v.is_empty())
            {
                return String::new();
            }
            expr = "${{ inputs.token }}";
        }
        let name = expr
            .strip_prefix("${{ inputs.")
            .and_then(|e| e.strip_suffix(" }}"))
            .unwrap_or_else(|| panic!("unexpected expression: {expr}"));
        if let Some((_, v)) = inputs.iter().find(|(k, _)| *k == name) {
            return v.to_string();
        }
        // By default from the event, and there is none here.
        if ["base", "event", "title"].contains(&name) {
            return String::new();
        }
        let input = block(&declared, &format!("{name}:"));
        let default = input.lines().find_map(|l| l.strip_prefix("default: "));
        let default = default.unwrap_or_default().trim_matches('"');
        assert!(!default.contains("${{"), "pass the input `{name}`");
        default.to_string()
    };
    block(&block(&action(), step), "env:")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split_once(": ").expect("NAME: value"))
        .map(|(name, expr)| (name.to_string(), value(expr)))
        .collect()
}

fn hermetic(cmd: &mut Command) -> &mut Command {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
}

/// A clone whose `origin` is a local bare repository with `main`, and the
/// head of a pull request that is not merged.
struct Fixture {
    tmp: TempDir,
    head: String,
}

impl Fixture {
    fn new() -> Fixture {
        let tmp = TempDir::new("queue-action");
        std::fs::create_dir(tmp.join("clone")).unwrap();
        let mut f = Fixture {
            tmp,
            head: String::new(),
        };
        f.git(&["init", "-q", "--bare", "-b", "main", "../origin.git"]);
        f.git(&["init", "-q", "-b", "main"]);
        f.git(&["remote", "add", "origin", "../origin.git"]);
        f.commit("base.txt");
        f.git(&["push", "-q", "origin", "main"]);
        f.git(&["checkout", "-q", "-b", "pr"]);
        f.head = f.commit("one.txt");
        f
    }

    fn clone_dir(&self) -> PathBuf {
        self.tmp.join("clone")
    }

    fn git(&self, args: &[&str]) -> String {
        let mut cmd = Command::new("git");
        ok(&hermetic(cmd.arg("-C").arg(self.clone_dir()).args(args))
            .output()
            .expect("git runs"))
    }

    fn commit(&self, file: &str) -> String {
        std::fs::write(self.clone_dir().join(file), "x\n").unwrap();
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", file]);
        self.git(&["rev-parse", "HEAD"]).trim().to_string()
    }

    /// Run the Action's queue step with these inputs.
    fn action(&self, inputs: &[(&str, &str)]) -> Output {
        std::fs::write(self.output_file(), "").unwrap();
        self.step(QUEUE, inputs, "", &[])
    }

    fn output_file(&self) -> PathBuf {
        self.tmp.join("output")
    }

    /// The queue step's output `before`; empty if it set none.
    fn before(&self) -> String {
        self.output("before=")
    }

    /// The queue step's output `out`; empty if it set none.
    fn out(&self) -> String {
        self.output("out=")
    }

    fn output(&self, key: &str) -> String {
        let text = std::fs::read_to_string(self.output_file()).unwrap();
        let last = text.lines().rev().find_map(|l| l.strip_prefix(key));
        last.unwrap_or_default().to_string()
    }

    fn step(
        &self,
        step: &str,
        inputs: &[(&str, &str)],
        before: &str,
        env: &[(&str, &str)],
    ) -> Output {
        let script = self.tmp.join("step.sh");
        std::fs::write(&script, block(&block(&action(), step), "run: |")).unwrap();
        // How GitHub runs `shell: bash`.
        let mut cmd = Command::new("bash");
        cmd.args(["--noprofile", "--norc", "-eo", "pipefail"])
            .arg(&script)
            .current_dir(self.clone_dir());
        hermetic(&mut cmd)
            .env("HOME", self.tmp.path())
            .env("GITHUB_OUTPUT", self.output_file())
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .envs(step_env(step, inputs, before))
            .envs(env.iter().copied())
            .output()
            .expect("bash runs")
    }

    fn enqueue(&self, pr: &str) {
        ok(&self.action(&[("command", "enqueue"), ("pr", pr), ("head", &self.head)]));
    }

    fn dequeue(&self, pr: &str) -> Output {
        self.action(&[("command", "dequeue"), ("pr", pr), ("head", &self.head)])
    }

    /// What the workflow runs when pull request `pr` gets this event.
    fn event(&self, pr: &str, event: &str, base: &str) -> Output {
        self.action(&[
            ("command", "dequeue"),
            ("pr", pr),
            ("head", &self.head),
            ("event", event),
            ("base", base),
        ])
    }

    /// The Action's `run`, with tests that pass.
    fn drain(&self) -> String {
        ok(&self.drain_output())
    }

    fn drain_output(&self) -> Output {
        self.action(&[
            ("command", "run"),
            ("pr", ""),
            ("head", ""),
            ("test-command", "true"),
        ])
    }

    fn main(&self) -> String {
        self.git(&["ls-remote", "origin", "refs/heads/main"])
    }

    /// The numbers of the queued pull requests, from the remote's queue ref.
    fn queued(&self) -> Vec<u64> {
        let mut cmd = Command::new(YONK);
        cmd.args(["queue", "--remote", "origin", "status", "--json"])
            .current_dir(self.clone_dir());
        let out = ok(&hermetic(&mut cmd).output().unwrap());
        let status: serde_json::Value = serde_json::from_str(&out).unwrap();
        let entries = status["entries"].as_array().unwrap();
        entries.iter().map(|e| e["pr"].as_u64().unwrap()).collect()
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[track_caller]
fn ok(out: &Output) -> String {
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout.clone()).unwrap()
}

#[test]
fn enqueue_then_dequeue_empties_the_queue() {
    let f = Fixture::new();
    f.enqueue("1");
    assert_eq!(f.queued(), [1]);
    assert_eq!(ok(&f.dequeue("1")), "dequeued #1\n");
    assert!(f.queued().is_empty());
}

#[test]
fn dequeue_of_a_pull_request_that_is_not_queued_succeeds() {
    let f = Fixture::new();
    // No queue yet, then a queue that holds another pull request.
    for queued in [&[][..], &[1]] {
        if !queued.is_empty() {
            f.enqueue("1");
        }
        let out = f.dequeue("7");
        ok(&out);
        assert!(stderr(&out).contains("#7 is not queued"), "{out:?}");
        assert_eq!(f.queued(), queued);
    }
}

#[test]
fn dequeue_of_a_pull_request_that_landed_succeeds() {
    let f = Fixture::new();
    f.enqueue("1");
    let run = f.action(&[
        ("command", "run"),
        ("pr", ""),
        ("head", ""),
        ("test-command", "true"),
    ]);
    assert!(ok(&run).contains("landed #1"), "{run:?}");
    let main = f.git(&["ls-remote", "origin", "refs/heads/main"]);
    ok(&f.dequeue("1"));
    assert!(f.queued().is_empty());
    assert_eq!(f.git(&["ls-remote", "origin", "refs/heads/main"]), main);
}

/// New commits, or a new base branch, on a queued pull request: neither the
/// old commit nor the new one lands.
#[test]
fn new_commits_or_a_new_base_take_it_out_of_the_queue() {
    for (event, base, why) in [
        ("synchronize", "main", "commits"),
        ("edited", "release", "base"),
    ] {
        let f = Fixture::new();
        let main = f.main();
        f.git(&["push", "-q", "origin", "HEAD:refs/pull/1/head"]);
        f.enqueue("1");
        assert_eq!(f.queued(), [1]);
        f.commit("fix.txt");
        f.git(&["push", "-q", "origin", "HEAD:refs/pull/1/head"]);

        ok(&f.event("1", event, base));
        assert_eq!(f.out(), why);
        assert!(f.queued().is_empty(), "{event}");
        let run = f.drain();
        assert!(!run.contains("landed"), "{event}: {run}");
        assert_eq!(f.main(), main, "{event}");
        assert!(f.queued().is_empty(), "{event}");
    }
}

#[test]
fn a_pull_request_with_another_base_is_never_queued() {
    let f = Fixture::new();
    let label = |base: &str| {
        f.action(&[
            ("command", "enqueue"),
            ("pr", "1"),
            ("head", &f.head),
            ("base", base),
        ])
    };
    // Not queued yet, then already queued.
    for queued in [false, true] {
        if queued {
            f.enqueue("1");
            assert_eq!(f.queued(), [1]);
        }
        // Failing skips the `run` job.
        let out = label("release");
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert_eq!(f.out(), "refused");
        assert!(f.queued().is_empty(), "queued before: {queued}");
    }
    for base in ["main", ""] {
        ok(&label(base));
        assert_eq!(f.out(), "", "base `{base}`");
        assert_eq!(f.queued(), [1], "base `{base}`");
        ok(&f.dequeue("1"));
        assert_eq!(f.out(), "", "nobody has to be told");
    }
}

#[test]
fn events_on_a_pull_request_that_is_not_queued_change_nothing() {
    let f = Fixture::new();
    f.enqueue("1");
    assert!(f.drain().contains("landed #1"));
    f.enqueue("2");
    let main = f.main();
    // #1 has landed, #7 never was in the queue.
    for pr in ["1", "7"] {
        for (event, base) in [("synchronize", "main"), ("edited", "release")] {
            ok(&f.event(pr, event, base));
            assert_eq!(f.out(), "", "#{pr} {event}");
            assert_eq!(f.queued(), [2], "#{pr} {event}");
            assert_eq!(f.main(), main, "#{pr} {event}");
        }
    }
}

#[test]
fn dequeue_fails_on_any_other_error() {
    let f = Fixture::new();
    f.enqueue("1");
    for pr in ["", "x"] {
        assert!(!f.dequeue(pr).status.success(), "pr `{pr}`");
    }
    // The queue can be read but not written.
    let hook = f.tmp.join("origin.git/hooks/pre-receive");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    for event in ["", "synchronize"] {
        let out = f.event("1", event, "main");
        assert!(!out.status.success(), "{out:?}");
        assert_eq!(f.out(), "", "it is still queued");
    }
    std::fs::remove_file(&hook).unwrap();
    assert_eq!(f.queued(), [1]);

    // The remote is gone: for a queued pull request and an unknown one.
    std::fs::remove_dir_all(f.tmp.join("origin.git")).unwrap();
    for pr in ["1", "7"] {
        let out = f.dequeue(pr);
        assert!(!out.status.success(), "{out:?}");
        assert!(!stderr(&out).contains("is not queued"), "{out:?}");
    }
}

#[test]
fn hostile_branch_names_in_the_inputs_run_nothing() {
    let f = Fixture::new();
    let mark = f.tmp.join("pwned");
    let touch = format!("touch${{IFS}}{}", mark.display());
    let names = [
        format!("$({touch})"),
        format!("`{touch}`"),
        format!("x;{touch};"),
        format!("x\";{touch};\""),
        format!("x';{touch};'"),
        format!("x\n{touch}\n"),
        format!("--upload-pack={touch}"),
    ];
    for name in &names {
        for command in ["enqueue", "dequeue", "status"] {
            for input in ["pr", "head", "main", "base", "event"] {
                let mut inputs = vec![("command", command), ("pr", "1"), ("head", &f.head)];
                inputs.retain(|(k, _)| *k != input);
                inputs.push((input, name));
                f.action(&inputs);
                assert!(!mark.exists(), "{command} ran {input} `{name}`");
            }
        }
        f.action(&[("command", name), ("pr", "1"), ("head", &f.head)]);
        assert!(!mark.exists(), "ran the command `{name}`");
    }
    // The payload is one that works when a shell does see it.
    let shell = Command::new("bash").args(["-c", &names[0]]).status();
    shell.unwrap();
    assert!(mark.exists());
}

/// The arguments of the last `yonk` call when the queue step runs with these
/// inputs, from a stand-in for `yonk` that only writes them down.
fn yonk_args(f: &Fixture, inputs: &[(&str, &str)]) -> Vec<String> {
    use std::os::unix::fs::PermissionsExt;
    let (fake, log) = (f.tmp.join("fake-yonk"), f.tmp.join("args"));
    // Its `--help` names the flags the Action looks for.
    let script = "#!/bin/sh\ncase \"$*\" in *--help) echo '--parallel --adaptive-batch' ;; esac\n\
                  printf '%s\\0' \"$@\" > \"$ARGS_LOG\"\n";
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let env = [
        ("YONK", fake.to_str().unwrap()),
        ("ARGS_LOG", log.to_str().unwrap()),
    ];
    ok(&f.step(QUEUE, inputs, "", &env));
    let args = std::fs::read_to_string(&log).unwrap();
    args.split_terminator('\0').map(str::to_string).collect()
}

#[test]
fn test_timeout_and_retries_reach_yonk_as_flags_of_run() {
    let f = Fixture::new();
    let queue = ["queue", "--remote", "origin", "--main", "main"];
    let hostile = "1 $(touch pwned) `touch pwned`; touch pwned #'\" *";
    for (timeout, retries, flags) in [
        ("", "", &[][..]),
        ("600", "", &["--test-timeout", "600"]),
        ("", "0", &["--retries", "0"]),
        ("600", "3", &["--test-timeout", "600", "--retries", "3"]),
        (
            hostile,
            hostile,
            &["--test-timeout", hostile, "--retries", hostile],
        ),
    ] {
        let mut inputs = vec![
            ("command", "run"),
            ("pr", ""),
            ("head", ""),
            ("test-timeout", timeout),
            ("retries", retries),
        ];
        let run = [
            &queue[..],
            &["run", "--max-batch", "8"],
            flags,
            &["--strict-check"],
        ]
        .concat();
        assert_eq!(yonk_args(&f, &inputs), run);
        // The other commands don't take them.
        inputs[0].1 = "status";
        assert_eq!(yonk_args(&f, &inputs), [&queue[..], &["status"]].concat());
    }
    assert!(!f.clone_dir().join("pwned").exists());
}

#[test]
fn parallel_and_adaptive_batch_reach_yonk_only_when_turned_on() {
    let f = Fixture::new();
    let queue = ["queue", "--remote", "origin", "--main", "main"];
    let hostile = "2 $(touch pwned); touch pwned #'\" *";
    for (parallel, adaptive, flags) in [
        // The defaults, and an empty value, add nothing.
        ("1", "false", &[][..]),
        ("", "", &[]),
        ("4", "false", &["--parallel", "4"]),
        ("1", "true", &["--adaptive-batch"]),
        ("4", "true", &["--parallel", "4", "--adaptive-batch"]),
        (hostile, "yes", &["--parallel", hostile]),
    ] {
        let inputs = [
            ("command", "run"),
            ("pr", ""),
            ("head", ""),
            ("parallel", parallel),
            ("adaptive-batch", adaptive),
        ];
        let run = [
            &queue[..],
            &["run", "--max-batch", "8", "--strict-check"],
            flags,
        ]
        .concat();
        assert_eq!(yonk_args(&f, &inputs), run, "{parallel} {adaptive}");
    }
    assert!(!f.clone_dir().join("pwned").exists());
}

#[test]
fn parallel_is_off_by_default() {
    let declared = block(&action(), "inputs:");
    for (input, default) in [("parallel", "\"1\""), ("adaptive-batch", "\"false\"")] {
        let input = block(&declared, &format!("{input}:"));
        assert!(input.contains(&format!("default: {default}\n")), "{input}");
    }
}

/// A release from before the flags runs the queue one batch at a time, with a
/// warning, instead of failing on an unknown flag.
#[test]
fn a_release_without_parallel_still_runs_the_queue() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let (fake, log) = (f.tmp.join("old-yonk"), f.tmp.join("args"));
    std::fs::write(&fake, "#!/bin/sh\nprintf '%s ' \"$@\" > \"$ARGS_LOG\"\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let env = [
        ("YONK", fake.to_str().unwrap()),
        ("ARGS_LOG", log.to_str().unwrap()),
    ];
    let inputs = [
        ("command", "run"),
        ("pr", ""),
        ("head", ""),
        ("parallel", "4"),
        ("adaptive-batch", "true"),
    ];
    let out = ok(&f.step(QUEUE, &inputs, "", &env));
    assert!(out.contains("::warning title=yonk::"), "{out}");
    let args = std::fs::read_to_string(&log).unwrap();
    assert!(args.contains(" run "), "{args}");
    assert!(!args.contains("--parallel"), "{args}");
    assert!(!args.contains("--adaptive-batch"), "{args}");
}

/// With the real `yonk`: two batches at once, each with its own slot.
#[test]
fn a_parallel_run_of_the_action_lands_and_gives_each_batch_a_slot() {
    let f = Fixture::new();
    f.git(&["checkout", "-q", "-b", "pr2", "main"]);
    let two = f.commit("two.txt");
    for (pr, head) in [("1", f.head.as_str()), ("2", two.as_str())] {
        ok(&f.action(&[("command", "enqueue"), ("pr", pr), ("head", head)]));
    }
    let seen = f.tmp.join("slots");
    // Each waits until both have started, for at most 60 s.
    let test = format!(
        "echo \"$YONK_QUEUE_SLOT\" >> '{0}'; i=0; \
         while [ \"$(wc -l < '{0}')\" -lt 2 ]; do i=$((i+1)); [ $i -lt 600 ] || exit 1; sleep 0.1; done",
        seen.display()
    );
    ok(&f.action(&[
        ("command", "run"),
        ("pr", ""),
        ("head", ""),
        ("max-batch", "1"),
        ("parallel", "2"),
        ("retries", "0"),
        ("test-command", &test),
    ]));
    let mut slots: Vec<String> = std::fs::read_to_string(&seen)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    slots.sort();
    assert_eq!(slots, ["0", "1"]);
    f.git(&["fetch", "-q", "origin", "main"]);
    let files = f.git(&["ls-tree", "--name-only", "origin/main"]);
    assert!(files.contains("one.txt") && files.contains("two.txt"), "{files}");
}

#[test]
fn test_timeout_stops_a_test_command_that_hangs() {
    let f = Fixture::new();
    f.enqueue("1");
    let start = std::time::Instant::now();
    let run = f.action(&[
        ("command", "run"),
        ("pr", ""),
        ("head", ""),
        // Only the pull request hangs, not main without it.
        ("test-command", "if [ -e one.txt ]; then sleep 300; fi"),
        ("test-timeout", "1"),
        ("retries", "0"),
    ]);
    assert!(start.elapsed().as_secs() < 120, "{run:?}");
    assert!(!ok(&run).contains("landed #1"), "{run:?}");
    assert!(f.queued().is_empty(), "sent back: {run:?}");
}

#[test]
fn values_reach_the_scripts_through_the_environment_only() {
    let text = action();
    for step in ["- name: Install yonk", QUEUE, COMMENT] {
        let script = block(&block(&text, step), "run: |");
        assert!(!script.contains("${{"), "{step}:\n{script}");
    }
}

/// The example workflow in the file's header, without the `#   ` margin.
fn example() -> String {
    action()
        .lines()
        .take_while(|l| l.starts_with('#'))
        .skip_while(|l| *l != "#   on:")
        .take_while(|l| l.starts_with("#   "))
        .map(|l| l[4..].to_string() + "\n")
        .collect()
}

/// Comments after a key would hide it from `block`.
fn example_without_comments() -> String {
    example()
        .lines()
        .map(|l| l.split("  #").next().unwrap().trim_end().to_string() + "\n")
        .collect()
}

/// The value of `key: value` directly in `block`; a ` # comment` is cut off.
fn value<'a>(block: &'a str, key: &str) -> &'a str {
    block
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(": "))
        .map(|v| v.split(" #").next().unwrap().trim())
        .unwrap_or_else(|| panic!("no `{key}` in:\n{block}"))
}

/// The steps of a job that use this Action: `(if, command, inputs)`.
fn queue_steps(job: &str) -> Vec<(Option<String>, String, String)> {
    let steps = "\n".to_string() + &block(job, "steps:");
    steps
        .split("\n- ")
        .filter(|s| s.contains("uses: kaiserarg/yonk/action/queue@"))
        .map(|s| {
            let with = block(s, "with:");
            let cond = s.strip_prefix("if: ").and_then(|s| s.lines().next());
            let command = value(&with, "command").to_string();
            (cond.map(str::to_string), command, with)
        })
        .collect()
}

#[test]
fn example_workflow_runs_the_right_command_for_each_event() {
    let wf = example_without_comments();
    let on = block(&wf, "on:");
    let pr = block(&on, "pull_request_target:");
    assert_eq!(
        value(&pr, "types"),
        "[labeled, unlabeled, closed, synchronize, edited]"
    );
    assert!(on.contains("push:") && on.contains("workflow_dispatch:"));
    let permissions = block(&wf, "permissions:");
    assert_eq!(value(&permissions, "contents"), "write");
    assert_eq!(value(&permissions, "pull-requests"), "write");
    // A group for the whole workflow would make a dequeue wait for the tests,
    // and an event for another label would replace one that is waiting.
    assert!(!wf.lines().any(|l| l.starts_with("concurrency")), "{wf}");

    // Only the `queue` label counts; `closed` has no label. New commits and a
    // new base start the job only if the pull request has the label.
    let entry = block(&wf, "entry:");
    assert_eq!(
        value(&entry, "if"),
        "inputs.pr != '' || github.event.action == 'closed' || github.event.label.name == 'queue' \
         || ((github.event.action == 'synchronize' \
         || (github.event.action == 'edited' && github.event.changes.base)) \
         && contains(github.event.pull_request.labels.*.name, 'queue'))"
    );
    // Events of one pull request keep their order.
    assert_eq!(
        value(&entry, "concurrency"),
        "yonk-queue-pr-${{ github.event.pull_request.number || inputs.pr }}"
    );
    let steps = queue_steps(&entry);
    let got: Vec<_> = steps
        .iter()
        .map(|(cond, command, _)| (cond.as_deref().unwrap_or(""), command.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            // With the App, the label queues nothing: its dispatch does.
            (
                "(env.YONK_APP == 'true' && inputs.pr != '') || (env.YONK_APP != 'true' && github.event.action == 'labeled')",
                "enqueue"
            ),
            (
                "github.event_name == 'pull_request_target' && github.event.action != 'labeled'",
                "dequeue"
            ),
        ]
    );
    for ((_, _, with), pr) in steps.iter().zip([
        "${{ github.event.pull_request.number || inputs.pr }}",
        "${{ github.event.pull_request.number }}",
    ]) {
        assert_eq!(value(with, "pr"), pr);
    }
    assert_eq!(value(&block(&wf, "env:"), "YONK_APP"), "'false'");

    // `entry` is skipped on a push, so `run` must not need its success.
    let run = block(&wf, "run:");
    assert_eq!(value(&run, "needs"), "entry");
    assert_eq!(value(&run, "concurrency"), "yonk-queue");
    assert_eq!(
        value(&run, "if"),
        "${{ !failure() && !cancelled() && (github.event_name != 'pull_request_target' \
         || (github.event.action == 'labeled' && github.event.label.name == 'queue')) }}"
    );
    let steps = queue_steps(&run);
    assert_eq!(steps.len(), 1);
    assert_eq!((&steps[0].0, steps[0].1.as_str()), (&None, "run"));
}

/// The example is YAML inside comments: every job checks the repository out
/// before it uses the Action.
#[test]
fn example_workflow_checks_out_the_whole_history() {
    let wf = example();
    let jobs = block(&wf, "jobs:");
    assert_eq!(jobs.matches("uses: actions/checkout@").count(), 2);
    assert_eq!(jobs.matches("fetch-depth: 0").count(), 2);
}

/// A fixture with two queued pull requests that merge cleanly and break each
/// other: #1 renames `total`, #2 calls it from a new file.
fn clashing_pair() -> Fixture {
    let mut f = Fixture::new();
    let write = |f: &Fixture, file: &str, text: &str| {
        std::fs::write(f.clone_dir().join(file), text).unwrap();
        f.git(&["add", "-A"]);
        f.git(&["commit", "-q", "-m", file]);
        f.git(&["rev-parse", "HEAD"]).trim().to_string()
    };
    let lib = "export function total(xs: number[]): number {\n  return xs.length;\n}\n";
    let caller = "import { total } from \"./lib\";\n\n\
                  export function report() {\n  return total([1]);\n}\n";
    f.git(&["checkout", "-q", "main"]);
    write(&f, "lib.ts", lib);
    f.git(&["push", "-q", "origin", "main"]);
    for (pr, file, text) in [
        ("1", "lib.ts", lib.replace("total", "sum")),
        ("2", "report.ts", caller.to_string()),
    ] {
        f.git(&["checkout", "-q", "-b", &format!("pr{pr}"), "main"]);
        f.head = write(&f, file, &text);
        f.enqueue(pr);
    }
    f
}

/// The test command passes on both, so only the check can tell. The example's
/// value is read from the header of the Action's file.
#[test]
fn strict_check_is_on_by_default_and_in_the_example() {
    let steps = queue_steps(&block(&example_without_comments(), "run:"));
    let in_example = value(&steps[0].2, "strict-check");
    assert_eq!(in_example, "true");
    for (strict, lands) in [
        (None, false),
        (Some(in_example), false),
        (Some("false"), true),
    ] {
        let f = clashing_pair();
        let mut inputs = vec![
            ("command", "run"),
            ("pr", ""),
            ("head", ""),
            ("test-command", "true"),
        ];
        inputs.extend(strict.map(|v| ("strict-check", v)));
        let out = ok(&f.action(&inputs));
        // Without the check they land together, as one tested batch.
        let landed = if lands {
            "landed #1 #2 as "
        } else {
            "landed #1 as "
        };
        assert!(out.contains(landed), "{strict:?}: {out}");
        let ejected = out
            .lines()
            .find(|l| l.starts_with("ejected #2: yonk check"));
        assert_eq!(ejected.is_none(), lands, "{strict:?}: {out}");
        assert!(ejected.is_none_or(|l| l.contains("total")), "{out}");
        assert!(f.queued().is_empty(), "{strict:?}: {out}");
        // What is on main: the rename, and the call that it breaks or not.
        f.git(&["fetch", "-q", "origin", "main"]);
        let main = f.git(&["ls-tree", "--name-only", "FETCH_HEAD"]);
        assert_eq!(main.contains("report.ts"), lands, "{strict:?}: {main}");
        assert!(f
            .git(&["show", "FETCH_HEAD:lib.ts"])
            .contains("function sum("));
    }
}

const TOKEN: &str = "ghs_secretToken123";

/// What the fake GitHub knows about a pull request.
#[derive(Clone, Default)]
struct Pr {
    labels: Vec<String>,
    comments: Vec<String>,
    /// The head on GitHub.
    head: String,
    closed: bool,
    /// GitHub refuses to close it.
    locked: bool,
    /// How often closing it was asked for.
    closes: u32,
}

type Prs = Arc<Mutex<BTreeMap<u64, Pr>>>;

/// Answers one GraphQL request of `comment.sh`. Ids are `<kind>_<pr>_<rest>`.
fn answer(prs: &mut BTreeMap<u64, Pr>, request: &Value) -> Value {
    let query = request["query"].as_str().expect("a query");
    let vars = &request["variables"];
    let number = || -> u64 {
        let id = vars["id"].as_str().expect("an id");
        id.split('_').nth(1).unwrap().parse().unwrap()
    };
    let body = || vars["body"].as_str().expect("a body").to_string();
    if query.contains("addComment") {
        let n = number();
        let comments = &mut prs.get_mut(&n).unwrap().comments;
        comments.push(body());
        let id = format!("IC_{n}_{}", comments.len() - 1);
        return json!({"data": {"addComment": {"commentEdge": {"node": {"id": id}}}}});
    } else if query.contains("closePullRequest") {
        let pr = prs.get_mut(&number()).unwrap();
        pr.closes += 1;
        if pr.locked {
            return json!({"errors": [{"message": "Resource not accessible by integration"}]});
        }
        pr.closed = true;
    } else if query.contains("headRefOid") {
        let n = vars["pr"].as_u64().expect("a number");
        let pr = &prs[&n];
        let state = if pr.closed { "CLOSED" } else { "OPEN" };
        return json!({"data": {"repository": {"pullRequest": {
            "id": format!("PR_{n}"), "state": state, "headRefOid": pr.head,
        }}}});
    } else if query.contains("updateIssueComment") {
        let at: usize = vars["id"]
            .as_str()
            .unwrap()
            .split('_')
            .nth(2)
            .unwrap()
            .parse()
            .unwrap();
        prs.get_mut(&number()).unwrap().comments[at] = body();
    } else if query.contains("removeLabelsFromLabelable") {
        let gone = vars["labels"].as_array().unwrap();
        let labels = &mut prs.get_mut(&number()).unwrap().labels;
        labels.retain(|l| !gone.contains(&json!(format!("LA_{l}"))));
    } else {
        let n = vars["pr"].as_u64().expect("a number");
        let pr = &prs[&n];
        let labels = pr.labels.iter();
        let labels: Vec<Value> = labels
            .map(|l| json!({"id": format!("LA_{l}"), "name": l}))
            .collect();
        let comments = pr.comments.iter().enumerate();
        let comments: Vec<Value> = comments
            .map(|(i, c)| json!({"id": format!("IC_{n}_{i}"), "body": c, "viewerDidAuthor": true}))
            .collect();
        return json!({"data": {"repository": {"pullRequest": {
            "id": format!("PR_{n}"),
            "labels": {"nodes": labels},
            "comments": {
                "nodes": comments,
                "pageInfo": {"hasNextPage": false, "endCursor": null},
            },
        }}}});
    }
    json!({"data": {}})
}

/// Reads one HTTP request, with a counted or a chunked body.
fn read_request(stream: &TcpStream) -> Option<Value> {
    let mut r = BufReader::new(stream);
    let (mut length, mut chunked, mut authorized) = (0, false, false);
    loop {
        let mut line = String::new();
        r.read_line(&mut line).ok().filter(|n| *n > 0)?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(": ").unwrap_or((line, ""));
        match name.to_ascii_lowercase().as_str() {
            "authorization" => authorized = value == format!("token {TOKEN}"),
            "content-length" => length = value.parse().unwrap(),
            "transfer-encoding" => chunked = value == "chunked",
            _ => {}
        }
    }
    assert!(authorized, "a request without the token");
    let mut body = Vec::new();
    while chunked {
        let mut line = String::new();
        r.read_line(&mut line).ok()?;
        let size = usize::from_str_radix(line.trim_end(), 16).unwrap();
        let mut chunk = vec![0; size + 2];
        r.read_exact(&mut chunk).ok()?;
        body.extend_from_slice(&chunk[..size]);
        chunked = size > 0;
    }
    if body.is_empty() {
        body.resize(length, 0);
        r.read_exact(&mut body).ok()?;
    }
    Some(serde_json::from_slice(&body).expect("valid JSON"))
}

/// The Action on a repository whose pull requests are on a fake GitHub.
struct GitHub {
    f: Fixture,
    url: String,
    prs: Prs,
}

impl GitHub {
    /// None (skip) without `gh`; GitHub's own runners must have it.
    fn new() -> Option<GitHub> {
        if Command::new("gh").arg("--version").output().is_err() {
            let hosted = std::env::var("RUNNER_ENVIRONMENT").is_ok_and(|v| v == "github-hosted");
            assert!(!hosted, "gh is missing on a GitHub runner");
            eprintln!("skipping: gh is not installed");
            return None;
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/graphql", listener.local_addr().unwrap());
        let prs = Prs::default();
        let shared = Arc::clone(&prs);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let Some(request) = read_request(&stream) else {
                    continue;
                };
                let body = answer(&mut shared.lock().unwrap(), &request).to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let f = Fixture::new();
        Some(GitHub { f, url, prs })
    }

    /// Run the Action as the runner does: the queue step, then the comment
    /// step if its `if` holds. Returns the queue step's result and what the
    /// comment step printed.
    fn run(&self, inputs: &[(&str, &str)]) -> (Output, String) {
        let queue = self.f.action(inputs);
        let (before, why) = (self.f.before(), self.f.out());
        assert_eq!(
            value(&block(&action(), COMMENT), "if"),
            "${{ always() && ((inputs.command == 'enqueue' && steps.queue.outcome == 'success') \
             || (inputs.command == 'run' && inputs.watch-only == 'false' \
             && steps.queue.outputs.before != '') \
             || (inputs.command != 'run' && steps.queue.outputs.out != '')) }}"
        );
        let command = inputs.iter().find(|(k, _)| *k == "command").unwrap().1;
        let comments = match command {
            "run" => !before.is_empty(),
            "enqueue" if queue.status.success() => true,
            _ => !why.is_empty(),
        };
        if !comments {
            return (queue, String::new());
        }
        (queue, self.comment(inputs, &before, &why))
    }

    /// Run the comment step after a queue step with the outputs `before` and
    /// `out`: it always succeeds and never shows the token.
    fn comment(&self, inputs: &[(&str, &str)], before: &str, why: &str) -> String {
        let mut inputs = inputs.to_vec();
        inputs.extend([("token", TOKEN), ("pr", ""), ("head", "")]);
        let env = [
            ("GITHUB_REPOSITORY", "o/r"),
            ("GITHUB_GRAPHQL_URL", self.url.as_str()),
            ("NO_PROXY", "127.0.0.1"),
            ("OUT", why),
        ];
        let out = self.f.step(COMMENT, &inputs, before, &env);
        let log = ok(&out) + &stderr(&out);
        assert!(!log.contains(TOKEN), "{log}");
        log
    }

    /// Somebody adds the `queue` label to pull request `n` at `head`.
    fn label(&self, n: u64, head: &str) {
        let mut prs = self.prs.lock().unwrap();
        let pr = prs.entry(n).or_default();
        pr.labels = vec!["bug".into(), "queue".into()];
        pr.head = head.to_string();
        drop(prs);
        let pr = n.to_string();
        let (out, log) = self.run(&[("command", "enqueue"), ("pr", &pr), ("head", head)]);
        ok(&out);
        assert!(!log.contains("::warning"), "{log}");
    }

    /// Pull request `n`, whose base is now `base`, gets `event`. Without the
    /// label the workflow would not even start.
    fn event(&self, n: u64, event: &str, base: &str) {
        let pr = n.to_string();
        let (out, log) = self.run(&[
            ("command", "dequeue"),
            ("pr", &pr),
            ("head", ""),
            ("event", event),
            ("base", base),
        ]);
        ok(&out);
        assert!(!log.contains("::warning"), "{log}");
    }

    /// The `run` job, with this test command.
    fn drain(&self, test: &str) -> Output {
        let (out, log) = self.run(&[
            ("command", "run"),
            ("pr", ""),
            ("head", ""),
            ("test-command", test),
        ]);
        assert!(!log.contains("::warning"), "{log}");
        out
    }

    fn pr(&self, n: u64) -> Pr {
        self.prs.lock().unwrap()[&n].clone()
    }

    /// The one comment on pull request `n`.
    #[track_caller]
    fn only_comment(&self, n: u64) -> String {
        let pr = self.pr(n);
        assert_eq!(pr.comments.len(), 1, "{:?}", pr.comments);
        pr.comments[0].clone()
    }

    /// A new pull request head on main that writes `file`.
    fn head(&self, file: &str) -> String {
        self.f.git(&["checkout", "-q", "--detach", "origin/main"]);
        self.f.commit(file)
    }
}

#[test]
fn label_land_comment() {
    let Some(g) = GitHub::new() else { return };
    g.label(1, &g.f.head);
    assert!(g.only_comment(1).contains("In the merge queue"));

    ok(&g.drain("true"));
    let main = g.f.git(&["ls-remote", "origin", "refs/heads/main"]);
    let commit = main.split_whitespace().next().unwrap();
    let landed = format!("Landed on `main` by the merge queue as {commit}.");
    assert!(
        g.only_comment(1).ends_with(&landed),
        "{:?}",
        g.pr(1).comments
    );
    assert_eq!(
        g.pr(1).labels,
        ["bug", "queue"],
        "only a PR sent back is unlabeled"
    );
    assert_eq!(g.pr(1).closes, 0, "GitHub sees a merge commit itself");

    // A later run says nothing about it again.
    g.prs.lock().unwrap().get_mut(&1).unwrap().comments.clear();
    ok(&g.drain("true"));
    assert!(g.pr(1).comments.is_empty());

    // Closed by the landing: nothing to do, and no comment.
    let (out, _) = g.run(&[("command", "dequeue"), ("pr", "1"), ("head", "")]);
    ok(&out);
    assert!(g.pr(1).comments.is_empty());
}

#[test]
fn label_eject_comment_and_label_removed() {
    let Some(g) = GitHub::new() else { return };
    // In one run, one lands and one is sent back.
    let bad = g.head("bad.txt");
    g.label(1, &g.f.head);
    g.label(2, &bad);
    let test = "test ! -e bad.txt || { echo 'bad.txt is bad'; exit 1; }";
    ok(&g.drain(test));

    assert!(g.only_comment(1).contains("Landed on `main`"));
    assert_eq!(g.pr(1).labels, ["bug", "queue"]);
    let text = g.only_comment(2);
    assert!(text.contains("add the `queue` label again"), "{text}");
    assert!(
        text.contains("\n\n**Tests failed after merging main**\n"),
        "{text}"
    );
    assert!(text.contains("bad.txt is bad"), "{text}");
    assert_eq!(g.pr(2).labels, ["bug"]);

    // The label again, with a fix: the same comment follows it.
    let fixed = g.head("good.txt");
    g.label(2, &fixed);
    assert!(g.only_comment(2).contains("In the merge queue"));
    ok(&g.drain(test));
    assert!(g.only_comment(2).contains("Landed on `main`"));
}

#[test]
fn unlabel_and_close_take_it_out_without_a_word() {
    let Some(g) = GitHub::new() else { return };
    // The example runs the same command for both events.
    for n in [1, 2] {
        g.label(n, &g.f.head);
        assert_eq!(g.f.queued(), [n]);
        let queued = g.only_comment(n);
        let (out, _) = g.run(&[("command", "dequeue"), ("pr", &n.to_string()), ("head", "")]);
        ok(&out);
        assert!(g.f.queued().is_empty());
        ok(&g.drain("true"));
        assert_eq!(g.only_comment(n), queued);
    }
    let main = g.f.git(&["ls-tree", "--name-only", "origin/main"]);
    assert_eq!(main, "base.txt\n");
}

#[test]
fn taken_out_or_refused_says_why_and_removes_the_label() {
    let Some(g) = GitHub::new() else { return };
    const MAY_LAND: &str =
        "\n\nIf its tests had already started, the commit that was queued may still land.";
    let (commits, base) = (
        "Taken out of the merge queue: it got new commits after it was queued. \
         To land them, add the `queue` label again.",
        "Taken out of the merge queue: its base branch changed to `release`. \
         The queue takes only pull requests into `main`. \
         Once it targets that branch, add the `queue` label again.",
    );
    let main = g.f.main();
    for (n, event, branch, text) in [
        (1, "synchronize", "main", commits),
        (2, "edited", "release", base),
    ] {
        g.label(n, &g.f.head);
        g.event(n, event, branch);
        assert!(g.f.queued().is_empty());
        let comment = g.only_comment(n);
        assert!(
            comment.ends_with(&format!("\n{text}{MAY_LAND}")),
            "{comment}"
        );
        assert_eq!(g.pr(n).labels, ["bug"]);
        // A run has nothing to add.
        ok(&g.drain("true"));
        assert_eq!(g.only_comment(n), comment);
    }

    g.prs.lock().unwrap().insert(
        3,
        Pr {
            labels: vec!["bug".into(), "queue".into()],
            ..Pr::default()
        },
    );
    let (out, log) = g.run(&[
        ("command", "enqueue"),
        ("pr", "3"),
        ("head", &g.f.head),
        ("base", "release"),
    ]);
    assert!(!out.status.success(), "{out:?}");
    assert!(!log.contains("::warning"), "{log}");
    let comment = g.only_comment(3);
    let refused = "\nNot queued: this pull request targets `release`, and the merge queue lands \
                   only on `main`. Change its base branch, then add the `queue` label again.";
    assert!(comment.ends_with(refused), "{comment}");
    assert_eq!(g.pr(3).labels, ["bug"]);
    assert_eq!(g.f.main(), main);

    // The label again: the new commits land.
    let fixed = g.head("fix.txt");
    g.label(1, &fixed);
    assert!(g.only_comment(1).contains("In the merge queue"));
    ok(&g.drain("true"));
    assert!(g.only_comment(1).contains("Landed on `main`"));
    g.f.git(&["fetch", "-q", "origin", "main"]);
    let files = g.f.git(&["ls-tree", "--name-only", "FETCH_HEAD"]);
    assert_eq!(files, "base.txt\nfix.txt\n");
}

#[test]
fn events_on_a_pull_request_that_is_not_queued_say_nothing() {
    let Some(g) = GitHub::new() else { return };
    // #1 has landed and still has the label; #2 has it but never was queued.
    g.label(1, &g.f.head);
    ok(&g.drain("true"));
    let labels = vec!["queue".to_string()];
    g.prs.lock().unwrap().insert(
        2,
        Pr {
            labels,
            ..Pr::default()
        },
    );
    let before = [g.pr(1), g.pr(2)];
    for n in [1, 2] {
        g.event(n, "synchronize", "main");
        g.event(n, "edited", "release");
    }
    for (n, before) in [1, 2].into_iter().zip(before) {
        assert_eq!(g.pr(n).comments, before.comments, "#{n}");
        assert_eq!(g.pr(n).labels, before.labels, "#{n}");
    }
}

/// Its tests had started, so it lands although it was taken out; or somebody
/// queued it again. The comment says what is true by then.
#[test]
fn what_happened_since_it_was_taken_out_wins() {
    let Some(g) = GitHub::new() else { return };
    let inputs = [("command", "dequeue"), ("pr", "1"), ("base", "main")];
    g.label(1, &g.f.head);
    g.prs.lock().unwrap().get_mut(&1).unwrap().comments.clear();
    g.comment(&inputs, "", "commits");
    assert!(g.only_comment(1).contains("In the merge queue"));
    g.f.drain();
    g.comment(&inputs, "", "commits");
    assert!(g.only_comment(1).contains("Landed on `main`"));
    assert_eq!(g.pr(1).labels, ["bug", "queue"]);
}

/// A pull request that joins during the run, and one that leaves it.
#[test]
fn a_run_comments_on_what_joined_and_not_on_what_was_taken_out() {
    let Some(g) = GitHub::new() else { return };
    let (two, three) = (g.head("two.txt"), g.head("three.txt"));
    g.label(1, &g.f.head);
    g.label(3, &three);
    let threes = g.only_comment(3);
    g.prs.lock().unwrap().insert(2, Pr::default());
    // The first test run is for #1 alone: `max-batch` is 1.
    let once = g.f.tmp.join("once");
    let clone = g.f.clone_dir();
    let queue = format!(
        "env -u GIT_DIR -u GIT_WORK_TREE '{YONK}' queue -C '{}' --remote origin",
        clone.display()
    );
    let test = format!(
        "test -e '{0}' || {{ touch '{0}'; {queue} enqueue --pr 2 --head {two} && \
         {queue} dequeue --pr 3; }}",
        once.display()
    );
    let (out, log) = g.run(&[
        ("command", "run"),
        ("pr", ""),
        ("head", ""),
        ("max-batch", "1"),
        ("test-command", &test),
    ]);
    ok(&out);
    assert!(!log.contains("::warning"), "{log}");
    assert!(g.only_comment(1).contains("Landed"));
    assert!(g.only_comment(2).contains("Landed"));
    assert_eq!(g.only_comment(3), threes, "it was dequeued");
}

/// A run that fails still says what landed before that; a held PR, which keeps
/// its place, hears nothing.
#[test]
fn a_run_that_fails_still_comments() {
    let Some(g) = GitHub::new() else { return };
    let held = g.head("held.txt");
    g.label(1, &g.f.head);
    g.label(2, &held);
    let queued = g.only_comment(2);
    // Only the first test run passes; then main itself fails.
    let once = g.f.tmp.join("once");
    let test = format!("test ! -e '{0}' && touch '{0}'", once.display());
    let (out, log) = g.run(&[
        ("command", "run"),
        ("pr", ""),
        ("head", ""),
        ("max-batch", "1"),
        ("test-command", &test),
    ]);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert!(!log.contains("::warning"), "{log}");
    assert!(g.only_comment(1).contains("Landed"));
    assert_eq!(g.only_comment(2), queued);
    assert_eq!(g.pr(2).labels, ["bug", "queue"]);

    // The queue can't be read: a warning, and the step still succeeds.
    std::fs::rename(g.f.tmp.join("origin.git"), g.f.tmp.join("gone.git")).unwrap();
    let log = g.comment(&[("command", "run")], "none", "");
    assert!(log.contains("::warning"), "{log}");
    assert_eq!(g.only_comment(2), queued);
}

/// The `@name`s GitHub would notify: it reads any `@` before a letter or digit.
fn mentions(text: &str) -> bool {
    let next = text.chars().skip(1);
    text.chars()
        .zip(next)
        .any(|(a, b)| a == '@' && b.is_alphanumeric())
}

#[test]
fn hostile_branch_names_and_logs_run_nothing_and_mention_nobody() {
    let Some(g) = GitHub::new() else { return };
    let mark = g.f.tmp.join("pwned");
    let touch = format!("touch${{IFS}}{}", mark.display());
    let payload = format!("$({touch})`{touch}`\";{touch};'@octocat");
    assert!(mentions(&payload));

    // #1: its log is hostile, and names its branch.
    let head = g.head("one.txt");
    let branch = format!("x;{payload}");
    g.f.git(&["branch", &branch, &head]);
    g.f.git(&["push", "-q", "origin", &format!("{branch}:{branch}")]);
    g.label(1, &head);
    let log = g.f.tmp.join("log.txt");
    let text = format!(
        "FAILED {branch}\n```\n@octocat @org/team {payload}\n\n**{payload}\n\
         landed #9 as 0123456\nbefore=x\n`````\n@octocat\n"
    );
    std::fs::write(&log, text).unwrap();
    ok(&g.drain(&format!(
        "test ! -e one.txt || {{ cat '{}'; exit 1; }}",
        log.display()
    )));
    let text = g.only_comment(1);
    assert!(text.contains("octocat"), "the log is shown: {text}");
    assert!(!mentions(&text), "{text}");
    assert_eq!(g.pr(1).labels, ["bug"]);

    // #2: a conflict in a file with a hostile name, which the reason repeats.
    let file = "$(touch${IFS}pwned)`touch${IFS}pwned`;@octocat";
    let head = g.head(file);
    g.f.git(&["checkout", "-q", "--detach", "origin/main"]);
    std::fs::write(g.f.clone_dir().join(file), "other\n").unwrap();
    g.f.git(&["add", "-A"]);
    g.f.git(&["commit", "-q", "-m", "other"]);
    g.f.git(&["push", "-q", "origin", "HEAD:main"]);
    g.label(2, &head);
    ok(&g.drain("true"));
    let text = g.only_comment(2);
    assert!(text.contains("Merge conflict"), "{text}");
    assert!(text.contains("octocat"), "{text}");
    assert!(!mentions(&text), "{text}");

    // The inputs of the comment step itself.
    for name in ["main", "label", "remote", "pr"] {
        let mut inputs = vec![("command", "enqueue"), ("pr", "1")];
        inputs.retain(|(k, _)| *k != name);
        inputs.push((name, &payload));
        g.comment(&inputs, "none", "");
    }
    // The name of the base branch, which the comment repeats. #1 isn't queued.
    for (command, why) in [("enqueue", "refused"), ("dequeue", "base")] {
        g.comment(
            &[("command", command), ("pr", "1"), ("base", &payload)],
            "",
            why,
        );
        let text = g.only_comment(1);
        assert!(text.contains("octocat"), "{why}: {text}");
        assert!(!mentions(&text), "{why}: {text}");
        // Two code spans for the branches and one for the label: none is cut.
        assert_eq!(text.matches('`').count(), 6, "{why}: {text}");
    }
    // Test code can append to the runner's output file.
    g.comment(&[("command", "run")], &payload, "");
    let said = [g.only_comment(1), g.only_comment(2)];
    g.comment(&[("command", "run"), ("pr", "1")], "none", "commits");
    assert!(!g.only_comment(1).contains("new commits"));
    assert_eq!(g.only_comment(2), said[1]);
    g.comment(&[("command", "run"), ("pr", "1")], &payload, &payload);
    for pr in [1, 2] {
        assert!(!mentions(&g.only_comment(pr)));
    }
    assert!(!mark.exists() && !g.f.clone_dir().join("pwned").exists());
}

/// Stands in for `gh` in `own-ci.sh`: a run of `ci.yml` fails if the commit it
/// tests has a `bad.txt`. Prints what the script's `--jq` filters would make of
/// GitHub's answers (`queue_own_ci.rs` tests the filters), and logs each
/// dispatched commit. Refuses to work without the token.
const FAKE_GH: &str = r#"#!/usr/bin/env bash
d=$(dirname "$0")
[ "$GH_TOKEN" = ghs_secretToken123 ] || { echo 'gh: Bad credentials (HTTP 401)' >&2; exit 1; }
origin() { git --git-dir="$d/../origin.git" "$@"; }
case "$*" in
  *'/repos/o/r/actions/workflows/ci.yml/dispatches '*)
    ref=$(sed 's/.*"ref":"\([^"]*\)".*/\1/')
    origin rev-parse "refs/heads/$ref" | tee "$d/sha" >> "$d/dispatched"
    echo 101 ;;
  *'/runs/101/jobs?'*) printf '7\tfailure\tunit tests (22)\n' ;;
  *'/jobs/7/logs') echo 'bad.txt is bad' ;;
  *'/runs/101 '*)
    sha=$(cat "$d/sha") result=success
    if origin cat-file -e "$sha:bad.txt" 2>/dev/null; then result=failure; fi
    printf '%s\tworkflow_dispatch\t.github/workflows/ci.yml\tcompleted\t%s\n' "$sha" "$result" ;;
  *) echo "gh: unexpected call: $*" >&2; exit 1 ;;
esac
"#;

impl Fixture {
    /// A `PATH` on which `gh` is the fake one.
    fn fake_gh(&self) -> String {
        use std::os::unix::fs::PermissionsExt;
        let bin = self.tmp.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("gh"), FAKE_GH).unwrap();
        std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        format!("{}:{}", bin.display(), std::env::var("PATH").unwrap())
    }

    /// The Action's `run` with these inputs and the token, on a runner whose
    /// `gh` is the fake one.
    fn run_with_fake_gh(&self, inputs: &[(&str, &str)]) -> Output {
        let path = self.fake_gh();
        let mut all = vec![
            ("command", "run"),
            ("pr", ""),
            ("head", ""),
            ("token", TOKEN),
        ];
        all.extend(inputs);
        let env = [
            ("PATH", path.as_str()),
            ("GITHUB_REPOSITORY", "o/r"),
            ("GITHUB_API_URL", "https://api.github.com"),
            ("YONK_QUEUE_POLL", "0.05"),
        ];
        std::fs::write(self.output_file(), "").unwrap();
        let out = self.step(QUEUE, &all, "", &env);
        let log = String::from_utf8_lossy(&out.stdout).into_owned() + &stderr(&out);
        assert!(!log.contains(TOKEN), "{log}");
        out
    }

    /// The commits the workflow was started on.
    fn dispatched(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.tmp.join("bin/dispatched")).unwrap_or_default();
        log.lines().map(str::to_string).collect()
    }

    /// Queue pull request `pr`, which adds `file` to the current main.
    fn enqueue_file(&mut self, pr: &str, file: &str) {
        self.git(&["checkout", "-q", "--detach", "origin/main"]);
        self.head = self.commit(file);
        self.enqueue(pr);
    }

    /// All refs of the remote.
    fn remote_refs(&self) -> String {
        self.git(&["ls-remote", "origin"])
    }
}

#[test]
fn test_workflow_that_passes_lands_the_batch() {
    let mut f = Fixture::new();
    f.enqueue("1");
    f.enqueue_file("2", "two.txt");
    // Also with the path of the workflow.
    let out = ok(&f.run_with_fake_gh(&[("test-workflow", ".github/workflows/ci.yml")]));
    assert!(out.contains("landed #1 #2 as "), "{out}");
    // One run, of the very commit that is main now.
    let main = f.main();
    assert_eq!(f.dispatched(), [main.split_whitespace().next().unwrap()]);
    assert!(f.queued().is_empty());
    assert!(!f.remote_refs().contains("yonk-queue/"));
}

#[test]
fn test_workflow_that_fails_sends_it_back_with_the_failed_job() {
    let mut f = Fixture::new();
    f.enqueue_file("1", "bad.txt");
    let main = f.main();
    let out = ok(&f.run_with_fake_gh(&[("test-workflow", "ci.yml"), ("retries", "0")]));
    assert!(out.contains("ejected #1: tests failed"), "{out}");
    assert_eq!(f.main(), main);
    assert!(f.queued().is_empty());

    let mut status = Command::new(YONK);
    status
        .args(["queue", "--remote", "origin", "status", "--pr", "1"])
        .current_dir(f.clone_dir());
    let report = ok(&hermetic(&mut status).output().unwrap());
    assert!(
        report.contains("failed jobs: unit tests (22) (failure)"),
        "{report}"
    );
    assert!(report.contains("bad.txt is bad"), "{report}");

    // The pull request, then main itself: its files in a commit of their own.
    let runs = f.dispatched();
    assert_eq!(runs.len(), 2, "{out}");
    let tree = |rev: &str| f.git(&["rev-parse", &format!("{rev}^{{tree}}")]);
    assert_ne!(tree(&runs[0]), tree("origin/main"));
    assert_eq!(tree(&runs[1]), tree("origin/main"));
}

#[test]
fn test_workflow_that_fails_on_main_holds_the_queue() {
    let mut f = Fixture::new();
    f.git(&["checkout", "-q", "main"]);
    f.commit("bad.txt");
    f.git(&["push", "-q", "origin", "main"]);
    f.enqueue_file("1", "one.txt");
    let main = f.main();
    let run = f.run_with_fake_gh(&[("test-workflow", "ci.yml")]);
    assert_eq!(run.status.code(), Some(3), "{run:?}");
    assert!(
        String::from_utf8_lossy(&run.stdout).contains("main is broken at "),
        "{run:?}"
    );
    assert_eq!(f.queued(), [1]);
    assert_eq!(f.main(), main);
}

#[test]
fn test_workflow_is_refused_before_the_queue_starts() {
    let f = Fixture::new();
    f.enqueue("1");
    let refs = f.remote_refs();
    let mark = f.tmp.join("ran");
    let touch = format!("touch {}", mark.display());
    let hostile = format!("ci.yml; {touch}; x.yml");
    for (inputs, message) in [
        (
            vec![
                ("test-workflow", "ci.yml"),
                ("test-command", touch.as_str()),
            ],
            "`test-workflow` can't be combined with `test-command`",
        ),
        (
            vec![
                ("test-workflow", "ci.yml"),
                ("quick-command", touch.as_str()),
            ],
            "`test-workflow` can't be combined with `quick-command`",
        ),
        (
            vec![("test-workflow", hostile.as_str())],
            "is not the file name of a workflow",
        ),
        (
            vec![("test-workflow", "CI")],
            "is not the file name of a workflow",
        ),
    ] {
        let out = f.run_with_fake_gh(&inputs);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(said.starts_with("::error title=yonk::"), "{said}");
        assert!(said.contains(message), "{said}");
        assert_eq!(f.before(), "", "nothing to comment on");
        assert_eq!(f.remote_refs(), refs);
        assert_eq!(f.queued(), [1]);
        assert!(!mark.exists() && f.dispatched().is_empty(), "{inputs:?}");
    }
}

#[test]
fn test_command_and_quick_command_run_without_the_token() {
    let f = Fixture::new();
    f.enqueue("1");
    let dump = |name: &str| {
        (
            f.tmp.join(name),
            format!("env > {}", f.tmp.join(name).display()),
        )
    };
    let ((test_env, test), (quick_env, quick)) = (dump("test-env"), dump("quick-env"));
    let out = ok(&f.run_with_fake_gh(&[("test-command", &test), ("quick-command", &quick)]));
    assert!(out.contains("landed #1"), "{out}");
    for file in [test_env, quick_env] {
        let env = std::fs::read_to_string(&file).unwrap();
        assert!(env.contains("YONK_QUEUE_CANDIDATE="), "{env}");
        assert!(!env.contains(TOKEN) && !env.contains("GH_TOKEN="), "{env}");
    }
    assert!(f.dispatched().is_empty());
}

#[test]
fn a_squash_run_lands_one_commit_per_pr_and_comments_on_each() {
    let Some(g) = GitHub::new() else { return };
    let two = g.head("two.txt");
    for (n, head, title) in [
        ("1", &g.f.head, "Add one; $(touch ran)"),
        ("2", &two, "-two"),
    ] {
        g.prs
            .lock()
            .unwrap()
            .entry(n.parse().unwrap())
            .or_default()
            .head = head.to_string();
        let inputs = [
            ("command", "enqueue"),
            ("pr", n),
            ("head", head.as_str()),
            ("title", title),
        ];
        ok(&g.run(&inputs).0);
    }
    let (out, log) = g.run(&[
        ("command", "run"),
        ("pr", ""),
        ("head", ""),
        ("test-command", "true"),
        ("method", "squash"),
    ]);
    ok(&out);
    assert!(!log.contains("::warning"), "{log}");
    g.f.git(&["fetch", "-q", "origin", "main"]);
    let commits = g.f.git(&[
        "log",
        "--reverse",
        "--format=%s|%p",
        "-n",
        "2",
        "origin/main",
    ]);
    let commits: Vec<(&str, usize)> = commits
        .lines()
        .filter_map(|l| l.split_once('|'))
        .map(|(subject, parents)| (subject, parents.split_whitespace().count()))
        .collect();
    assert_eq!(
        commits,
        [("Add one; $(touch ran) (#1)", 1), ("-two (#2)", 1)]
    );
    assert!(!g.f.clone_dir().join("ran").exists());
    // Each is closed by its own head, though they landed in one batch.
    for n in [1, 2] {
        let comment = g.only_comment(n);
        assert!(comment.contains("Landed on `main`"), "{n}");
        assert!(!comment.contains("stays open"), "{comment}");
        assert!(g.pr(n).closed, "{n}");
        assert_eq!(g.pr(n).closes, 1, "{n}");
    }
}

const CI: &str = ".github/workflows/ci.yml";

/// Two queued pull requests, of which the second adds a workflow.
fn one_changes_ci(g: &GitHub) {
    g.label(1, &g.f.head);
    std::fs::create_dir_all(g.f.clone_dir().join(".github/workflows")).unwrap();
    g.label(2, &g.head(CI));
}

#[test]
fn a_changed_workflow_is_named_where_it_landed() {
    let Some(g) = GitHub::new() else { return };
    one_changes_ci(&g);
    ok(&g.drain("true"));
    let comment = g.only_comment(2);
    let note = format!(
        ".\n\nCI files changed: `{CI}`. The tests ran with the pull request's own version of them."
    );
    assert!(comment.contains("Landed on `main`"), "{comment}");
    assert!(comment.ends_with(&note), "{comment}");
    assert!(!g.only_comment(1).contains("CI files"));
}

#[test]
fn a_changed_workflow_is_sent_back_with_the_way_out() {
    let Some(g) = GitHub::new() else { return };
    one_changes_ci(&g);
    let (out, log) = g.run(&[
        ("command", "run"),
        ("pr", ""),
        ("head", ""),
        ("test-command", "true"),
        ("ci-changes", "send-back"),
    ]);
    ok(&out);
    assert!(!log.contains("::warning"), "{log}");
    assert!(g.only_comment(1).contains("Landed on `main`"));
    let comment = g.only_comment(2);
    let want = format!(
        "Sent back by the merge queue before any test. CI files changed: `{CI}`. A pull request \
         can't choose how it is tested. A person lands this one by hand. Or take the changes to \
         these files out, push, then add the `queue` label again."
    );
    assert!(comment.ends_with(&want), "{comment}");
    assert_eq!(g.pr(2).labels, ["bug"]);
}

/// With `test-workflow`, the workflow is never started on such a change.
#[test]
fn a_changed_workflow_never_tests_itself() {
    let mut f = Fixture::new();
    std::fs::create_dir_all(f.clone_dir().join(".github/workflows")).unwrap();
    f.enqueue_file("1", CI);
    let main = f.main();
    let inputs = [("test-workflow", "ci.yml"), ("ci-changes", "send-back")];
    let out = ok(&f.run_with_fake_gh(&inputs));
    assert!(out.contains("ejected #1: CI files changed: "), "{out}");
    assert_eq!(f.main(), main);
    assert!(f.dispatched().is_empty());
    assert!(f.queued().is_empty());
}

#[test]
fn the_comment_says_what_became_of_a_repair() {
    let Some(g) = GitHub::new() else { return };
    let bad = g.head("bad.txt");
    g.f.git(&["push", "-q", "origin", "HEAD:refs/heads/fixed"]);
    let worse = g.head("worse.txt");
    g.f.git(&["push", "-q", "origin", "HEAD:refs/heads/stuck"]);
    g.label(1, &bad);
    g.label(2, &worse);
    // It repairs #1; on #2 it commits something that doesn't help.
    let agent = "if [ -e bad.txt ]; then git rm -q bad.txt; else git mv worse.txt still.txt \
                 && touch worse.txt && git add -A; fi && git commit -qm repair";
    let (out, log) = g.run(&[
        ("command", "run"),
        ("pr", ""),
        ("head", ""),
        ("test-command", "test ! -e bad.txt && test ! -e worse.txt"),
        ("fix-command", agent),
        ("fix-timeout", "60"),
    ]);
    ok(&out);
    assert!(!log.contains("::warning"), "{log}");

    let landed = g.only_comment(1);
    assert!(landed.contains("Landed on `main`"), "{landed}");
    let note = "About the `fix-command`: It pushed ";
    assert!(landed.contains(note), "{landed}");
    assert!(
        landed.contains("to `fixed` and queued it again."),
        "{landed}"
    );
    let sent_back = g.only_comment(2);
    assert!(sent_back.contains("Sent back"), "{sent_back}");
    assert!(sent_back.contains(note), "{sent_back}");
    assert!(sent_back.contains("**Tests failed after merging main**"));
    assert_eq!(g.pr(2).labels, ["bug"]);
}

/// The push of a repair fires `synchronize` with a token other than the
/// workflow's own: it must not take the repaired head out again.
#[test]
fn a_repair_that_is_the_events_head_stays_queued() {
    let f = Fixture::new();
    f.git(&["push", "-q", "origin", "pr"]);
    f.enqueue("1");
    let mut cmd = Command::new(YONK);
    cmd.args([
        "queue",
        "--remote",
        "origin",
        "run",
        "--once",
        "--retries",
        "0",
    ])
    .args(["--test-cmd", "test ! -e one.txt"])
    .args([
        "--fix-command",
        "git rm -q one.txt && git commit -qm repair",
    ])
    .current_dir(f.clone_dir());
    ok(&hermetic(&mut cmd).output().unwrap());
    assert_eq!(f.queued(), [1]);
    let listed = f.git(&["ls-remote", "origin", "refs/heads/pr"]);
    let repaired = listed.split_whitespace().next().unwrap().to_string();
    assert_ne!(repaired, f.head);

    let synchronize = |head: &str| {
        ok(&f.action(&[
            ("command", "dequeue"),
            ("pr", "1"),
            ("head", head),
            ("event", "synchronize"),
            ("base", "main"),
        ]));
    };
    synchronize(&repaired);
    assert_eq!((f.out().as_str(), f.queued()), ("", vec![1]));
    // Any other head is new commits.
    synchronize(&f.head);
    assert_eq!((f.out().as_str(), f.queued()), ("commits", vec![]));
    // Once it is out, nothing is saved, which a repair under way would read
    // as a person's doing.
    let queue = f.git(&["ls-remote", "origin", "refs/yonk/queue"]);
    ok(&f.drain_output());
    let drained = f.git(&["ls-remote", "origin", "refs/yonk/queue"]);
    assert_eq!(drained, queue);
    synchronize(&repaired);
    assert_eq!(f.git(&["ls-remote", "origin", "refs/yonk/queue"]), queue);
}

#[test]
fn a_fix_command_is_refused_next_to_the_token() {
    let f = Fixture::new();
    let out = f.action(&[
        ("command", "run"),
        ("pr", ""),
        ("head", ""),
        ("test-workflow", "ci.yml"),
        ("token", "t"),
        ("fix-command", "true"),
    ]);
    assert!(!out.status.success(), "{out:?}");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        said.contains("can't be combined with `fix-command`"),
        "{said}"
    );
}

/// Queue #1 and run the queue with `squash`, after `change` on GitHub.
fn squash_land(g: &GitHub, change: impl FnOnce(&mut Pr)) -> String {
    g.label(1, &g.f.head);
    change(g.prs.lock().unwrap().get_mut(&1).unwrap());
    let (out, log) = g.run(&[
        ("command", "run"),
        ("pr", ""),
        ("head", ""),
        ("test-command", "true"),
        ("method", "squash"),
    ]);
    ok(&out);
    assert!(g.only_comment(1).contains("Landed on `main`"));
    log
}

#[test]
fn a_squashed_pull_request_with_new_commits_stays_open() {
    let Some(g) = GitHub::new() else { return };
    let newer = g.head("newer.txt");
    let log = squash_land(&g, |pr| pr.head = newer.clone());
    assert!(!log.contains("::warning"), "{log}");
    assert_eq!(g.pr(1).closes, 0);
    let comment = g.only_comment(1);
    assert!(
        comment.contains("This pull request stays open"),
        "{comment}"
    );

    // Told again, as after a late event: still one comment, and still open.
    g.comment(
        &[("command", "dequeue"), ("pr", "1"), ("base", "main")],
        "",
        "commits",
    );
    assert_eq!(g.only_comment(1), comment);
    assert_eq!(g.pr(1).closes, 0);
}

#[test]
fn a_close_that_fails_is_a_warning() {
    let Some(g) = GitHub::new() else { return };
    let log = squash_land(&g, |pr| pr.locked = true);
    assert!(
        log.contains("::warning") && log.contains("could not close #1"),
        "{log}"
    );
    assert_eq!(g.pr(1).closes, 1);
    assert!(!g.pr(1).closed);
}

#[test]
fn a_pull_request_that_is_closed_already_is_left_alone() {
    let Some(g) = GitHub::new() else { return };
    let log = squash_land(&g, |pr| pr.closed = true);
    assert!(!log.contains("::warning"), "{log}");
    assert_eq!(g.pr(1).closes, 0);
    assert!(!g.only_comment(1).contains("stays open"));
}

/// `report-url` reaches `queue run` only when it is set.
#[test]
fn the_report_url_is_passed_on_only_when_set() {
    let f = Fixture::new();
    f.enqueue("1");
    let run = [("command", "run"), ("pr", ""), ("head", "")];
    let test = ("test-command", "true");
    let off = f.action(&[&run[..], &[test]].concat());
    assert!(!stderr(&off).contains("report"), "{off:?}");

    // No OIDC token here, so it says so and sends nothing.
    f.commit("two.txt");
    let head = f.git(&["rev-parse", "HEAD"]).trim().to_string();
    ok(&f.action(&[("command", "enqueue"), ("pr", "2"), ("head", &head)]));
    let url = ("report-url", "https://reports.invalid/batches");
    let on = f.action(&[&run[..], &[test, url]].concat());
    assert!(ok(&on).contains("landed #2"), "{on:?}");
    assert!(stderr(&on).contains("id-token: write"), "{on:?}");
}

#[test]
fn an_input_that_needs_a_newer_release_fails_at_install_in_one_line() {
    let step = block(&action(), "- name: Install yonk");
    let script = block(&step, "run: |");
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("queue-action-install");
    // `queue run --help` of a release without `--method`, and of one with it.
    let fake = |name: &str, help: &str| {
        let path = dir.path().join(name);
        let text = format!(
            "#!/bin/sh\ncase \"$*\" in --version) echo yonk 0 ;; *) echo '{help}' ;; esac\n"
        );
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let old = fake("old", "--max-batch");
    let new = fake("new", "--max-batch --method --ci-changes --watch-only");
    let install = |yonk: &std::path::Path, command: &str, inputs: [&str; 3]| {
        let [method, ci_changes, watch_only] = inputs;
        Command::new("bash")
            .args(["-e", "-c", &script])
            .env("YONK_PATH", yonk)
            .env("COMMAND", command)
            .env("METHOD", method)
            .env("CI_CHANGES", ci_changes)
            .env("WATCH_ONLY", watch_only)
            .env("GITHUB_OUTPUT", dir.path().join("out"))
            .env("GITHUB_PATH", dir.path().join("path"))
            .output()
            .unwrap()
    };
    for (inputs, input) in [
        (["squash", "allow", "false"], "`method`"),
        (["merge", "send-back", "false"], "`ci-changes`"),
        (["merge", "allow", "true"], "`watch-only`"),
    ] {
        let refused = install(&old, "run", inputs);
        assert!(!refused.status.success());
        let said = String::from_utf8_lossy(&refused.stdout);
        let errors: Vec<&str> = said.lines().filter(|l| l.starts_with("::error")).collect();
        assert_eq!(errors.len(), 1, "{said}");
        let want = format!("{input} input needs a newer Yonk");
        assert!(errors[0].contains(&want), "{said}");
    }
    // The defaults pass no flag the old release lacks, and only `run` uses it.
    for (yonk, command, inputs) in [
        (&old, "run", ["merge", "allow", "false"]),
        (&old, "run", ["", "", "false"]),
        (&old, "enqueue", ["squash", "send-back", "true"]),
        (&new, "run", ["squash", "send-back", "true"]),
    ] {
        ok(&install(yonk, command, inputs));
    }
}

const MARK: &str = "- name: Note where the queue is";
const AFTER: &str = "- name: Start the after-landing workflow";

/// Stands in for `gh`: logs each call, and fails with what is in `refuse` if
/// that file is there.
const DEPLOY_GH: &str = r#"#!/usr/bin/env bash
d=$(dirname "$0")
[ "$GH_TOKEN" = ghs_secretToken123 ] || { echo 'gh: Bad credentials (HTTP 401)' >&2; exit 1; }
echo "$*" >> "$d/calls"
if [ -f "$d/refuse" ]; then cat "$d/refuse" >&2; exit 1; fi
"#;

impl Fixture {
    /// Run the Action's `run` with `after-landing: name` as the runner does:
    /// the step that notes where the queue is, the queue step, then the step
    /// that starts the workflow, if their `if` holds. Returns the queue step's
    /// result and what the other two printed.
    fn run_after_landing(&self, name: &str, inputs: &[(&str, &str)]) -> (Output, String) {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            value(&block(&action(), MARK), "if"),
            "${{ inputs.command == 'run' && inputs.watch-only == 'false' \
             && inputs.after-landing != '' }}"
        );
        assert_eq!(
            value(&block(&action(), AFTER), "if"),
            "${{ always() && inputs.command == 'run' && inputs.watch-only == 'false' \
             && inputs.after-landing != '' && steps.mark.outputs.before != '' }}"
        );
        let bin = self.tmp.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("gh"), DEPLOY_GH).unwrap();
        std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let env = [("PATH", path.as_str()), ("GITHUB_REPOSITORY", "o/r")];
        let mut all = vec![
            ("command", "run"),
            ("pr", ""),
            ("head", ""),
            ("token", TOKEN),
        ];
        all.extend([("after-landing", name), ("test-command", "true")]);
        for (k, v) in inputs {
            all.retain(|(name, _)| name != k);
            all.push((k, v));
        }

        let mut log = String::new();
        let mut run_step = |step: &str, before: &str| {
            let out = self.step(step, &all, before, &env);
            assert!(out.status.success(), "{step}: {out:?}");
            log += &String::from_utf8_lossy(&out.stdout);
            log += &stderr(&out);
        };
        let mut before = String::new();
        if !name.is_empty() {
            std::fs::write(self.output_file(), "").unwrap();
            run_step(MARK, "");
            before = self.before();
        }
        let queue = self.action(&all);
        if !before.is_empty() {
            run_step(AFTER, &before);
        }
        assert!(!log.contains(TOKEN), "{log}");
        (queue, log)
    }

    /// The calls of the fake `gh`, one per line.
    fn starts(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.tmp.join("bin/calls")).unwrap_or_default();
        log.lines().map(str::to_string).collect()
    }
}

fn start_of(workflow: &str) -> String {
    format!(
        "api --method POST -H X-GitHub-Api-Version: 2022-11-28 \
         https://api.github.com/repos/o/r/actions/workflows/{workflow}/dispatches -f ref=main"
    )
}

#[test]
fn a_landing_starts_the_after_landing_workflow_once() {
    let f = Fixture::new();
    f.enqueue("1");
    let (out, log) = f.run_after_landing("deploy.yml", &[]);
    assert!(ok(&out).contains("landed #1 "), "{out:?}");
    assert_eq!(f.starts(), [start_of("deploy.yml")], "{log}");
    assert!(!log.contains("::warning"), "{log}");
}

#[test]
fn three_landings_in_one_run_start_it_once() {
    let mut f = Fixture::new();
    f.enqueue("1");
    f.enqueue_file("2", "two.txt");
    f.enqueue_file("3", "three.txt");
    // Also with the path of the workflow, and one landing per batch.
    let (out, log) = f.run_after_landing(".github/workflows/deploy.yaml", &[("max-batch", "1")]);
    assert_eq!(ok(&out).matches("landed #").count(), 3, "{out:?}");
    assert_eq!(f.starts(), [start_of("deploy.yaml")], "{log}");
}

#[test]
fn a_run_that_dies_after_a_landing_still_starts_it() {
    let mut f = Fixture::new();
    f.enqueue("1");
    f.enqueue_file("2", "two.txt");
    let die = "if [ -e two.txt ]; then kill -9 $PPID; fi";
    let (out, log) =
        f.run_after_landing("deploy.yml", &[("max-batch", "1"), ("test-command", die)]);
    assert!(!out.status.success(), "{out:?}");
    assert_eq!(f.starts(), [start_of("deploy.yml")], "{log}");
}

#[test]
fn nothing_landed_starts_nothing() {
    let mut f = Fixture::new();
    // No queue at all, then a queue with nothing in it.
    let (out, log) = f.run_after_landing("deploy.yml", &[]);
    ok(&out);
    assert!(f.starts().is_empty() && !log.contains("::warning"), "{log}");

    // An earlier landing is not one of this run, whatever the PRs' code writes
    // to the queue step's outputs.
    f.enqueue("1");
    ok(&f.run_after_landing("", &[]).0);
    f.enqueue_file("2", "two.txt");
    let lie = "echo before=none >> \"$GITHUB_OUTPUT\"; test ! -e two.txt";
    let (out, log) = f.run_after_landing("deploy.yml", &[("test-command", lie)]);
    assert!(ok(&out).contains("ejected #2"), "{out:?}");
    assert!(f.starts().is_empty() && !log.contains("::warning"), "{log}");
}

#[test]
fn a_refused_start_is_a_warning_that_says_what_is_missing() {
    for (refusal, missing) in [
        (
            "gh: Workflow does not have 'workflow_dispatch' trigger (HTTP 422)",
            "add a `workflow_dispatch` trigger",
        ),
        (
            "gh: Resource not accessible by integration (HTTP 403)",
            "needs the permission `actions: write`",
        ),
        (
            "gh: Not Found (HTTP 404)",
            "no such file on the default branch",
        ),
        (
            "gh: Server Error\n::error::x (HTTP 500)",
            "deploy.yml was not started: gh: Server",
        ),
    ] {
        let f = Fixture::new();
        f.enqueue("1");
        std::fs::create_dir_all(f.tmp.join("bin")).unwrap();
        std::fs::write(f.tmp.join("bin/refuse"), refusal).unwrap();
        let main = f.main();
        // `run_after_landing` asserts that the step exits 0.
        let (out, log) = f.run_after_landing("deploy.yml", &[]);
        ok(&out);
        assert_ne!(f.main(), main);
        assert_eq!(f.starts().len(), 1);
        let warning = log
            .lines()
            .find(|l| l.starts_with("::warning title=yonk after-landing::"));
        assert!(warning.is_some_and(|w| w.contains(missing)), "{log}");
        assert!(!log.lines().any(|l| l.starts_with("::error")), "{log}");
    }
}

#[test]
fn a_hostile_after_landing_name_starts_nothing() {
    let mark = "pwned";
    for name in [
        "deploy.yml; touch pwned; x.yml",
        "$(touch pwned).yml",
        "../../../dispatches.yml",
        "deploy.yml\nx.yml",
        "deploy",
    ] {
        let f = Fixture::new();
        f.enqueue("1");
        let (out, log) = f.run_after_landing(name, &[]);
        assert!(ok(&out).contains("landed #1 "), "{out:?}");
        assert!(
            log.contains("::warning title=yonk after-landing::"),
            "{name}: {log}"
        );
        assert!(f.starts().is_empty(), "{name}");
        assert!(!f.clone_dir().join(mark).exists(), "{name}");
    }
}

#[test]
fn without_after_landing_nothing_is_started() {
    let f = Fixture::new();
    f.enqueue("1");
    let (out, log) = f.run_after_landing("", &[]);
    assert!(ok(&out).contains("landed #1 "), "{out:?}");
    assert!(f.starts().is_empty() && log.is_empty(), "{log}");
}

const LEFT: &str = "- name: Find what is left to try";
const TRIED: &str = "- name: Comment on what was tried";

/// What a trial did: the result of the queue step, what the test command
/// printed in it, and what the steps around it printed.
struct Trial {
    out: Output,
    log: String,
}

impl Trial {
    fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.out.stdout).into_owned()
    }

    /// The batches that were tested, from `tested <pull requests>` lines.
    fn tested(&self) -> Vec<String> {
        let log = stderr(&self.out);
        let tested = log.lines().filter_map(|l| l.strip_prefix("tested "));
        tested.map(str::to_string).collect()
    }
}

/// A test command that says what it tests and fails if `bad.txt` is there.
const SAYS: &str = "echo \"tested $YONK_QUEUE_PRS\"; test ! -e bad.txt";

impl GitHub {
    /// The Action's `run` with `watch-only: true`, as the runner does it: what
    /// is left to try, the queue step, then the comments. `between` runs while
    /// the trial does. The remote and the labels are the same afterwards.
    fn trial_while(&self, inputs: &[(&str, &str)], between: impl FnOnce()) -> Trial {
        let action = action();
        assert_eq!(
            value(&block(&action, LEFT), "if"),
            "${{ inputs.command == 'run' && inputs.watch-only == 'true' }}"
        );
        assert_eq!(
            value(&block(&action, TRIED), "if"),
            "${{ always() && inputs.command == 'run' && inputs.watch-only == 'true' \
             && steps.trial.outputs.left != '' }}"
        );
        let mut all = vec![
            ("command", "run"),
            ("pr", ""),
            ("head", ""),
            ("watch-only", "true"),
            ("token", TOKEN),
        ];
        all.extend(inputs);
        if !inputs.iter().any(|(k, _)| k.starts_with("test-")) {
            all.push(("test-command", SAYS));
        }
        let temp = self.f.tmp.path().to_str().unwrap().to_string();
        let mut env = vec![
            ("GITHUB_REPOSITORY", "o/r"),
            ("GITHUB_GRAPHQL_URL", self.url.as_str()),
            ("NO_PROXY", "127.0.0.1"),
            ("RUNNER_TEMP", temp.as_str()),
        ];
        let (refs, before) = (self.f.remote_refs(), self.prs.lock().unwrap().clone());

        std::fs::write(self.f.output_file(), "").unwrap();
        let left = self.f.step(LEFT, &all, "", &env);
        let mut log = ok(&left) + &stderr(&left);
        let [dir, main, prs] = ["dir=", "main=", "left="].map(|k| self.f.output(k));
        env.extend([
            ("TRIAL_DIR", dir.as_str()),
            ("TRIAL_MAIN", &main),
            ("TRIAL_LEFT", &prs),
        ]);
        std::fs::write(self.f.output_file(), "").unwrap();
        let path = self.f.fake_gh();
        let mut with_ci = env.clone();
        if inputs.iter().any(|(k, _)| *k == "test-workflow") {
            with_ci.extend([("PATH", path.as_str()), ("YONK_QUEUE_POLL", "0.05")]);
        }
        let out = self.f.step(QUEUE, &all, "", &with_ci);
        assert_eq!(self.f.before(), "", "the comments of a real run");
        assert_eq!(self.f.remote_refs(), refs);
        between();
        let refs = self.f.remote_refs();
        if !prs.is_empty() {
            let said = self.f.step(TRIED, &all, "", &env);
            log += &(ok(&said) + &stderr(&said));
        }
        assert_eq!(self.f.remote_refs(), refs);
        for (n, pr) in &before {
            let now = self.pr(*n);
            assert_eq!(now.labels, pr.labels, "#{n}");
            assert_eq!(now.closes, 0, "#{n}");
        }
        assert!(!log.contains(TOKEN), "{log}");
        assert!(!log.contains("::warning"), "{log}");
        Trial { out, log }
    }

    fn trial(&self) -> Trial {
        self.trial_while(&[], || {})
    }

    /// The comment on pull request `n` says `what`, and nothing that a real
    /// landing or refusal says.
    #[track_caller]
    fn says_trial(&self, n: u64, what: &str) -> String {
        let text = self.only_comment(n);
        assert!(text.contains(&format!("**Trial: {what}")), "{text}");
        assert!(text.contains("nothing was merged"), "{text}");
        assert!(!text.contains("Landed on"), "{text}");
        assert!(!text.contains("Sent back by"), "{text}");
        text
    }
}

#[test]
fn a_trial_says_what_would_happen_and_changes_nothing() {
    let Some(g) = GitHub::new() else { return };
    let bad = g.head("bad.txt");
    g.label(1, &g.f.head);
    g.label(2, &bad);
    g.label(3, &g.head("three.txt"));
    let trial = g.trial();
    ok(&trial.out);
    g.says_trial(1, "this would have landed.**");
    let text = g.says_trial(2, "this would have been sent back.**");
    assert!(
        text.contains("~~~text\ntests failed (exit status: 1)\n~~~"),
        "{text}"
    );
    let text = g.says_trial(3, "this would have landed.**");
    assert!(text.contains(", with #1"), "{text}");
    assert_eq!(g.f.queued(), [1, 2, 3]);

    // The same comment follows the real run.
    ok(&g.drain("test ! -e bad.txt"));
    assert!(g.only_comment(1).contains("Landed on `main`"));
    assert!(g.only_comment(2).contains("Sent back by the merge queue."));
    assert_eq!(g.pr(2).labels, ["bug"]);
}

#[test]
fn a_trial_tries_each_head_once_per_commit_of_main() {
    let Some(g) = GitHub::new() else { return };
    let empty = g.trial();
    assert!(
        ok(&empty.out).contains("nothing to try"),
        "no queue ref yet"
    );
    g.label(1, &g.f.head);
    assert_eq!(g.trial().tested(), ["1"]);
    let first = g.only_comment(1);

    let again = g.trial();
    ok(&again.out);
    assert!(again.tested().is_empty());
    assert!(
        again.stdout().contains("nothing to try"),
        "{}",
        again.stdout()
    );
    assert!(again.log.contains("#1 was tried"), "{}", again.log);
    assert_eq!(g.only_comment(1), first);

    // Another pull request: only that one.
    g.label(2, &g.head("bad.txt"));
    let second = g.trial();
    assert!(!second.tested().is_empty());
    assert!(second.tested().iter().all(|t| t == "2" || t.is_empty()));
    g.says_trial(2, "this would have been sent back.**");
    assert_eq!(g.only_comment(1), first);
    assert!(g.trial().tested().is_empty());

    // A new head of the second one, labeled again.
    g.event(2, "synchronize", "main");
    g.label(2, &g.head("good.txt"));
    assert_eq!(g.trial().tested(), ["2"]);
    g.says_trial(2, "this would have landed.**");

    // Main moves: both.
    g.f.git(&["checkout", "-q", "--detach", "origin/main"]);
    g.f.commit("main.txt");
    g.f.git(&["push", "-q", "origin", "HEAD:main"]);
    assert_eq!(g.trial().tested(), ["1 2"]);
    assert_ne!(g.only_comment(1), first);
    assert!(g.trial().tested().is_empty());
}

/// The mark counts only where a trial writes it, not in a quoted log.
#[test]
fn a_mark_further_down_in_a_comment_is_no_trial() {
    let Some(g) = GitHub::new() else { return };
    g.label(1, &g.f.head);
    ok(&g.trial().out);
    let quoted = g.only_comment(1).replacen("-->\n", "-->\nA log:\n", 1);
    g.prs.lock().unwrap().get_mut(&1).unwrap().comments[0] = quoted;
    assert_eq!(g.trial().tested(), ["1"]);
}

#[test]
fn a_trial_on_a_broken_main_blames_nobody() {
    let Some(g) = GitHub::new() else { return };
    g.label(1, &g.f.head);
    g.label(2, &g.head("two.txt"));
    let test = ("test-command", "false");
    let trial = g.trial_while(&[test], || {});
    assert_eq!(trial.out.status.code(), Some(3), "{:?}", trial.out);
    for n in [1, 2] {
        let text = g.says_trial(n, "this would have waited in the queue,**");
        assert!(
            text.contains("~~~text\ntests failed (exit status: 1)\n~~~"),
            "{text}"
        );
    }
    assert!(g.trial().tested().is_empty());
}

/// What the queue said meanwhile is newer than the trial.
#[test]
fn a_trial_says_nothing_about_what_left_the_queue_meanwhile() {
    let Some(g) = GitHub::new() else { return };
    g.label(1, &g.f.head);
    g.label(2, &g.head("two.txt"));
    let trial = g.trial_while(&[], || {
        let out = g.f.dequeue("2");
        ok(&out);
    });
    ok(&trial.out);
    g.says_trial(1, "this would have landed.**");
    assert!(g.only_comment(2).contains("In the merge queue"));
}

/// The fix command would push to the pull request's branch.
#[test]
fn a_trial_repairs_nothing() {
    let Some(g) = GitHub::new() else { return };
    g.label(1, &g.f.head);
    g.label(2, &g.head("bad.txt"));
    let ran = g.f.tmp.join("fixed");
    let fix = format!("touch {}", ran.display());
    let trial = g.trial_while(&[("fix-command", &fix), ("fix-timeout", "5")], || {});
    assert!(ok(&trial.out).contains("`fix-command` is not run"));
    assert!(!ran.exists());
    g.says_trial(2, "this would have been sent back.**");
}

/// A typo must not start landing.
#[test]
fn watch_only_is_true_or_false_and_nothing_else() {
    let f = Fixture::new();
    f.enqueue("1");
    let refs = f.remote_refs();
    let run = [("command", "run"), ("pr", ""), ("head", "")];
    for typo in ["", "yes", "True", "ture", "true ", "1"] {
        let input = [("test-command", "true"), ("watch-only", typo)];
        let out = f.action(&[&run[..], &input].concat());
        assert_eq!(out.status.code(), Some(1), "`{typo}`: {out:?}");
        let said = String::from_utf8_lossy(&out.stdout);
        assert_eq!(said.lines().count(), 1, "{said}");
        assert!(
            said.starts_with("::error title=yonk::`watch-only` must be"),
            "{said}"
        );
        assert_eq!(f.remote_refs(), refs, "`{typo}`");
        assert_eq!(f.before(), "");
    }
    // Off by default, and `false` is a real run.
    assert!(f.drain().contains("landed #1"));
}

#[test]
fn a_trial_can_test_with_a_workflow() {
    let Some(g) = GitHub::new() else { return };
    g.label(1, &g.f.head);
    let trial = g.trial_while(&[("test-workflow", "ci.yml")], || {});
    ok(&trial.out);
    assert_eq!(g.f.dispatched().len(), 1, "{:?}", trial.out);
    g.says_trial(1, "this would have landed.**");
}

/// The head of a pull request whose branch this clone never had.
#[test]
fn a_trial_fetches_a_head_that_is_only_on_github() {
    let Some(g) = GitHub::new() else { return };
    let head = g.f.head.clone();
    g.f.git(&["push", "-q", "origin", &format!("{head}:refs/pull/1/head")]);
    g.label(1, &head);
    let old = g.f.clone_dir();
    std::fs::rename(&old, g.f.tmp.join("old")).unwrap();
    let origin = g.f.tmp.join("origin.git");
    let mut cmd = Command::new("git");
    let url = format!("file://{}", origin.display());
    ok(&hermetic(cmd.args(["clone", "-q", &url]).arg(&old))
        .output()
        .unwrap());
    let trial = g.trial();
    assert_eq!(trial.tested(), ["1"], "{:?}", trial.out);
    g.says_trial(1, "this would have landed.**");
}

#[test]
fn a_trial_quotes_hostile_names_and_mentions_nobody() {
    let Some(g) = GitHub::new() else { return };
    // Two pull requests that add the same file with other contents.
    let name = "@octocat ~~~ `x`.txt";
    for (n, text) in [(1, "one\n"), (2, "two\n")] {
        g.f.git(&["checkout", "-q", "--detach", "origin/main"]);
        std::fs::write(g.f.clone_dir().join(name), text).unwrap();
        let head = g.f.commit(&format!("{n}.txt"));
        g.label(n, &head);
    }
    ok(&g.trial().out);
    let text = g.says_trial(2, "this would have been sent back.**");
    assert!(text.contains("octocat"), "{text}");
    assert!(!mentions(&text), "{text}");
    assert_eq!(text.matches("~~~").count(), 2, "{text}");
}
