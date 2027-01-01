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
const REVIEWS: &str = "- name: Read the reviews";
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
            // A test that needs it sets `OUT` or `REVIEWS` itself.
            "${{ steps.queue.outputs.out }}" | "${{ steps.reviews.outputs.file }}" => {
                return String::new()
            }
            // There is no event; a test of one sets `SENDER`.
            "${{ github.event.sender.login }}" => return String::new(),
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
        if ["base", "event", "title", "token"].contains(&name) {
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
    cmd.env("YONK_QUEUE_OUTAGE_WAIT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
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

    /// Run the Action's queue step with these inputs. There is no GitHub to
    /// confirm the entries: `queue_verify.rs` tests that.
    fn action(&self, inputs: &[(&str, &str)]) -> Output {
        std::fs::write(self.output_file(), "").unwrap();
        let trusted = [inputs, &[("verify-entries", "false")]].concat();
        self.step(QUEUE, &trusted, "", &[])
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
            // With YONK_APP on, the label queues nothing: a dispatched run does.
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
    /// Who opened it, and the reviews as GitHub answers them.
    author: String,
    reviews: Vec<Value>,
    /// GitHub fails to answer for its reviews.
    unread: bool,
    /// The repository and the branch it is made from, where a push moves its
    /// head.
    branch: Option<(PathBuf, String)>,
}

type Prs = Arc<Mutex<BTreeMap<u64, Pr>>>;

impl Pr {
    /// What `verify.sh` asks about pull request `n`. `ann`, who can push, added
    /// its labels.
    fn entry(&self, n: u64) -> Value {
        let head = self.branch.as_ref().map(|(repo, branch)| {
            let mut git = Command::new("git");
            git.arg("-C").arg(repo).args(["rev-parse", branch]);
            ok(&hermetic(&mut git).output().unwrap()).trim().to_string()
        });
        let head = head.unwrap_or_else(|| self.head.clone());
        let labels: Vec<Value> = self.labels.iter().map(|l| json!({"name": l})).collect();
        let added = self.labels.iter().map(|l| {
            let ann = json!({"__typename": "User", "login": "ann"});
            json!({"__typename": "LabeledEvent", "label": {"name": l}, "actor": ann})
        });
        json!({
            "number": n, "state": if self.closed { "CLOSED" } else { "OPEN" },
            "headRefOid": head, "baseRefName": "main",
            "isCrossRepository": false, "headRepository": {"id": "R_1"}, "reviewDecision": null,
            "labels": {"nodes": labels},
            "timelineItems": {"nodes": added.collect::<Vec<_>>()},
            "latestOpinionatedReviews": {
                "pageInfo": {"hasPreviousPage": false}, "nodes": self.reviews,
            },
        })
    }
}

/// Answers the two REST requests of `verify.sh`: main has no rules, and `ann`
/// can push.
fn answer_rest(path: &str) -> Value {
    match path {
        "/repos/o/r/rules/branches/main?per_page=100" => json!([]),
        "/repos/o/r/collaborators/ann/permission" => json!({"permission": "write"}),
        _ => panic!("unexpected request: {path}"),
    }
}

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
    } else if query.contains("fragment entry") {
        // `verify.sh`: all the queued pull requests at once.
        let numbers = query.split("pullRequest(number: ").skip(1);
        let numbers = numbers.map(|rest| rest.split(')').next().unwrap().parse().unwrap());
        let pulls: BTreeMap<String, Value> = numbers
            .map(|n: u64| (format!("p{n}"), prs.get(&n).map_or(Value::Null, |pr| pr.entry(n))))
            .collect();
        return json!({"data": {"repository": pulls}});
    } else if query.contains("latestOpinionatedReviews") {
        let n = vars["pr"].as_u64().expect("a number");
        let pr = &prs[&n];
        if pr.unread {
            return json!({
                "data": {"repository": {"pullRequest": null}},
                "errors": [{"message": "Something went wrong"}],
            });
        }
        return json!({"data": {"repository": {"pullRequest": {
            "number": n, "headRefOid": pr.head,
            "author": {"__typename": "User", "login": pr.author},
            "latestOpinionatedReviews": {"nodes": pr.reviews},
        }}}});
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

/// Reads one HTTP request, with a counted or a chunked body: its path if it is
/// a GET, else its body.
fn read_request(stream: &TcpStream) -> Option<Result<String, Value>> {
    let mut r = BufReader::new(stream);
    let mut first = String::new();
    r.read_line(&mut first).ok()?;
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
    if let Some(rest) = first.strip_prefix("GET ") {
        return Some(Ok(rest.split(' ').next().unwrap().to_string()));
    }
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
    Some(Err(serde_json::from_slice(&body).expect("valid JSON")))
}

/// The Action on a repository whose pull requests are on a fake GitHub.
struct GitHub {
    f: Fixture,
    api: String,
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
        let api = format!("http://{}", listener.local_addr().unwrap());
        let prs = Prs::default();
        let shared = Arc::clone(&prs);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let Some(request) = read_request(&stream) else {
                    continue;
                };
                let body = match request {
                    Ok(path) => answer_rest(&path),
                    Err(query) => answer(&mut shared.lock().unwrap(), &query),
                }
                .to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let f = Fixture::new();
        let url = format!("{api}/graphql");
        Some(GitHub { f, api, url, prs })
    }

    /// Run the Action as the runner does: the queue step, then the comment
    /// step if its `if` holds. Returns the queue step's result and what the
    /// comment step printed.
    fn run(&self, inputs: &[(&str, &str)]) -> (Output, String) {
        let command = inputs.iter().find(|(k, _)| *k == "command").unwrap().1;
        assert_eq!(
            value(&block(&action(), REVIEWS), "if"),
            "${{ inputs.command == 'run' }}"
        );
        let (file, warnings) = match command {
            "run" => self.read_reviews(inputs),
            _ => Default::default(),
        };
        std::fs::write(self.f.output_file(), "").unwrap();
        let mut all = inputs.to_vec();
        all.push(("token", TOKEN));
        let env = [
            ("REVIEWS", file.as_str()),
            ("GITHUB_REPOSITORY", "o/r"),
            ("GITHUB_API_URL", &self.api),
            ("GITHUB_GRAPHQL_URL", &self.url),
            ("NO_PROXY", "127.0.0.1"),
            ("YONK_QUEUE_VERIFY_PAUSE", "0"),
        ];
        let queue = self.f.step(QUEUE, &all, "", &env);
        let (before, why) = (self.f.before(), self.f.out());
        assert_eq!(
            value(&block(&action(), COMMENT), "if"),
            "${{ always() && ((inputs.command == 'enqueue' && steps.queue.outcome == 'success') \
             || (inputs.command == 'run' && inputs.watch-only == 'false' \
             && steps.queue.outputs.before != '') \
             || (inputs.command != 'run' && steps.queue.outputs.out != '')) }}"
        );
        let comments = match command {
            "run" => !before.is_empty(),
            "enqueue" if queue.status.success() => true,
            _ => !why.is_empty(),
        };
        if !comments {
            return (queue, warnings);
        }
        (queue, warnings + &self.comment(inputs, &before, &why))
    }

    /// Run the step that reads the reviews: the file it wrote, and its log.
    fn read_reviews(&self, inputs: &[(&str, &str)]) -> (String, String) {
        let mut inputs = inputs.to_vec();
        inputs.push(("token", TOKEN));
        let env = [
            ("GITHUB_REPOSITORY", "o/r"),
            ("GITHUB_GRAPHQL_URL", self.url.as_str()),
            ("NO_PROXY", "127.0.0.1"),
            ("TMPDIR", self.f.tmp.path().to_str().unwrap()),
        ];
        std::fs::write(self.f.output_file(), "").unwrap();
        let out = self.f.step(REVIEWS, &inputs, "", &env);
        let log = ok(&out) + &stderr(&out);
        assert!(!log.contains(TOKEN), "{log}");
        (self.f.output("file="), log)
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

/// A repository with a rule that asks for a review of `guarded.txt`, and pull
/// request 1 by `ann`, which adds it. Returns its head.
fn guarded() -> Option<(GitHub, String)> {
    let g = GitHub::new()?;
    let policy = r#"{ "rules": [
        { "name": "guard", "effect": "review", "paths": ["guarded.txt"], "message": "ask @sec" }
    ] }"#;
    g.f.git(&["checkout", "-q", "--detach", "origin/main"]);
    std::fs::create_dir_all(g.f.clone_dir().join(".yonk")).unwrap();
    std::fs::write(g.f.clone_dir().join(".yonk/policy.json"), policy).unwrap();
    g.f.commit("policy.txt");
    g.f.git(&["push", "-q", "origin", "HEAD:refs/heads/main"]);
    g.f.git(&["fetch", "-q", "origin"]);
    let head = g.head("guarded.txt");
    g.label(1, &head);
    g.change(1, |pr| pr.author = "ann".into());
    Some((g, head))
}

fn approval(login: &str, commit: &str) -> Value {
    json!({
        "state": "APPROVED", "authorCanPushToRepository": true, "commit": {"oid": commit},
        "author": {"__typename": "User", "login": login},
    })
}

impl GitHub {
    fn change(&self, n: u64, change: impl FnOnce(&mut Pr)) {
        change(self.prs.lock().unwrap().get_mut(&n).unwrap());
    }

    /// The `run` job; returns what the steps around the queue logged.
    fn drain_log(&self) -> String {
        let (out, log) = self.run(&[
            ("command", "run"),
            ("pr", ""),
            ("head", ""),
            ("test-command", "true"),
        ]);
        ok(&out);
        log
    }
}

#[test]
fn a_review_rule_waits_for_an_approval_on_github() {
    let Some((g, head)) = guarded() else { return };
    // It blocks nobody.
    g.label(2, &g.head("other.txt"));
    ok(&g.drain("true"));
    assert!(g.only_comment(2).contains("Landed on `main`"));
    let comment = g.only_comment(1);
    assert!(comment.contains("waiting for a person's approval"), "{comment}");
    assert!(comment.contains("by rule guard"), "{comment}");
    assert!(comment.contains(&head[..10]), "{comment}");
    assert!(!mentions(&comment), "{comment}");
    assert_eq!(g.pr(1).labels, ["bug", "queue"], "it stays queued");

    // Approved, but the head moves on: queued again, it waits again.
    g.change(1, |pr| pr.reviews = vec![approval("bob", &head)]);
    g.f.git(&["checkout", "-q", "--detach", &head]);
    let newer = g.f.commit("more.txt");
    g.event(1, "synchronize", "main");
    g.label(1, &newer);
    ok(&g.drain("true"));
    let comment = g.only_comment(1);
    assert!(comment.contains("bob (approved another commit)"), "{comment}");

    g.change(1, |pr| pr.reviews = vec![approval("bob", &newer)]);
    ok(&g.drain("true"));
    let comment = g.only_comment(1);
    assert!(comment.contains("Landed on `main`"), "{comment}");
    assert!(g.f.queued().is_empty());
}

/// CI is down as well: the comment names what the pull request waits for.
#[test]
fn a_missing_approval_is_told_before_an_outage() {
    let Some((g, _)) = guarded() else { return };
    g.label(2, &g.head("other.txt"));
    let out = g.drain("exit 75");
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    let comment = g.only_comment(1);
    assert!(comment.contains("waiting for a person's approval"), "{comment}");
    assert!(!comment.contains("CI could not be reached"), "{comment}");
    let comment = g.only_comment(2);
    assert!(comment.contains("waiting: CI could not be reached since 20"), "{comment}");
    assert!(!comment.contains("approval"), "{comment}");
    assert_eq!(g.f.queued(), [1, 2]);
}

#[test]
fn an_approval_that_does_not_count_keeps_it_waiting() {
    let Some((g, head)) = guarded() else { return };
    let main = g.f.main();
    let but = |key: &str, value: Value| {
        let mut review = approval("bob", &head);
        review[key] = value;
        review
    };
    let bot = json!({"__typename": "Bot", "login": "ci"});
    for (review, want) in [
        (but("state", json!("DISMISSED")), "bob (dismissed)"),
        (but("author", bot), "ci (not a person's account)"),
        (approval("ann", &head), "ann (opened the pull request)"),
        (
            but("authorCanPushToRepository", json!(false)),
            "bob (can't push to this repository)",
        ),
    ] {
        g.change(1, |pr| pr.reviews = vec![review]);
        let log = g.drain_log();
        assert!(!log.contains("::warning"), "{log}");
        let comment = g.only_comment(1);
        assert!(comment.contains(want), "{comment} has no {want:?}");
        assert_eq!((g.f.main(), g.f.queued()), (main.clone(), vec![1]));
    }
}

#[test]
fn reviews_that_cannot_be_read_keep_it_waiting() {
    let Some((g, head)) = guarded() else { return };
    let main = g.f.main();
    g.change(1, |pr| {
        pr.reviews = vec![approval("bob", &head)];
        pr.unread = true;
    });
    // Another pull request's answer is not lost with it.
    let other = g.head("other.txt");
    g.f.git(&["mv", "other.txt", "guarded.txt"]);
    let other = g.f.commit(&other[..7]);
    g.label(2, &other);
    g.change(2, |pr| {
        pr.author = "ann".into();
        pr.reviews = vec![approval("bob", &other)];
    });
    let log = g.drain_log();
    assert!(log.contains("::warning"), "{log}");
    assert!(log.contains("Something went wrong"), "{log}");
    let comment = g.only_comment(1);
    assert!(comment.contains("could not be read"), "{comment}");
    assert!(g.only_comment(2).contains("Landed on"));
    assert_ne!(g.f.main(), main);
    assert_eq!(g.f.queued(), [1]);

    // The step itself failed: no file.
    let main = g.f.main();
    ok(&g.f.drain_output());
    assert_eq!((g.f.main(), g.f.queued()), (main, vec![1]));
}

#[test]
fn a_release_without_reviews_still_runs_the_queue() {
    let f = Fixture::new();
    let inputs = [("command", "run"), ("pr", ""), ("head", "")];
    let args = yonk_args(&f, &inputs);
    assert!(!args.iter().any(|a| a.starts_with("--reviews")), "{args:?}");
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
    let labeled = Pr {
        labels: vec!["queue".into()],
        head: two.clone(),
        ..Pr::default()
    };
    g.prs.lock().unwrap().insert(2, labeled);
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

/// On by default: what is in the queue lands only if GitHub confirms it.
#[test]
fn an_entry_that_github_does_not_confirm_is_sent_back() {
    let Some(g) = GitHub::new() else { return };
    g.label(1, &g.f.head);
    let env = g.f.tmp.join("env");
    // Written to the queue by hand: another commit than the labeled one.
    let two = g.head("two.txt");
    g.label(2, &two);
    let forged = g.head("forged.txt");
    let mut enqueue = Command::new(YONK);
    enqueue
        .args(["queue", "--remote", "origin", "enqueue", "--pr", "2"])
        .args(["--head", &forged])
        .current_dir(g.f.clone_dir());
    ok(&hermetic(&mut enqueue).output().unwrap());
    let test = format!("test ! -e forged.txt && env > '{}'", env.display());
    let out = g.drain(&test);
    let said = ok(&out);
    assert!(said.contains("landed #1 as "), "{said}");
    assert!(g.only_comment(1).contains("Landed on `main`"));
    let comment = g.only_comment(2);
    let why = "not confirmed: the queued commit is not the head of the pull request";
    assert!(comment.contains("Sent back"), "{comment}");
    assert!(comment.contains(why), "{comment}");
    assert_eq!(g.pr(2).labels, ["bug"]);
    // The tests run without the token.
    let env = std::fs::read_to_string(env).unwrap();
    assert!(!env.contains(TOKEN) && !env.contains("VERIFY_TOKEN"), "{env}");

    // Unless the team trusts the queue.
    g.label(3, &g.head("three.txt"));
    g.change(3, |pr| pr.labels.clear());
    let (out, _) = g.run(&[
        ("command", "run"),
        ("pr", ""),
        ("head", ""),
        ("test-command", "true"),
        ("verify-entries", "false"),
    ]);
    assert!(ok(&out).contains("landed #3"), "{out:?}");
}

#[test]
fn verify_entries_and_forks_are_true_or_false_and_nothing_else() {
    let Some(g) = GitHub::new() else { return };
    g.label(1, &g.f.head);
    let refs = g.f.remote_refs();
    for (name, value) in [("verify-entries", "no"), ("verify-entries", ""), ("forks", "yes")] {
        let (out, _) = g.run(&[
            ("command", "run"),
            ("pr", ""),
            ("head", ""),
            ("test-command", "true"),
            (name, value),
        ]);
        assert_eq!(out.status.code(), Some(1), "{name}: {value}");
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(said.contains("must be `true` or `false`"), "{said}");
        assert_eq!(g.f.remote_refs(), refs);
    }
}

/// It still runs the queue, says what is missing, and gives no token to a yonk
/// that would pass it on to the tests.
#[test]
fn a_release_without_verify_cmd_warns_and_gets_no_token() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let old = f.tmp.join("old-yonk");
    let text = "#!/bin/sh\ncase \"$*\" in *--help*) echo --max-batch ;; *) env; echo \"args: $*\" ;; esac\n";
    std::fs::write(&old, text).unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
    let inputs = [("command", "run"), ("pr", ""), ("head", ""), ("token", TOKEN)];
    let env = [("YONK", old.to_str().unwrap())];
    std::fs::write(f.output_file(), "").unwrap();
    let said = ok(&f.step(QUEUE, &inputs, "", &env));
    assert!(said.contains("::warning title=yonk::this yonk release has no `--verify-cmd`"));
    let run = said.rsplit("GITHUB_OUTPUT=").next().unwrap();
    assert!(said.contains("args: queue --remote origin --main main run"), "{said}");
    assert!(!said.contains("--verify-cmd bash"), "{said}");
    assert!(!run.contains(TOKEN), "{run}");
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
        // The fake `gh` knows only the workflow.
        all.push(("verify-entries", "false"));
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

/// `extra-workflow` only sets two variables for the program at `yonk-path`.
#[test]
fn an_extra_workflow_is_for_another_program() {
    use std::os::unix::fs::PermissionsExt;
    let mut f = Fixture::new();
    f.enqueue_file("1", "bad.txt");
    let extra = ("extra-workflow", ".github/workflows/extra.yml");
    // yonk starts only the test workflow: two runs, as without it.
    ok(&f.run_with_fake_gh(&[("test-workflow", "ci.yml"), ("retries", "0"), extra]));
    assert_eq!(f.dispatched().len(), 2);
    assert!(f.queued().is_empty());

    let program = f.tmp.join("other");
    let print = "#!/bin/sh\n[ \"$6\" = run ] || exit 0\n\
                 echo \"got ${YONK_QUEUE_EXTRA_WORKFLOW-none} ${YONK_QUEUE_WHOLE_LOGS-none}\"\n";
    std::fs::write(&program, print).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let inputs = [
        ("command", "run"),
        ("pr", ""),
        ("head", ""),
        ("test-workflow", "ci.yml"),
        ("verify-entries", "false"),
        extra,
    ];
    let env = [("YONK", program.to_str().unwrap())];
    let said = ok(&f.step(QUEUE, &inputs, "", &env));
    assert!(said.contains("got extra.yml 1\n"), "{said}");
    let said = ok(&f.step(QUEUE, &inputs[..5], "", &env));
    assert!(said.contains("got none none\n"), "{said}");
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
        (
            vec![("extra-workflow", "extra.yml")],
            "`extra-workflow` needs `test-workflow`",
        ),
        (
            vec![
                ("test-workflow", "ci.yml"),
                ("extra-workflow", hostile.as_str()),
            ],
            "`extra-workflow` is not the file name of a workflow",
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
        let labeled = Pr {
            labels: vec!["queue".into()],
            head: head.to_string(),
            ..Pr::default()
        };
        let number = n.parse().unwrap();
        g.prs.lock().unwrap().insert(number, labeled);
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
fn an_outage_comments_that_it_is_nobodys_fault() {
    let Some(g) = GitHub::new() else { return };
    g.label(1, &g.f.head);
    let out = g.drain("echo 'no answer from @github'; exit 75");
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("::error title=yonk::CI or GitHub could not"), "{said}");
    let comment = g.only_comment(1);
    let start = "In the merge queue, waiting: CI could not be reached since 20";
    assert!(comment.contains(start), "{comment}");
    assert!(comment.contains(" UTC. That is not the fault of this pull request"));
    let (_, text) = comment.split_once("**yonk**").unwrap(); // the logo has a URL
    assert!(!text.contains("github"), "no log: {comment}");
    assert_eq!(g.pr(1).labels, ["bug", "queue"]);
    assert_eq!(g.f.queued(), [1]);

    ok(&g.drain("true"));
    assert!(g.only_comment(1).contains("Landed on `main`"));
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
    let origin = g.f.tmp.join("origin.git");
    for (n, branch) in [(1, "fixed"), (2, "stuck")] {
        g.change(n, |pr| pr.branch = Some((origin.clone(), branch.into())));
    }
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
        // It changed after the landing, which these requests can't tell apart.
        ("verify-entries", "false"),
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

/// So it does in a trial.
#[test]
fn a_trial_gets_the_report_url_too() {
    let Some(g) = GitHub::new() else { return };
    g.label(1, &g.f.head);
    let url = ("report-url", "https://reports.invalid/batches");
    let trial = g.trial_while(&[url], || {});
    ok(&trial.out);
    // No OIDC token here, so it says so and sends nothing.
    assert!(stderr(&trial.out).contains("id-token: write"), "{:?}", trial.out);
    g.says_trial(1, "this would have landed");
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
    let new = fake("new", "--max-batch --method --ci-changes --watch-only --record");
    let install = |yonk: &std::path::Path, command: &str, inputs: [&str; 4]| {
        let [method, ci_changes, watch_only, record] = inputs;
        Command::new("bash")
            .args(["-e", "-c", &script])
            .env("YONK_PATH", yonk)
            .env("COMMAND", command)
            .env("METHOD", method)
            .env("CI_CHANGES", ci_changes)
            .env("WATCH_ONLY", watch_only)
            .env("QUEUE_RECORD", record)
            .env("GITHUB_OUTPUT", dir.path().join("out"))
            .env("GITHUB_PATH", dir.path().join("path"))
            .output()
            .unwrap()
    };
    for (inputs, input) in [
        (["squash", "allow", "false", "false"], "`method`"),
        (["merge", "send-back", "false", "false"], "`ci-changes`"),
        (["merge", "allow", "true", "false"], "`watch-only`"),
        (["merge", "allow", "false", "true"], "`record`"),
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
        (&old, "run", ["merge", "allow", "false", "false"]),
        (&old, "run", ["", "", "false", "false"]),
        (&old, "enqueue", ["squash", "send-back", "true", "true"]),
        (&new, "run", ["squash", "send-back", "true", "true"]),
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

const AGAIN: &str = "- name: Start the queue again";

impl Fixture {
    /// Run the Action's `run` with `stop-after` as the runner does: the queue
    /// step, `between`, then the step that starts the workflow again, if its
    /// `if` holds. Returns both results.
    fn run_again(
        &self,
        inputs: &[(&str, &str)],
        between: impl FnOnce(),
    ) -> (Output, Option<Output>) {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            value(&block(&action(), AGAIN), "if"),
            "${{ !cancelled() && inputs.command == 'run' && inputs.watch-only == 'false' \
             && steps.queue.outcome == 'success' && steps.queue.outputs.again == 'true' }}"
        );
        let bin = self.tmp.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("gh"), DEPLOY_GH).unwrap();
        std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let mut all = vec![("command", "run"), ("pr", ""), ("head", ""), ("token", TOKEN)];
        all.extend([("max-batch", "1"), ("stop-after", "4")]);
        for (k, v) in inputs {
            all.retain(|(name, _)| name != k);
            all.push((k, v));
        }
        let queue = self.action(&all);
        let again = self.output("again=") == "true";
        if !again || !queue.status.success() {
            return (queue, None);
        }
        between();
        let env = [
            ("PATH", path.as_str()),
            ("GITHUB_REPOSITORY", "o/r"),
            ("GITHUB_WORKFLOW_REF", "o/r/.github/workflows/my-queue.yml@refs/heads/trunk"),
        ];
        let out = self.step(AGAIN, &all, "", &env);
        assert!(!format!("{out:?}").contains(TOKEN), "{out:?}");
        (queue, Some(out))
    }

    fn two_queued() -> Fixture {
        let mut f = Fixture::new();
        f.enqueue("1");
        f.enqueue_file("2", "two.txt");
        f
    }
}

/// A test, which outlasts the limit of 4 second.
const SLOW: (&str, &str) = ("test-command", "sleep 5");

#[test]
fn a_run_that_stops_for_the_time_starts_its_own_workflow_again() {
    let f = Fixture::two_queued();
    let (out, again) = f.run_again(&[SLOW], || {});
    assert!(ok(&out).contains("stopped for the time limit of 4 s; 1 still queued: #2"));
    ok(&again.expect("started again"));
    // Its own file, on the branch it runs from.
    let start = start_of("my-queue.yml").replace("ref=main", "ref=trunk");
    assert_eq!(f.starts(), [start]);
}

#[test]
fn a_run_with_nothing_left_or_no_limit_is_not_started_again() {
    let f = Fixture::new();
    let (out, again) = f.run_again(&[SLOW], || {});
    assert!(ok(&out).contains("queue empty") && again.is_none());
    f.enqueue("1");
    let (out, again) = f.run_again(&[SLOW], || {});
    assert!(ok(&out).contains("queue empty") && again.is_none());

    let f = Fixture::two_queued();
    let (out, again) = f.run_again(&[SLOW, ("stop-after", "")], || {});
    assert!(ok(&out).contains("queue empty") && again.is_none());
    assert!(f.starts().is_empty());
}

#[test]
fn a_queue_that_is_paused_or_emptied_is_not_started_again() {
    // Paused before the run, and while it tested.
    let f = Fixture::two_queued();
    ok(&f.action(&[("command", "pause"), ("pr", ""), ("head", ""), ("reason", "freeze")]));
    let (out, again) = f.run_again(&[SLOW], || {});
    assert!(ok(&out).contains("the queue is paused") && again.is_none());

    let f = Fixture::two_queued();
    // In the clone: the path of `origin` is relative.
    let clone = f.clone_dir();
    let pause = format!(
        "sleep 5; cd '{}' && '{YONK}' queue --remote origin pause --reason freeze",
        clone.display()
    );
    let (out, again) = f.run_again(&[("test-command", &pause)], || {});
    assert!(ok(&out).contains("the queue is paused") && again.is_none());

    // After the run ended.
    let f = Fixture::two_queued();
    let (_, again) = f.run_again(&[SLOW], || {
        ok(&f.action(&[("command", "pause"), ("pr", ""), ("head", ""), ("reason", "freeze")]));
    });
    assert!(ok(&again.unwrap()).contains("the queue is paused"));
    assert!(f.starts().is_empty());

    let f = Fixture::two_queued();
    let (_, again) = f.run_again(&[SLOW], || {
        ok(&f.dequeue("2"));
    });
    assert!(ok(&again.unwrap()).contains("nothing is queued"));
    assert!(f.starts().is_empty());

    // What is queued still lands while the queue drains.
    let f = Fixture::two_queued();
    let drain = [("reason", "freeze"), ("drain", "true")];
    let pause = [&[("command", "pause"), ("pr", ""), ("head", "")][..], &drain].concat();
    ok(&f.action(&pause));
    let (_, again) = f.run_again(&[SLOW], || {});
    ok(&again.expect("started again"));
    assert_eq!(f.starts().len(), 1);
}

#[test]
fn a_run_that_cannot_test_or_gets_nowhere_is_not_started_again() {
    let f = Fixture::two_queued();
    let (out, again) = f.run_again(&[("test-command", "sleep 5; exit 75")], || {});
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    assert!(again.is_none());

    // The first try fails, and the second does not fit: the next run would do
    // just the same.
    let f = Fixture::two_queued();
    let (out, again) = f.run_again(&[("test-command", "sleep 5; exit 1")], || {});
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(stderr(&out).is_empty() || !stderr(&out).contains("::error"));
    assert!(String::from_utf8_lossy(&out.stdout).contains("was not enough to finish one batch"));
    assert!(again.is_none() && f.queued() == [1, 2]);
}

#[test]
fn a_queue_that_cannot_be_started_again_fails_and_says_why() {
    for (refusal, why) in [
        ("gh: Workflow does not have 'workflow_dispatch' trigger (HTTP 422)", "no `workflow_dispatch`"),
        ("gh: Resource not accessible by integration (HTTP 403)", "`actions: write`"),
        ("gh: Server Error\n::error::x (HTTP 500)", "gh: Server Error"),
    ] {
        let f = Fixture::two_queued();
        std::fs::create_dir_all(f.tmp.join("bin")).unwrap();
        std::fs::write(f.tmp.join("bin/refuse"), refusal).unwrap();
        let (_, again) = f.run_again(&[SLOW], || {});
        let again = again.unwrap();
        assert!(!again.status.success());
        let said = String::from_utf8_lossy(&again.stdout);
        let errors: Vec<&str> = said.lines().filter(|l| l.starts_with("::error")).collect();
        assert!(matches!(errors[..], [one] if one.contains(why)), "{said}");
    }
}

/// A release from before the flag still runs the queue, with a warning.
#[test]
fn a_release_without_stop_after_still_runs_the_queue() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let (fake, log) = (f.tmp.join("old-yonk"), f.tmp.join("args"));
    std::fs::write(&fake, "#!/bin/sh\nprintf '%s ' \"$@\" > \"$ARGS_LOG\"\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let env = [("YONK", fake.to_str().unwrap()), ("ARGS_LOG", log.to_str().unwrap())];
    let inputs = [("command", "run"), ("pr", ""), ("head", ""), ("stop-after", "3000")];
    let out = ok(&f.step(QUEUE, &inputs, "", &env));
    assert!(out.contains("no `--stop-after`"), "{out}");
    let args = std::fs::read_to_string(&log).unwrap();
    assert!(args.contains(" run ") && !args.contains("--stop-after"), "{args}");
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
    /// The Action's `run` with `watch-only: true`, as the runner does it: the
    /// reviews, what is left to try, the queue step, then the comments. `between` runs while
    /// the trial does. The remote and the labels are the same afterwards.
    fn trial_while(&self, inputs: &[(&str, &str)], between: impl FnOnce()) -> Trial {
        let action = action();
        let steps = [REVIEWS, LEFT, QUEUE, TRIED].map(|s| action.find(s).expect(s));
        assert!(steps.windows(2).all(|w| w[0] < w[1]), "the order of the steps: {steps:?}");
        assert_eq!(
            value(&block(&action, REVIEWS), "if"),
            "${{ inputs.command == 'run' }}"
        );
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
            ("GITHUB_API_URL", self.api.as_str()),
            ("NO_PROXY", "127.0.0.1"),
            ("YONK_QUEUE_VERIFY_PAUSE", "0"),
            ("RUNNER_TEMP", temp.as_str()),
        ];
        let (refs, before) = (self.f.remote_refs(), self.prs.lock().unwrap().clone());

        let (reviews, mut log) = self.read_reviews(&all);
        std::fs::write(self.f.output_file(), "").unwrap();
        let left = self.f.step(LEFT, &all, "", &env);
        log += &(ok(&left) + &stderr(&left));
        let [dir, main, prs] = ["dir=", "main=", "left="].map(|k| self.f.output(k));
        env.extend([
            ("TRIAL_DIR", dir.as_str()),
            ("TRIAL_MAIN", &main),
            ("TRIAL_LEFT", &prs),
        ]);
        std::fs::write(self.f.output_file(), "").unwrap();
        let path = self.f.fake_gh();
        let mut with_ci = env.clone();
        with_ci.push(("REVIEWS", reviews.as_str()));
        if inputs.iter().any(|(k, _)| *k == "test-workflow") {
            // The fake `gh` knows only the workflow.
            all.push(("verify-entries", "false"));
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
            assert_eq!(now.closes, pr.closes, "#{n}");
        }
        assert!(!log.contains(TOKEN), "{log}");
        assert!(!log.contains("::warning"), "{log}");
        Trial { out, log }
    }

    /// The clone is a new one, with only what the remote's branches hold.
    fn fresh_checkout(&self) {
        let old = self.f.clone_dir();
        std::fs::rename(&old, self.f.tmp.join("old")).unwrap();
        let origin = self.f.tmp.join("origin.git");
        let mut cmd = Command::new("git");
        let url = format!("file://{}", origin.display());
        ok(&hermetic(cmd.args(["clone", "-q", &url]).arg(&old))
            .output()
            .unwrap());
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
    g.fresh_checkout();
    let trial = g.trial();
    assert_eq!(trial.tested(), ["1"], "{:?}", trial.out);
    g.says_trial(1, "this would have landed.**");
}

/// The queue needs the heads of the squash commits on main that a pull request
/// doesn't have yet, and their branches are gone.
#[test]
fn a_trial_has_the_heads_of_squashed_pull_requests() {
    let Some(g) = GitHub::new() else { return };
    let (one, two) = (g.f.head.clone(), g.head("two.txt"));
    for (n, head) in [(1, &one), (2, &two)] {
        let spec = format!("{head}:refs/pull/{n}/head");
        g.f.git(&["push", "-q", "origin", &spec]);
    }
    squash_land(&g, |_| {});
    g.label(2, &two);
    g.fresh_checkout();
    let here = |head: &str| {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(g.f.clone_dir()).args(["cat-file", "-e", head]);
        hermetic(&mut cmd).output().unwrap().status.success()
    };
    assert!(!here(&one), "the clone must lack the head of #1");

    let trial = g.trial();
    assert_eq!(trial.tested(), ["2"], "{:?}", trial.out);
    g.says_trial(2, "this would have landed.**");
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

/// `trial_while` checks after each one that no ref of the remote changed, the
/// queue's own included.
#[test]
fn a_trial_waits_for_an_approval_and_then_tries_it() {
    let Some((g, head)) = guarded() else { return };
    g.label(2, &g.head("other.txt"));
    let main = g.f.main();

    let first = g.trial();
    ok(&first.out);
    assert_eq!(first.tested(), ["2"]);
    g.says_trial(2, "this would have landed.**");
    let text = g.says_trial(1, "this would wait for a person's approval.**");
    assert!(text.contains("by rule guard"), "{text}");
    assert!(text.contains(&head[..10]), "{text}");
    assert_eq!(text.matches("~~~").count(), 2, "{text}");
    assert!(!mentions(&text), "{text}");
    assert!(!text.contains("yonk-queue-trial"), "marked as tried: {text}");
    assert_eq!(g.f.queued(), [1, 2]);

    // Still no approval: it waits again, and the comment stays as it is.
    let again = g.trial();
    ok(&again.out);
    assert!(again.tested().is_empty(), "{:?}", again.tested());
    assert!(!again.log.contains("#1 was tried"), "{}", again.log);
    assert_eq!(g.only_comment(1), text);

    // Approved, and main has not moved.
    g.change(1, |pr| pr.reviews = vec![approval("bob", &head)]);
    let approved = g.trial();
    ok(&approved.out);
    assert_eq!(approved.tested(), ["1"]);
    let text = g.says_trial(1, "this would have landed.**");
    assert!(!text.contains("approval"), "{text}");
    assert_eq!((g.f.main(), g.f.queued()), (main, vec![1, 2]));

    // Now it was tried.
    let last = g.trial();
    assert!(last.stdout().contains("nothing to try"), "{:?}", last.out);
    assert!(last.log.contains("#1 was tried"), "{}", last.log);
}

/// That main is broken is no reason to call a waiting pull request tried.
#[test]
fn a_trial_on_a_broken_main_still_says_who_waits() {
    let Some((g, _)) = guarded() else { return };
    g.label(2, &g.head("other.txt"));
    let trial = g.trial_while(&[("test-command", "false")], || {});
    assert_eq!(trial.out.status.code(), Some(3), "{:?}", trial.out);
    g.says_trial(2, "this would have waited in the queue,**");
    let text = g.says_trial(1, "this would wait for a person's approval.**");
    assert!(!text.contains("yonk-queue-trial"), "{text}");
}

/// Pausing and resuming change the comment of every queued pull request, and
/// the first run after a pause or resume from a terminal does the same.
#[test]
fn a_pause_is_said_on_every_queued_pull_request() {
    let Some(g) = GitHub::new() else { return };
    let two = g.head("two.txt");
    let three = g.head("three.txt");
    g.label(1, &g.f.head);
    g.label(2, &two);
    let switch = |command: &str, more: &[(&str, &str)]| {
        let inputs = [&[("command", command), ("pr", ""), ("head", "")], more].concat();
        g.run(&inputs)
    };
    // The reason is text: it runs nothing, and mentions nobody.
    let reason = "release `4.2` $(touch ran) @team";
    let (out, log) = switch("pause", &[("reason", reason)]);
    ok(&out);
    assert!(!log.contains("::warning"), "{log}");
    assert!(!g.f.clone_dir().join("ran").exists());
    let paused = "In the merge queue, which is paused. This pull request keeps its place";
    for n in [1, 2] {
        let comment = g.only_comment(n);
        assert!(comment.contains(paused), "{comment}");
        assert!(comment.contains("\nPaused by "), "{comment}");
        assert!(comment.contains(": release `4.2` $(touch ran) @\u{200b}team"), "{comment}");
        assert_eq!(g.pr(n).labels, ["bug", "queue"]);
    }
    g.label(3, &three);
    assert!(g.only_comment(3).contains(paused));
    let main = g.f.main();
    ok(&g.drain("exit 9"));
    assert_eq!((g.f.main(), g.f.queued()), (main, vec![1, 2, 3]));

    ok(&switch("resume", &[]).0);
    for n in [1, 2, 3] {
        let comment = g.only_comment(n);
        assert!(comment.contains("In the merge queue. This comment changes"), "{comment}");
    }

    // Draining, from the terminal: the run says it.
    let queue = |args: &[&str]| {
        let mut cmd = Command::new(YONK);
        cmd.current_dir(g.f.clone_dir()).args(["queue", "--remote", "origin"]);
        ok(&hermetic(cmd.args(args)).output().unwrap());
    };
    queue(&["dequeue", "--pr", "3"]);
    queue(&["pause", "--reason", "freeze", "--drain"]);
    g.label(3, &three);
    assert_eq!(g.drain("exit 75").status.code(), Some(4));
    let comment = g.only_comment(1);
    assert!(comment.contains("this one was queued before and still lands"), "{comment}");
    assert!(comment.contains("\nPaused for new pull requests by "), "{comment}");
    ok(&g.drain("true"));
    assert!(g.only_comment(1).contains("Landed"));
    assert!(g.only_comment(3).contains(paused));

    // Resumed from the terminal: the next run says that too, also where it
    // lands nothing.
    queue(&["resume"]);
    assert_eq!(g.drain("exit 75").status.code(), Some(4));
    assert!(!g.only_comment(3).contains("paused"), "{}", g.only_comment(3));
}

#[test]
fn a_pause_with_a_wrong_input_changes_nothing() {
    let f = Fixture::new();
    f.enqueue("1");
    for inputs in [
        [("command", "pause"), ("reason", "x"), ("drain", "yes")],
        [("command", "pause"), ("reason", ""), ("drain", "false")],
    ] {
        let inputs = [&inputs[..], &[("pr", ""), ("head", "")]].concat();
        let out = f.action(&inputs);
        assert!(!out.status.success(), "{inputs:?}");
    }
    let log = f.git(&["log", "--format=%s", "refs/yonk/queue"]);
    assert!(!log.contains("pause"), "{log}");
}

const RULES: &str = "/repos/o/r/rules/branches/main";
const BRANCH_RULES: &str =
    "/repos/o/r/rules/branches/yonk-queue%2F0000000000000000000000000000000000000000";
const WORKFLOWS: &str = "/repos/o/r/contents/.github/workflows";
const POLICIES: &str = "/repos/o/r/actions/policies";
const QUEUE_FILE: &str = "/repos/o/r/contents/.github/workflows/yonk-queue.yml";
const CI_FILE: &str = "/repos/o/r/contents/.github/workflows/ci.yml";
const DOCTOR_CI: &str = "name: CI\non:\n  push:\n  workflow_dispatch:   # for the queue\njobs:\n  test:\n    name: unit tests\n    runs-on: ubuntu-latest\n    steps:\n      - name: not a job\n        run: true\n  lint:\n    runs-on: ubuntu-latest\n";

/// The REST API as `doctor.sh` sees it: an answer for each path, 404 for any
/// other, and every request that came in.
struct Rest {
    f: Fixture,
    url: String,
    answers: Arc<Mutex<BTreeMap<String, (u16, String)>>>,
    requests: Arc<Mutex<Vec<(String, String)>>>,
}

fn policy(enforcement: &str, path: &str, events: &[&str]) -> Value {
    json!({
        "enforcement": enforcement,
        "conditions": {"workflow_path": {"include": [path], "exclude": []}},
        "rules": [{"type": "restrict_action_events", "parameters": {"allowed_events": events}}],
    })
}

fn required_checks(names: &[(&str, Option<u64>)]) -> Value {
    let checks: Vec<Value> = names
        .iter()
        .map(|(c, id)| json!({"context": c, "integration_id": id}))
        .collect();
    json!([{"type": "required_status_checks", "parameters": {"required_status_checks": checks}}])
}

impl Rest {
    /// A public repository that is set up right. None (skip) without `gh`.
    fn new() -> Option<Rest> {
        let f = GitHub::new()?.f;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let answers: Arc<Mutex<BTreeMap<String, (u16, String)>>> = Default::default();
        let requests: Arc<Mutex<Vec<(String, String)>>> = Default::default();
        let (served, seen) = (Arc::clone(&answers), Arc::clone(&requests));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
                let Some(first) = lines.next() else { continue };
                let authorized = lines
                    .take_while(|l| !l.is_empty())
                    .any(|l| l.eq_ignore_ascii_case(&format!("authorization: token {TOKEN}")));
                let mut words = first.split(' ');
                let method = words.next().unwrap().to_string();
                let path = words.next().unwrap().to_string();
                let bare = path.split('?').next().unwrap().to_string();
                seen.lock().unwrap().push((method, path));
                let (status, body) = match served.lock().unwrap().get(&bare) {
                    _ if !authorized => (401, r#"{"message":"Bad credentials"}"#.to_string()),
                    Some(answer) => answer.clone(),
                    None => (404, r#"{"message":"Not Found"}"#.to_string()),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let rest = Rest {
            f,
            url,
            answers,
            requests,
        };
        rest.json("/repos/o/r", json!({"visibility": "public", "private": false}));
        rest.json("/repos/o/r/labels/queue", json!({"name": "queue"}));
        let file = |n: &str| json!({"name": n, "type": "file"});
        rest.json(WORKFLOWS, json!([file("ci.yml"), file("yonk-queue.yml")]));
        rest.set(QUEUE_FILE, 200, &example());
        rest.set(CI_FILE, 200, DOCTOR_CI);
        let allowed = policy(
            "active",
            ".github/workflows/yonk-queue.yml",
            &["pull_request_target", "push"],
        );
        rest.json(POLICIES, json!({"policies": [allowed]}));
        rest.json(RULES, json!([]));
        rest.json(BRANCH_RULES, json!([]));
        Some(rest)
    }

    fn set(&self, path: &str, status: u16, body: &str) {
        let answer = (status, body.to_string());
        self.answers
            .lock()
            .unwrap()
            .insert(path.to_string(), answer);
    }

    fn json(&self, path: &str, body: Value) {
        self.set(path, 200, &body.to_string());
    }

    fn forbid(&self, path: &str) {
        self.set(
            path,
            403,
            r#"{"message":"Resource not accessible by integration"}"#,
        );
    }

    /// Run `command: doctor`: its exit code and what it printed, which the
    /// step's summary repeats.
    fn doctor(&self, inputs: &[(&str, &str)]) -> (i32, String) {
        assert_eq!(
            value(&block(&action(), "- name: Check the setup"), "if"),
            "${{ inputs.command == 'doctor' }}"
        );
        assert_eq!(
            value(&block(&action(), QUEUE), "if"),
            "${{ inputs.command != 'doctor' }}"
        );
        let mut all = vec![("command", "doctor"), ("token", TOKEN)];
        all.extend(inputs);
        let summary = self.f.tmp.join("summary");
        std::fs::write(&summary, "").unwrap();
        let env = [
            ("GITHUB_REPOSITORY", "o/r"),
            ("GITHUB_API_URL", self.url.as_str()),
            ("GITHUB_STEP_SUMMARY", summary.to_str().unwrap()),
            ("NO_PROXY", "127.0.0.1"),
        ];
        let out = self.f.step("- name: Check the setup", &all, "", &env);
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(stderr(&out).is_empty(), "{out:?}");
        assert!(!said.contains(TOKEN), "{said}");
        let summary = std::fs::read_to_string(summary).unwrap();
        assert_eq!(
            summary.lines().count(),
            said.lines().count(),
            "{said}\n{summary}"
        );
        let requests = self.requests.lock().unwrap();
        assert!(requests.iter().all(|(m, _)| m == "GET"), "{requests:?}");
        for line in said.lines() {
            let kinds = ["ok: ", "problem: ", "can't tell: "];
            assert!(kinds.iter().any(|k| line.starts_with(k)), "{said}");
        }
        let code = out.status.code().unwrap();
        assert_eq!(
            code == 1,
            said.lines().any(|l| l.starts_with("problem: ")),
            "{said}"
        );
        (code, said)
    }
}

/// The one line of `said` that holds `what`.
#[track_caller]
fn line<'a>(said: &'a str, what: &str) -> &'a str {
    let found: Vec<&str> = said.lines().filter(|l| l.contains(what)).collect();
    assert_eq!(found.len(), 1, "`{what}` in:\n{said}");
    found[0]
}

#[test]
fn doctor_finds_nothing_wrong_with_a_right_setup() {
    let Some(r) = Rest::new() else { return };
    let refs = r.f.remote_refs();
    let (code, said) = r.doctor(&[]);
    assert_eq!(code, 0, "{said}");
    for ok in [
        "the label `queue` exists",
        "yonk-queue.yml is on the default branch",
        "an event policy allows `pull_request_target`",
        "no `test-workflow` is set",
        "requires a pull request",
        "requires status checks",
        "restricts updates",
        "no required check names",
        "no `yonk-queue/` branch",
        "(`refs/yonk/queue`) can be read",
        "is not held as broken",
    ] {
        assert!(line(&said, ok).starts_with("ok: "), "{said}");
    }
    // Never `ok`.
    assert!(line(&said, "classic branch protection").starts_with("can't tell: "));
    assert_eq!(r.f.remote_refs(), refs);
}

/// Each check with one thing broken, and with one thing that can't be read.
#[test]
fn doctor_says_what_is_broken_and_what_it_cannot_read() {
    // Name, inputs, what is changed, the line and something else it says.
    type Case = (
        &'static str,
        &'static [(&'static str, &'static str)],
        fn(&Rest),
        &'static str,
        &'static str,
    );
    const NONE: &[(&str, &str)] = &[];
    const TW: &[(&str, &str)] = &[("test-workflow", "ci.yml")];
    let cases: &[Case] = &[
        (
            "no label",
            NONE,
            |r| r.set("/repos/o/r/labels/queue", 404, "{}"),
            "problem: there is no label `queue`. Fix: gh label create queue",
            "",
        ),
        (
            "label forbidden",
            NONE,
            |r| r.forbid("/repos/o/r/labels/queue"),
            "can't tell: whether the label `queue` exists",
            "HTTP 403",
        ),
        (
            "no workflows",
            NONE,
            |r| r.set(WORKFLOWS, 404, "{}"),
            "problem: no workflow on the default branch runs the queue",
            "yonk-queue.yml",
        ),
        (
            "no queue workflow",
            NONE,
            |r| r.json(WORKFLOWS, json!([{"name": "ci.yml", "type": "file"}])),
            "problem: no workflow on the default branch runs the queue",
            "",
        ),
        (
            "workflows forbidden",
            NONE,
            |r| r.forbid(WORKFLOWS),
            "can't tell: whether the queue workflow is on the default branch",
            "HTTP 403",
        ),
        (
            "no policy",
            NONE,
            |r| r.json(POLICIES, json!({"policies": []})),
            "problem: no active event policy allows `pull_request_target`",
            "Public repositories",
        ),
        (
            "policy for another file, or not active",
            NONE,
            |r| {
                let events = ["pull_request_target"];
                r.json(
                    POLICIES,
                    json!({"policies": [
                        policy("active", ".github/workflows/other.yml", &events),
                        policy("evaluate", ".github/workflows/yonk-queue.yml", &events),
                        policy("disabled", ".github/workflows/*", &events),
                    ]}),
                );
            },
            "problem: no active event policy",
            "",
        ),
        (
            "policy without the event",
            NONE,
            |r| {
                let p = policy("active", ".github/workflows/*.yml", &["push"]);
                r.json(POLICIES, json!({"policies": [p]}));
            },
            "problem: no active event policy",
            "",
        ),
        (
            "policies that disagree",
            NONE,
            |r| {
                let file = ".github/workflows/yonk-queue.yml";
                r.json(
                    POLICIES,
                    json!({"policies": [
                        policy("active", file, &["pull_request_target"]),
                        policy("active", "~ALL", &["push"]),
                    ]}),
                );
            },
            "can't tell: one event policy",
            "Policy insights",
        ),
        (
            "policies forbidden",
            NONE,
            |r| r.forbid(POLICIES),
            "can't tell: whether an event policy allows",
            "HTTP 403",
        ),
        (
            "no test workflow",
            &[("test-workflow", "gone.yml")],
            |_| {},
            "problem: the `test-workflow` gone.yml is not on the default branch",
            "workflow_dispatch",
        ),
        (
            "test workflow without the trigger",
            TW,
            |r| {
                r.set(
                    CI_FILE,
                    200,
                    "on:\n  push:\n  # workflow_dispatch:\njobs:\n  a:\n    if: github.event_name == 'workflow_dispatch'\n",
                )
            },
            "problem: ci.yml has no `workflow_dispatch` trigger",
            "",
        ),
        (
            "test workflow forbidden",
            TW,
            |r| r.forbid(CI_FILE),
            "can't tell: whether ci.yml is on the default branch",
            "HTTP 403",
        ),
        (
            "not a file name",
            &[("test-workflow", "../x.yml")],
            |_| {},
            "problem: `test-workflow` is not the file name of a workflow",
            "",
        ),
        (
            "a pull request required",
            NONE,
            |r| r.json(RULES, json!([{"type": "pull_request"}])),
            "problem: a ruleset on `main` requires a pull request",
            "the workflow's own token can't pass it",
        ),
        (
            "updates restricted",
            NONE,
            |r| r.json(RULES, json!([{"type": "update"}])),
            "problem: a ruleset on `main` restricts updates",
            "the workflow's own token can't pass it",
        ),
        (
            "checks required",
            NONE,
            |r| r.json(RULES, required_checks(&[("unit tests", None)])),
            "problem: a ruleset on `main` requires status checks",
            "the workflow's own token can't pass it",
        ),
        (
            "checks that test-workflow may report",
            TW,
            |r| r.json(RULES, required_checks(&[("unit tests", None)])),
            "can't tell: a ruleset on `main` requires status checks",
            "only if ci.yml reports",
        ),
        (
            "another key pushes",
            NONE,
            |r| {
                let step = "- uses: actions/checkout@v4\n  with:\n    token: ${{ steps.app.outputs.token }}\n    fetch-depth: 0\n";
                let wf = format!("{}{step}", example());
                r.set(QUEUE_FILE, 200, &wf);
                r.json(RULES, json!([{"type": "update"}]));
            },
            "can't tell: a ruleset on `main` restricts updates",
            "another key",
        ),
        (
            "rules forbidden",
            NONE,
            |r| r.forbid(RULES),
            "can't tell: what the rulesets ask of `main`",
            "HTTP 403",
        ),
        (
            "a check nobody reports",
            TW,
            |r| r.json(RULES, required_checks(&[("e2e", Some(15368))])),
            "problem: the required check `e2e` must come from GitHub Actions",
            "no workflow",
        ),
        (
            "a check of some app",
            TW,
            |r| r.json(RULES, required_checks(&[("e2e", None)])),
            "can't tell: which workflow reports the required check `e2e`",
            "",
        ),
        (
            "a matrix may report it",
            TW,
            |r| {
                let ci = format!("{DOCTOR_CI}  m:\n    strategy:\n      matrix:\n        v: [1]\n");
                r.set(CI_FILE, 200, &ci);
                r.json(RULES, required_checks(&[("m (1)", Some(15368))]));
            },
            "can't tell: which workflow reports the required check `m (1)`",
            "",
        ),
        (
            "a step may report it",
            TW,
            |r| {
                r.set(CI_FILE, 200, &format!("permissions:\n  checks: write\n{DOCTOR_CI}"));
                r.json(RULES, required_checks(&[("report", Some(15368))]));
            },
            "can't tell: which workflow reports the required check `report`",
            "",
        ),
        (
            "a named job",
            TW,
            |r| r.json(RULES, required_checks(&[("unit tests", Some(15368))])),
            "ok: the required check `unit tests` is the name of a job",
            "",
        ),
        (
            "a job without a name",
            TW,
            |r| r.json(RULES, required_checks(&[("lint", Some(15368))])),
            "ok: the required check `lint` is the name of a job",
            "",
        ),
        (
            "a step is no job",
            TW,
            |r| r.json(RULES, required_checks(&[("not a job", Some(15368))])),
            "problem: the required check `not a job`",
            "",
        ),
        (
            "branches refused",
            TW,
            |r| r.json(BRANCH_RULES, json!([{"type": "creation"}, {"type": "required_signatures"}])),
            "problem: a ruleset would refuse the queue's branches",
            "creation, required_signatures",
        ),
        (
            "checks not enforced on a new branch",
            TW,
            |r| {
                r.json(
                    BRANCH_RULES,
                    json!([{"type": "required_status_checks",
                            "parameters": {"do_not_enforce_on_create": true}}]),
                )
            },
            "ok: no ruleset refuses the branches",
            "",
        ),
        (
            "a rule that may refuse",
            TW,
            |r| r.json(BRANCH_RULES, json!([{"type": "commit_message_pattern"}])),
            "can't tell: whether a ruleset refuses the branches",
            "commit_message_pattern",
        ),
        (
            "branch rules forbidden",
            TW,
            |r| r.forbid(BRANCH_RULES),
            "can't tell: whether a ruleset refuses the branches",
            "HTTP 403",
        ),
        (
            "private",
            NONE,
            |r| {
                r.json("/repos/o/r", json!({"private": true}));
                r.forbid(POLICIES);
            },
            "ok: the repository is private",
            "",
        ),
        (
            "repository unreadable",
            NONE,
            |r| r.forbid("/repos/o/r"),
            "can't tell: whether `pull_request_target` is allowed",
            "HTTP 403",
        ),
    ];
    for (name, inputs, change, expected, also) in cases {
        let Some(r) = Rest::new() else { return };
        change(&r);
        let (code, said) = r.doctor(inputs);
        let found = line(&said, expected);
        assert!(found.starts_with(expected), "{name}: {said}");
        assert!(found.contains(also), "{name}: {said}");
        // Nothing else is wrong with the rest.
        let problems = said.lines().filter(|l| l.starts_with("problem: ")).count();
        assert_eq!(
            problems,
            usize::from(expected.starts_with("problem")),
            "{name}: {said}"
        );
        assert_eq!(code, problems as i32, "{name}");
    }
}

#[test]
fn doctor_says_which_required_approvals_the_queue_can_check() {
    let Some(r) = Rest::new() else { return };
    let owner = "ok: a ruleset on `main` requires a code owner's approval, which the queue checks";
    let last = "problem: a ruleset on `main` requires approval by someone who did not push last, \
                which the queue can't check";
    let named = "problem: a ruleset on `main` requires approval by named reviewers, \
                 which the queue can't check";
    for (rule, says) in [
        (json!({"require_code_owner_review": true}), vec![owner]),
        (
            json!({
                "require_code_owner_review": true, "require_last_push_approval": true,
                "required_reviewers": [{"minimum_approvals": 1}],
            }),
            vec![owner, last, named],
        ),
        (
            json!({"require_code_owner_review": false, "required_reviewers": []}),
            vec![],
        ),
    ] {
        let rules = json!([{"type": "pull_request", "parameters": rule}]);
        r.json(RULES, rules);
        let (_, said) = r.doctor(&[]);
        for line in [owner, last, named] {
            assert_eq!(said.contains(line), says.contains(&line), "{line}: {said}");
        }
    }
}

#[test]
fn doctor_reads_the_queue_ref_and_a_broken_main() {
    let Some(r) = Rest::new() else { return };
    r.f.enqueue("1");
    let run = r.f.action(&[
        ("command", "run"),
        ("pr", ""),
        ("head", ""),
        ("test-command", "false"),
    ]);
    assert_eq!(run.status.code(), Some(3), "{run:?}");
    let refs = r.f.remote_refs();
    let (code, said) = r.doctor(&[]);
    assert_eq!(code, 1, "{said}");
    assert!(line(&said, "can be read").starts_with("ok: "), "{said}");
    let held = line(&said, "main is broken at ");
    assert!(
        held.starts_with("problem: the queue holds every pull request"),
        "{said}"
    );
    assert_eq!(r.f.remote_refs(), refs);

    // A queue ref that holds no queue.
    r.f.git(&["push", "-qf", "origin", "HEAD:refs/yonk/queue"]);
    let (code, said) = r.doctor(&[]);
    assert_eq!(code, 1, "{said}");
    assert!(line(&said, "can't be read").starts_with("problem: "));

    std::fs::remove_dir_all(r.f.tmp.join("origin.git")).unwrap();
    let (code, said) = r.doctor(&[]);
    assert_eq!(code, 0, "{said}");
    assert!(line(&said, "whether the queue can be read").starts_with("can't tell: "));
}

/// `main`, `label` and `test-workflow` as the queue workflow writes them out,
/// also in the workflow that `yonk queue init` writes.
#[test]
fn doctor_takes_the_queue_workflows_values() {
    let Some(r) = Rest::new() else { return };
    let dir = r.f.clone_dir().join(".github/workflows");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ci.yml"), DOCTOR_CI).unwrap();
    let mut init = Command::new(YONK);
    init.args(["queue", "init", "--test-workflow", "ci.yml"])
        .current_dir(r.f.clone_dir());
    ok(&hermetic(&mut init).output().unwrap());
    let written = r.f.clone_dir().join(".github/workflows/yonk-queue.yml");
    r.set(QUEUE_FILE, 200, &std::fs::read_to_string(written).unwrap());
    let (code, said) = r.doctor(&[]);
    assert_eq!(code, 0, "{said}");
    assert!(line(&said, "ci.yml is on the default branch").starts_with("ok: "));

    let wf = format!(
        "{}          main: release/1.x\n          label: \"land me\"\n",
        example()
    );
    r.set(QUEUE_FILE, 200, &wf);
    r.json("/repos/o/r/labels/land%20me", json!({"name": "land me"}));
    r.json("/repos/o/r/rules/branches/release%2F1.x", json!([]));
    let (_, said) = r.doctor(&[]);
    assert!(line(&said, "the label `land me` exists").starts_with("ok: "));
    assert!(line(&said, "requires a pull request").contains("`release/1.x`"));
    assert!(line(&said, "requires a pull request").starts_with("ok: "));
}

#[test]
fn doctor_runs_nothing_in_a_hostile_branch_name() {
    let Some(r) = Rest::new() else { return };
    let mark = r.f.tmp.join("pwned");
    let m = mark.display();
    let hostile = format!("a b;$(touch {m})`touch {m}`/##[error]x?y=1&z#{{owner}}\n::error::no");
    let label = format!("q\"$(touch {m})/..");
    let (_, said) = r.doctor(&[("main", &hostile), ("label", &label)]);
    assert!(!mark.exists(), "{said}");
    assert!(!said.contains("##["), "{said}");
    let requests = r.requests.lock().unwrap();
    let rules = requests
        .iter()
        .find(|(_, p)| p.contains("/rules/branches/"))
        .unwrap();
    let name = rules.1.split("/rules/branches/").nth(1).unwrap();
    let name = name.split('?').next().unwrap();
    assert!(
        name.starts_with("a%20b%3B%24%28touch%20") && !name.contains(['/', '#', '{', '$', '`']),
        "{name}"
    );
}

#[test]
fn doctor_says_a_paused_queue_as_information() {
    let Some(r) = Rest::new() else { return };
    r.f.enqueue("1");
    let (code, said) = r.doctor(&[]);
    assert_eq!(code, 0, "{said}");
    assert!(!said.contains("paused"), "{said}");

    let pause = ["queue", "--remote", "origin", "pause", "--by", "alice"];
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
    cmd.current_dir(r.f.clone_dir())
        .args(pause)
        .args(["--reason", "release 2"]);
    let out = hermetic(&mut cmd).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let refs = r.f.remote_refs();
    let (code, said) = r.doctor(&[]);
    assert_eq!(code, 0, "{said}");
    let paused = line(&said, "the queue is paused");
    assert!(
        paused.starts_with("ok: the queue is paused by alice since 20"),
        "{said}"
    );
    assert!(paused.contains(": release 2. "), "{said}");
    assert_eq!(r.f.remote_refs(), refs);
}

const AUDIT_REF: &str = "refs/yonk/audit";

impl Fixture {
    /// The Action's `enqueue` after `sender` caused `event`.
    fn enqueue_by(&self, pr: &str, event: &str, sender: &str) -> Output {
        let inputs = [
            ("command", "enqueue"),
            ("pr", pr),
            ("head", &self.head),
            ("event", event),
        ];
        let env = [("SENDER", sender)];
        std::fs::write(self.output_file(), "").unwrap();
        self.step(QUEUE, &inputs, "", &env)
    }

    /// The Action's `run` with `record` and these inputs, and its summary.
    fn run_recorded(&self, inputs: &[(&str, &str)]) -> (Output, String) {
        let all = [
            inputs,
            &[
                ("command", "run"),
                ("pr", ""),
                ("head", ""),
                ("record", "true"),
                ("test-command", "true"),
                ("verify-entries", "false"),
            ],
        ]
        .concat();
        let summary = self.tmp.join("summary");
        std::fs::write(&summary, "").unwrap();
        std::fs::write(self.output_file(), "").unwrap();
        let env = [("GITHUB_STEP_SUMMARY", summary.to_str().unwrap())];
        let out = self.step(QUEUE, &all, "", &env);
        (out, std::fs::read_to_string(&summary).unwrap())
    }

    /// The records that this command, as the summary prints it, finds.
    fn records(&self, command: &str) -> Vec<Value> {
        let args: Vec<&str> = command.strip_prefix("yonk ").unwrap().split(' ').collect();
        let mut cmd = Command::new(YONK);
        cmd.args(args).arg("--json").current_dir(self.clone_dir());
        let doc: Value = serde_json::from_str(&ok(&hermetic(&mut cmd).output().unwrap())).unwrap();
        doc["records"].as_array().unwrap().clone()
    }

    fn audit_ref(&self) -> String {
        self.git(&["ls-remote", "origin", AUDIT_REF])
    }

    /// The message of the last change of the queue, and what it says about who
    /// stands behind pull request `pr`.
    fn queued_as(&self, pr: &str) -> (String, Value) {
        self.git(&["fetch", "-q", "origin", "refs/yonk/queue"]);
        let message = self.git(&["log", "-1", "--format=%B", "FETCH_HEAD"]);
        let state = self.git(&["cat-file", "blob", "FETCH_HEAD:queue.json"]);
        let state: Value = serde_json::from_str(&state).unwrap();
        (message, state["actors"][pr].clone())
    }

    fn update_hook(&self, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let hook = self.tmp.join("origin.git/hooks/update");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// The `yonk audit` command in a summary.
fn audit_command(summary: &str) -> &str {
    let mut lines = summary.lines().filter(|l| l.starts_with("yonk audit"));
    let command = lines.next().unwrap_or_else(|| panic!("{summary}"));
    assert_eq!(lines.next(), None, "{summary}");
    command
}

#[test]
fn with_record_each_landing_has_an_entry_that_names_who_queued_it() {
    let f = Fixture::new();
    ok(&f.enqueue_by("1", "labeled", "ann-lee"));
    let (out, summary) = f.run_recorded(&[]);
    assert!(ok(&out).contains("landed #1"), "{out:?}");
    assert!(summary.contains("1 entry was written"), "{summary}");
    let command = audit_command(&summary);
    assert_eq!(command, "yonk audit --remote origin --limit 1");
    let records = f.records(command);
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0]["agent"], "ann-lee");
    assert_eq!(records[0]["outcome"], "landed");
    assert!(f.main().starts_with(records[0]["commit"].as_str().unwrap()));

    // The next run counts only its own, and one that fails its tests too.
    f.git(&["fetch", "-q", "origin"]);
    for (pr, file) in [("2", "two.txt"), ("3", "bad.txt")] {
        f.git(&["checkout", "-q", "--detach", "origin/main"]);
        let head = f.commit(file);
        ok(&f.action(&[("command", "enqueue"), ("pr", pr), ("head", &head)]));
    }
    let (out, summary) = f.run_recorded(&[("test-command", "test ! -e bad.txt")]);
    assert!(summary.contains("2 entries were written"), "{out:?} {summary}");
    let records = f.records(audit_command(&summary));
    let mut outcomes: Vec<&str> = records
        .iter()
        .map(|r| r["outcome"].as_str().unwrap())
        .collect();
    outcomes.sort_unstable();
    assert_eq!(outcomes, ["landed", "rejected"]);

    // Nothing queued: nothing new, and the older ones can be read.
    let (out, summary) = f.run_recorded(&[]);
    ok(&out);
    assert!(summary.contains("No entries were written"), "{summary}");
    assert_eq!(f.records(audit_command(&summary)).len(), 3);
}

/// `stop-after` runs yonk in another way, and a failure ends the step early.
#[test]
fn the_entries_are_counted_however_the_run_ends() {
    let f = Fixture::new();
    f.enqueue("1");
    let (out, summary) = f.run_recorded(&[("stop-after", "3000")]);
    assert!(ok(&out).contains("landed #1"), "{out:?}");
    assert!(summary.contains("1 entry was written"), "{summary}");

    // The remote goes away while the tests run.
    f.git(&["checkout", "-q", "--detach", "HEAD"]);
    let head = f.commit("two.txt");
    ok(&f.action(&[("command", "enqueue"), ("pr", "2"), ("head", &head)]));
    let gone = f.tmp.join("origin.git");
    let test = format!("rm -rf '{}'", gone.display());
    let (out, summary) = f.run_recorded(&[("test-command", &test)]);
    assert!(!out.status.success(), "{out:?}");
    assert!(summary.contains("Could not count"), "{summary}");
    assert_eq!(audit_command(&summary), "yonk audit --remote origin");
}

#[test]
fn without_record_or_in_a_trial_there_is_no_log() {
    let f = Fixture::new();
    f.enqueue("1");
    for record in ["yes", "", "True"] {
        let (out, _) = f.run_recorded(&[("record", record)]);
        assert_eq!(out.status.code(), Some(1), "`{record}`: {out:?}");
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(said.contains("`record` must be `true` or `false`"), "{said}");
        assert_eq!(f.queued(), [1]);
    }
    let args = |inputs: &[(&str, &str)]| {
        yonk_args(&f, &[inputs, &[("command", "run"), ("pr", ""), ("head", "")]].concat())
    };
    assert!(args(&[("record", "true")]).contains(&"--record".to_string()));
    let (trial_dir, left) = (f.tmp.path().to_str().unwrap(), format!("1:{}", f.head));
    for watch_only in [false, true] {
        let inputs = [
            ("command", "run"),
            ("pr", ""),
            ("head", ""),
            ("test-command", "true"),
            ("verify-entries", "false"),
            ("record", if watch_only { "true" } else { "false" }),
            ("watch-only", if watch_only { "true" } else { "false" }),
        ];
        let summary = f.tmp.join("none");
        let env = [
            ("GITHUB_STEP_SUMMARY", summary.to_str().unwrap()),
            ("TRIAL_DIR", trial_dir),
            ("TRIAL_LEFT", &left),
        ];
        std::fs::write(f.output_file(), "").unwrap();
        // The trial's copy is missing here: only that nothing is written counts.
        let out = f.step(QUEUE, &inputs, "", &env);
        if !watch_only {
            assert!(ok(&out).contains("landed #1"), "{out:?}");
        }
        assert_eq!(f.audit_ref(), "");
        assert!(!summary.exists());
    }
}

/// Main and the log move together or not at all, and the error says what the
/// key lacks. What a server answers comes from a hook here.
#[test]
fn a_remote_that_refuses_the_log_gets_no_landing_and_the_missing_right_is_named() {
    let only = |r: &str, said: &str| format!("[ \"$1\" != {r} ] || {{ echo '{said}' >&2; exit 1; }}");
    let cases = [
        (only(AUDIT_REF, "no"), Some("refuses the push to `refs/yonk/audit`")),
        (
            only(AUDIT_REF, "error: GH013: Repository rule violations found for refs/yonk/audit."),
            Some("needs the right to bypass that ruleset"),
        ),
        (
            only(AUDIT_REF, "Permission to o/r.git denied to ann."),
            Some("needs the permission `contents: write`"),
        ),
        // Main is what is refused: the log is not to blame.
        (only("refs/heads/main", "no"), None),
    ];
    for (hook, want) in cases {
        let f = Fixture::new();
        f.enqueue("1");
        let main = f.main();
        f.update_hook(&hook);
        let (out, summary) = f.run_recorded(&[]);
        assert!(!out.status.success(), "{hook}: {out:?}");
        // yonk's own message still gets to the log.
        assert!(stderr(&out).contains("with its record failed"), "{hook}: {out:?}");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        let errors: Vec<&str> = said
            .lines()
            .filter(|l| l.starts_with("::error title=yonk record::"))
            .collect();
        match want {
            Some(want) => {
                assert_eq!(errors.len(), 1, "{hook}: {out:?}");
                assert!(errors[0].contains(want), "{hook}: {errors:?}");
            }
            None => assert!(errors.is_empty(), "{hook}: {errors:?}"),
        }
        assert!(summary.contains("No entries were written"), "{summary}");
        assert!(!summary.contains("yonk audit"), "no log yet: {summary}");
        assert_eq!((f.main(), f.audit_ref()), (main, String::new()), "{hook}");
        assert_eq!(f.queued(), [1], "{hook}");
        // Once the remote takes it, it lands.
        f.update_hook("exit 0");
        let (out, _) = f.run_recorded(&[]);
        assert!(ok(&out).contains("landed #1"), "{hook}: {out:?}");
    }
}

/// The actor decides which rules of the policy apply, so the Action leaves it
/// at the default, an agent's, whoever added the label.
#[test]
fn who_added_the_label_is_noted_as_a_login_and_never_as_an_actor() {
    let f = Fixture::new();
    for (event, sender) in [
        ("labeled", "ann-lee"),
        // A managed user of a company.
        ("labeled", "ann_corp"),
        ("labeled", "dependabot[bot]"),
        // An App whose login has no ending.
        ("labeled", "Copilot"),
        // Started for one pull request.
        ("", "starter[bot]"),
        ("", ""),
    ] {
        ok(&f.enqueue_by("1", event, sender));
        let (message, actor) = f.queued_as("1");
        let noted = message.lines().find_map(|l| l.strip_prefix("Yonk-By: "));
        assert_eq!(noted.unwrap_or(""), sender, "{message}");
        assert_eq!(actor, Value::Null, "{sender}");
        ok(&f.dequeue("1"));
    }
}

/// A coding agent that labels its own pull request through an App.
#[test]
fn a_rule_for_agents_also_stops_what_an_app_labelled() {
    let f = Fixture::new();
    let policy = r#"{ "rules": [
        { "name": "no-agents", "effect": "deny", "actors": ["agent"], "paths": ["guarded.txt"] }
    ] }"#;
    f.git(&["checkout", "-q", "--detach", "origin/main"]);
    std::fs::create_dir_all(f.clone_dir().join(".yonk")).unwrap();
    std::fs::write(f.clone_dir().join(".yonk/policy.json"), policy).unwrap();
    f.commit("policy.txt");
    f.git(&["push", "-q", "origin", "HEAD:refs/heads/main"]);
    let main = f.main();
    let head = f.commit("guarded.txt");
    let inputs = [
        ("command", "enqueue"),
        ("pr", "1"),
        ("head", head.as_str()),
        ("event", "labeled"),
    ];
    ok(&f.step(QUEUE, &inputs, "", &[("SENDER", "some-app[bot]")]));
    assert_eq!(f.queued(), [1]);
    let (out, summary) = f.run_recorded(&[]);
    assert_eq!(f.main(), main, "{out:?}");
    assert!(f.queued().is_empty(), "{out:?}");
    let records = f.records(audit_command(&summary));
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0]["outcome"], "rejected");
    assert_eq!(records[0]["agent"], "some-app[bot]");
    assert!(records[0].to_string().contains("no-agents"), "{records:?}");
}

#[test]
fn a_hostile_login_is_neither_run_nor_noted() {
    let f = Fixture::new();
    let ran = f.clone_dir().join("ran");
    let long = "a".repeat(40);
    for sender in [
        "$(touch ran)",
        "`touch ran`",
        "a; touch ran",
        "ann\nYonk-By: root",
        "ann\n::error::x",
        "--front",
        "-x",
        "ann lee",
        "ann[bot]x",
        "evil]bot[",
        "ann[bot][bot]",
        "änn",
        &long,
    ] {
        let out = f.enqueue_by("1", "labeled", sender);
        let said = ok(&out);
        assert!(said.contains("::warning title=yonk::who queued this"), "{said}");
        assert!(!said.contains("::error"), "{said}");
        assert!(said.contains("queued #1") && !said.contains("urgent"), "{said}");
        assert!(!ran.exists(), "{sender}");
        let (message, actor) = f.queued_as("1");
        assert!(!message.contains("Yonk-By"), "{sender}: {message}");
        assert_eq!(actor, Value::Null, "{sender}");
        ok(&f.dequeue("1"));
    }
}

/// A release without `--by` doesn't get it, and nobody is told.
#[test]
fn a_release_without_by_still_enqueues_in_silence() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let old = f.tmp.join("old-yonk");
    let text =
        "#!/bin/sh\ncase \"$*\" in *--help*) echo '--title <TITLE> --actor <ACTOR>' ;; *) echo \"args: $*\" ;; esac\n";
    std::fs::write(&old, text).unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
    let inputs = [
        ("command", "enqueue"),
        ("pr", "1"),
        ("head", f.head.as_str()),
        ("event", "labeled"),
    ];
    let env = [
        ("YONK", old.to_str().unwrap()),
        ("SENDER", "dependabot[bot]"),
    ];
    let out = f.step(QUEUE, &inputs, "", &env);
    let want = format!(
        "args: queue --remote origin --main main enqueue --pr 1 --head {}\n",
        f.head
    );
    assert_eq!(ok(&out), want);
    assert_eq!(stderr(&out), "");
}

