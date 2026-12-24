//! The queue Action (`action/queue/action.yml`): its script, run as GitHub
//! runs it (bash, the inputs only in the environment) with the real `yonk`
//! against a local bare remote, and the example workflow in its header. No
//! network.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::{Command, Output};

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

/// The `yonk queue` step of the Action.
fn queue_step() -> String {
    block(&action(), "- name: yonk queue")
}

/// The step's environment for these inputs; the others get their defaults.
fn step_env(inputs: &[(&str, &str)]) -> Vec<(String, String)> {
    let declared = block(&action(), "inputs:");
    let value = |expr: &str| {
        if expr == "${{ steps.install.outputs.bin }}" {
            return YONK.to_string();
        }
        let name = expr
            .strip_prefix("${{ inputs.")
            .and_then(|e| e.strip_suffix(" }}"))
            .unwrap_or_else(|| panic!("unexpected expression: {expr}"));
        if let Some((_, v)) = inputs.iter().find(|(k, _)| *k == name) {
            return v.to_string();
        }
        let input = block(&declared, &format!("{name}:"));
        let default = input.lines().find_map(|l| l.strip_prefix("default: "));
        let default = default.unwrap_or_default().trim_matches('"');
        assert!(!default.contains("${{"), "pass the input `{name}`");
        default.to_string()
    };
    block(&queue_step(), "env:")
        .lines()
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

    /// Run the Action's step with these inputs.
    fn action(&self, inputs: &[(&str, &str)]) -> Output {
        let script = self.tmp.join("step.sh");
        std::fs::write(&script, block(&queue_step(), "run: |")).unwrap();
        // How GitHub runs `shell: bash`.
        let mut cmd = Command::new("bash");
        cmd.args(["--noprofile", "--norc", "-eo", "pipefail"])
            .arg(&script)
            .current_dir(self.clone_dir());
        hermetic(&mut cmd)
            .env("HOME", self.tmp.path())
            .envs(step_env(inputs))
            .output()
            .expect("bash runs")
    }

    fn enqueue(&self, pr: &str) {
        ok(&self.action(&[("command", "enqueue"), ("pr", pr), ("head", &self.head)]));
    }

    fn dequeue(&self, pr: &str) -> Output {
        self.action(&[("command", "dequeue"), ("pr", pr), ("head", &self.head)])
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
    let out = f.dequeue("1");
    assert!(!out.status.success(), "{out:?}");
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
            for input in ["pr", "head", "main"] {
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

#[test]
fn values_reach_the_scripts_through_the_environment_only() {
    let text = action();
    for step in ["- name: Install yonk", "- name: yonk queue"] {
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
    // Comments after a key would hide it from `block`.
    let wf: String = example()
        .lines()
        .map(|l| l.split("  #").next().unwrap().trim_end().to_string() + "\n")
        .collect();
    let on = block(&wf, "on:");
    let pr = block(&on, "pull_request_target:");
    assert_eq!(value(&pr, "types"), "[labeled, unlabeled, closed]");
    assert!(on.contains("push:") && on.contains("workflow_dispatch:"));
    // A group for the whole workflow would make a dequeue wait for the tests,
    // and an event for another label would replace one that is waiting.
    assert!(!wf.lines().any(|l| l.starts_with("concurrency")), "{wf}");

    // Only the `queue` label counts; `closed` has no label.
    let entry = block(&wf, "entry:");
    assert_eq!(
        value(&entry, "if"),
        "github.event.action == 'closed' || github.event.label.name == 'queue'"
    );
    // Events of one pull request keep their order.
    assert_eq!(
        value(&entry, "concurrency"),
        "yonk-queue-pr-${{ github.event.pull_request.number }}"
    );
    let steps = queue_steps(&entry);
    let got: Vec<_> = steps
        .iter()
        .map(|(cond, command, _)| (cond.as_deref().unwrap_or(""), command.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("github.event.action == 'labeled'", "enqueue"),
            (
                "github.event.action == 'unlabeled' || github.event.action == 'closed'",
                "dequeue"
            ),
        ]
    );
    for (_, _, with) in &steps {
        assert_eq!(value(with, "pr"), "${{ github.event.pull_request.number }}");
    }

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