/// The `run` step's inputs in the workflow that `yonk queue init` wrote.
fn written_inputs(workflow: &str) -> Vec<(String, String)> {
    let job = workflow.split("\n  run:").nth(1).expect("a run job");
    let step = job.split("kaiserarg/yonk/action/queue@main").nth(1).unwrap();
    step.lines()
        .filter_map(|l| l.strip_prefix("          "))
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once(": "))
        .map(|(k, v)| {
            let v = v.split("  #").next().unwrap().trim();
            let v = serde_json::from_str(v).unwrap_or_else(|_| v.to_string());
            (k.to_string(), v)
        })
        .collect()
}

/// The written trial, run as the runner does it, on a remote that takes no push:
/// its `run` job has no right to. Changing `watch-only` then lands.
#[cfg(unix)]
#[test]
fn the_trial_that_queue_init_writes_moves_no_main() {
    use std::os::unix::fs::PermissionsExt;
    let Some(g) = GitHub::new() else { return };
    let mut init = Command::new(YONK);
    init.args(["queue", "init", "--watch-only", "--main", "main"])
        .args(["--test-cmd", SAYS])
        .current_dir(g.f.clone_dir());
    ok(&hermetic(&mut init).output().unwrap());
    let path = g.f.clone_dir().join(".github/workflows/yonk-queue.yml");
    let written = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    let inputs = written_inputs(&written);
    let mut inputs: Vec<(&str, &str)> = inputs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert!(inputs.contains(&("watch-only", "true")), "{inputs:?}");
    // The release is installed by a step that the tests replace.
    inputs.retain(|(k, _)| !matches!(*k, "command" | "watch-only" | "version"));

    g.label(1, &g.f.head);
    g.label(2, &g.head("bad.txt"));
    let main = g.f.remote_refs();
    let hook = g.f.tmp.join("origin.git/hooks/pre-receive");
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let trial = g.trial_while(&inputs, || {});
    ok(&trial.out);
    g.says_trial(1, "this would have landed.**");
    g.says_trial(2, "this would have been sent back.**");
    assert_eq!(g.f.remote_refs(), main);

    // The one change to the input, and the right to push.
    std::fs::remove_file(hook).unwrap();
    inputs.extend([("command", "run"), ("pr", ""), ("head", "")]);
    inputs.push(("watch-only", "false"));
    let (out, _) = g.run(&inputs);
    ok(&out);
    assert_ne!(g.f.remote_refs(), main);
    assert!(g.only_comment(1).contains("Landed on `main`"));
}
