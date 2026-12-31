//! `yonk ci init|plan|run` end to end on temp git repos (bead yonk-mub.1.2).
//! `pytest` and `docker` are stand-in scripts. No network, no Docker.

#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use test_support::TempDir;

const CALC: &str = "def add(a, b):\n    return a + b\n\n\ndef sub(a, b):\n    return a - b\n";
const TEST_CALC: &str = "from calc import add\n\n\ndef test_add():\n    assert add(1, 2) == 3\n";
const MODEL: &str = r#"{"name":"x","services":{"web":{"image":"web","ports":[{"target":80,"published":"8080","protocol":"tcp"}]}}}"#;

/// A pipeline of the given step tables.
fn pipeline(steps: &[&str]) -> String {
    let mut s = String::from("main = \"main\"\n");
    for step in steps {
        s.push_str("[[step]]\n");
        s.push_str(step);
        s.push('\n');
    }
    s
}

const CLAIM: &str = "kind = \"claim\"";
const CHECK: &str = "kind = \"check\"";
const VERIFY: &str = "kind = \"verify\"";
const POLICY: &str = "kind = \"policy\"";
const ENV: &str = "kind = \"env\"";
const QUEUE: &str = "kind = \"queue\"";
const FAIL: &str = "kind = \"run\"\nname = \"lint\"\ncommand = \"false\"";

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    /// `repo/` with `calc.py`, its test and `.yonk/ci.toml` on `main`, a
    /// `pytest` that fails when `calc.py` says BROKEN, and a `docker` that
    /// logs its arguments.
    fn new(config: &str) -> Self {
        let f = Fixture {
            dir: TempDir::new("ci-cli"),
        };
        for d in ["repo", "bin", "home"] {
            fs::create_dir_all(f.path().join(d)).unwrap();
        }
        f.script(
            "pytest",
            &format!(
                "echo 'pytest noise on stdout'\nhead -n 2 calc.py >> '{}'\n! grep -q BROKEN calc.py",
                f.path().join("pytest.log").display()
            ),
        );
        f.docker("");
        f.git(&["init", "-q", "-b", "main"]);
        f.write("calc.py", CALC);
        f.write("tests/test_calc.py", TEST_CALC);
        f.write(".yonk/ci.toml", config);
        f.commit("init");
        f
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }
    fn repo(&self) -> PathBuf {
        self.path().join("repo")
    }

    fn script(&self, name: &str, body: &str) {
        let p = self.path().join("bin").join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// The fake docker; `extra` runs after the arguments are logged.
    fn docker(&self, extra: &str) {
        let log = self.path().join("docker.log");
        self.script(
            "docker",
            &format!(
                "printf '%s\\n' \"$*\" >> '{}'\n\
                 case \"$*\" in *' config --format json') exec printf '%s' '{MODEL}' ;; esac\n\
                 echo 'docker noise on stdout'\n{extra}",
                log.display()
            ),
        );
    }

    fn cmd(&self, program: &str) -> Command {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(
            std::iter::once(self.path().join("bin")).chain(std::env::split_paths(&path)),
        )
        .unwrap();
        let mut c = Command::new(program);
        c.current_dir(self.repo())
            .env("PATH", path)
            .env("HOME", self.path().join("home"))
            .env("YONK_AGENT", "a1")
            .env_remove("YONK_AGENT_ID")
            .env("YONK_DOCKER", self.path().join("bin/docker"))
            .env("YONK_ENV_REGISTRY", self.path().join("ports.json"))
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com");
        c
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.cmd("git").args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.repo().join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    /// Check out a new `feature` branch and commit `files` on it.
    fn feature(&self, files: &[(&str, &str)]) {
        self.git(&["checkout", "-q", "-b", "feature"]);
        for (rel, text) in files {
            self.write(rel, text);
        }
        self.commit("feature");
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .output()
            .unwrap()
    }

    /// `yonk ci run --json`: the exit code and the report.
    fn run(&self, extra: &[&str]) -> (i32, Value) {
        let out = self.yonk(&[&["ci", "run", "--json"], extra].concat());
        let report = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}): {}", text(&out)));
        (out.status.code().unwrap(), report)
    }

    fn claims(&self) -> Vec<(String, String)> {
        let out = self.yonk(&["who", "--json"]);
        assert!(out.status.success(), "{}", text(&out));
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
        doc["claims"]
            .as_array()
            .unwrap_or_else(|| panic!("{doc}"))
            .iter()
            .map(|c| {
                (
                    c["agent"].as_str().unwrap().to_string(),
                    c["symbol"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect()
    }

    fn log(&self, name: &str) -> String {
        fs::read_to_string(self.path().join(name)).unwrap_or_default()
    }

    fn assert_no_extra_worktree(&self) {
        let list = self.git(&["worktree", "list"]);
        assert_eq!(list.lines().count(), 1, "{list}");
    }
}

fn text(out: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn statuses(report: &Value) -> Vec<&str> {
    report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["status"].as_str().unwrap())
        .collect()
}

fn detail(report: &Value, step: usize) -> &str {
    report["steps"][step]["detail"].as_str().unwrap_or_default()
}

const GOOD: &str = "def add(a, b):\n    return b + a\n\n\ndef sub(a, b):\n    return a - b\n";
const BROKEN: &str =
    "def add(a, b):\n    return 0  # BROKEN\n\n\ndef sub(a, b):\n    return a - b\n";

#[test]
fn init_writes_once_and_plan_prints_the_pipeline() {
    let f = Fixture::new(&pipeline(&[CHECK]));
    let config = f.repo().join(".yonk/ci.toml");
    fs::remove_file(&config).unwrap();

    let init = f.yonk(&["ci", "init"]);
    assert!(init.status.success(), "{}", text(&init));
    let written = fs::read_to_string(&config).unwrap();

    fs::write(&config, pipeline(&[VERIFY, FAIL])).unwrap();
    let again = f.yonk(&["ci", "init"]);
    assert_eq!(again.status.code(), Some(2), "{}", text(&again));
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        pipeline(&[VERIFY, FAIL])
    );

    let plan = f.yonk(&["ci", "plan"]);
    assert!(plan.status.success(), "{}", text(&plan));
    let shown = text(&plan);
    assert!(
        shown.contains("verify") && shown.contains("lint") && shown.contains("`false`"),
        "{shown}"
    );

    let force = f.yonk(&["ci", "init", "--force"]);
    assert!(force.status.success(), "{}", text(&force));
    assert_eq!(fs::read_to_string(&config).unwrap(), written);

    let plan = f.yonk(&["ci", "plan", "--json"]);
    let doc: Value = serde_json::from_slice(&plan.stdout).unwrap();
    let kinds: Vec<&str> = doc["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["claim", "check", "env", "verify"]);
}

#[test]
fn a_missing_or_bad_config_is_an_error() {
    let f = Fixture::new("main = \"main\"\n[[step]]\nkind = \"deploy\"\n");
    let bad = f.yonk(&["ci", "run"]);
    assert_eq!(bad.status.code(), Some(2), "{}", text(&bad));
    assert!(text(&bad).contains("unknown kind deploy"), "{}", text(&bad));
    fs::remove_file(f.repo().join(".yonk/ci.toml")).unwrap();
    for cmd in ["plan", "run"] {
        let out = f.yonk(&["ci", cmd]);
        assert_eq!(out.status.code(), Some(2), "{}", text(&out));
        assert!(text(&out).contains("yonk ci init"), "{}", text(&out));
    }
}

#[test]
fn a_good_change_passes_every_step() {
    let f = Fixture::new(&pipeline(&[
        CLAIM,
        CHECK,
        VERIFY,
        POLICY,
        "kind = \"run\"\ncommand = \"echo noise; test -n \\\"$YONK_CI_BASE\\\" -a \\\"$YONK_CI_BRANCH\\\" = feature\"",
    ]));
    f.write(".yonk/policy.json", r#"{"rules":[]}"#);
    f.commit("policy");
    f.feature(&[("calc.py", GOOD)]);

    let (code, report) = f.run(&[]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(statuses(&report), ["passed"; 5], "{report}");
    assert_eq!(report["passed"], true);
    assert_eq!(report["branch"], "feature");
    assert!(!f.log("pytest.log").is_empty(), "the affected test ran");
    assert!(f.claims().is_empty());
    f.assert_no_extra_worktree();
}

#[test]
fn check_fails_on_a_rename_against_a_new_caller() {
    let f = Fixture::new(&pipeline(&[CHECK]));
    f.write(
        "prices.py",
        "def net(gross):\n    return round(gross / 1.2, 2)\n",
    );
    f.write(
        "invoice.py",
        "from prices import net\n\n\ndef line(gross):\n    return f\"net {net(gross)}\"\n",
    );
    f.commit("prices");
    f.feature(&[(
        "report.py",
        "from prices import net\n\n\ndef total_net(grosses):\n    return sum(net(g) for g in grosses)\n",
    )]);
    f.git(&["checkout", "-q", "main"]);
    f.write(
        "prices.py",
        "def net_price(gross):\n    return round(gross / 1.2, 2)\n",
    );
    f.write(
        "invoice.py",
        "from prices import net_price\n\n\ndef line(gross):\n    return f\"net {net_price(gross)}\"\n",
    );
    f.commit("rename");
    let (code, report) = f.run(&["--head", "feature"]);
    assert_eq!(code, 1, "{report}");
    assert_eq!(statuses(&report), ["failed"], "{report}");
}

#[test]
fn a_function_both_sides_edited_fails_only_with_strict() {
    let body =
        "def f(x):\n    a = 1\n    b = 2\n    c = 3\n    d = 4\n    return a + b + c + d + x\n";
    let f = Fixture::new(&pipeline(&[CHECK]));
    f.write("f.py", body);
    f.commit("f");
    f.feature(&[("f.py", &body.replace("d = 4", "d = 40"))]);
    f.git(&["checkout", "-q", "main"]);
    f.write("f.py", &body.replace("a = 1", "a = 10"));
    f.commit("main edits f");

    let (code, report) = f.run(&["--head", "feature"]);
    assert_eq!(code, 0, "{report}");
    let (code, report) = f.run(&["--head", "feature", "--strict"]);
    assert_eq!(code, 1, "{report}");

    // The config can ask for it too; the flag tightens and never loosens it.
    for (strict, flag, exit, status) in [
        (true, false, 1, "failed"),
        (false, false, 0, "passed"),
        (false, true, 1, "failed"),
        (true, true, 1, "failed"),
    ] {
        let step = format!("{CHECK}\nstrict = {strict}");
        f.write(".yonk/ci.toml", &pipeline(&[&step]));
        // The run reads main's commit; two cases in a row write the same file.
        f.git(&["commit", "-q", "--allow-empty", "-am", "strict"]);
        let mut args = vec!["--head", "feature"];
        if flag {
            args.push("--strict");
        }
        let (code, report) = f.run(&args);
        assert_eq!(code, exit, "strict = {strict}, flag {flag}: {report}");
        assert_eq!(statuses(&report), [status], "{report}");
    }
}

#[test]
fn plan_shows_strict() {
    let strict = format!("{CHECK}\nstrict = true");
    let f = Fixture::new(&pipeline(&[&strict, CHECK, VERIFY]));

    let plan = f.yonk(&["ci", "plan"]);
    assert!(plan.status.success(), "{}", text(&plan));
    let shown = String::from_utf8_lossy(&plan.stdout);
    let marked: Vec<bool> = shown
        .lines()
        .skip(1)
        .map(|l| l.contains("strict"))
        .collect();
    assert_eq!(marked, [true, false, false], "{shown}");

    let plan = f.yonk(&["ci", "plan", "--json"]);
    assert!(plan.status.success(), "{}", text(&plan));
    let doc: Value = serde_json::from_slice(&plan.stdout).unwrap();
    assert_eq!(doc["steps"][0]["strict"], true, "{doc}");
    for i in [1, 2] {
        assert_eq!(doc["steps"][i].get("strict"), None, "{doc}");
    }
}

#[test]
fn check_fails_on_a_merge_conflict() {
    let f = Fixture::new(&pipeline(&[CHECK]));
    f.feature(&[("calc.py", GOOD)]);
    f.git(&["checkout", "-q", "main"]);
    f.write("calc.py", &CALC.replace("a + b", "a + b + 0"));
    f.commit("main edits add");
    let (code, report) = f.run(&["--head", "feature"]);
    assert_eq!(code, 1, "{report}");
    assert!(detail(&report, 0).contains("calc.py"), "{report}");
}

#[test]
fn verify_tests_the_head_commit_not_the_working_tree() {
    let f = Fixture::new(&pipeline(&[VERIFY]));
    f.feature(&[("calc.py", BROKEN)]);
    f.git(&["checkout", "-q", "main"]);

    // Head is on another branch: its broken code is what is tested.
    let (code, report) = f.run(&["--head", "feature"]);
    assert_eq!(code, 1, "{report}");
    assert_eq!(statuses(&report), ["failed"], "{report}");
    assert!(f.log("pytest.log").contains("BROKEN"));
    f.assert_no_extra_worktree();

    // Head is checked out, but the tree has an uncommitted break.
    f.git(&["checkout", "-q", "-b", "good", "main"]);
    f.write("calc.py", GOOD);
    f.commit("good");
    f.write("calc.py", BROKEN);
    fs::remove_file(f.path().join("pytest.log")).unwrap();
    let (code, report) = f.run(&[]);
    assert_eq!(code, 0, "{report}");
    assert!(f.log("pytest.log").contains("b + a"));
    assert_eq!(
        fs::read_to_string(f.repo().join("calc.py")).unwrap(),
        BROKEN
    );
    f.assert_no_extra_worktree();
}

#[test]
fn policy_of_the_base_commit_denies() {
    const DENY: &str = r#"{"rules":[{"name":"no-calc","effect":"deny","paths":["calc.py"]}]}"#;
    const ALLOW: &str = r#"{"rules":[]}"#;
    // What the branch does to the policy file.
    let cases: [Option<Option<&str>>; 3] = [None, Some(Some(ALLOW)), Some(None)];
    for change in cases {
        let f = Fixture::new(&pipeline(&[POLICY]));
        f.write(".yonk/policy.json", DENY);
        f.commit("policy");
        f.feature(&[("calc.py", GOOD)]);
        match change {
            None => {}
            Some(Some(rules)) => {
                f.write(".yonk/policy.json", rules);
                f.commit("loosen");
            }
            Some(None) => {
                fs::remove_file(f.repo().join(".yonk/policy.json")).unwrap();
                f.commit("delete");
            }
        }
        let (code, report) = f.run(&[]);
        assert_eq!(code, 1, "{change:?}: {report}");
        assert!(
            detail(&report, 0).contains("no-calc"),
            "{change:?}: {report}"
        );
    }
}

#[test]
fn a_denied_submodule_bump_fails_the_policy_step() {
    const DENY: &str = r#"{"rules":[{"name":"no-vendor","effect":"deny","paths":["vendor/"]}]}"#;
    let f = Fixture::new(&pipeline(&[POLICY]));
    f.write(".yonk/policy.json", DENY);
    f.commit("policy");
    f.feature(&[("notes.txt", "x\n")]);
    let link = format!("160000,{},vendor/lib", "1".repeat(40));
    f.git(&["update-index", "--add", "--cacheinfo", &link]);
    f.git(&["commit", "-q", "-m", "submodule"]);
    let (code, report) = f.run(&[]);
    assert_eq!(code, 1, "{report}");
    let detail = detail(&report, 0);
    assert!(detail.contains("no-vendor") && detail.contains("vendor/lib"), "{report}");
}

#[test]
fn a_missing_or_malformed_policy_fails_when_required() {
    let cases: [(Option<&str>, &str); 2] = [(None, "failed"), (Some("{nope"), "errored")];
    for (rules, status) in cases {
        for (required, exit) in [(true, 1), (false, 0)] {
            let step = format!("{POLICY}\nrequired = {required}");
            // A second step: a run of only optional steps still has one to pass.
            let f = Fixture::new(&pipeline(&[&step, CHECK]));
            if let Some(rules) = rules {
                f.write(".yonk/policy.json", rules);
                f.commit("policy");
            }
            f.feature(&[("calc.py", GOOD)]);
            let (code, report) = f.run(&[]);
            assert_eq!(code, exit, "{rules:?} {required}: {report}");
            assert_eq!(statuses(&report)[0], status, "{report}");
        }
    }
}

#[test]
fn a_failed_run_releases_its_claims_and_environment() {
    // A later step fails, or `up` itself does.
    for (docker, expected) in [
        ("", ["passed", "passed", "failed"]),
        (
            "case \"$*\" in *' up -d '*) exit 1 ;; esac",
            ["passed", "errored", "not-run"],
        ),
    ] {
        let f = Fixture::new(&pipeline(&[CLAIM, ENV, FAIL]));
        f.docker(docker);
        f.write("compose.yaml", "services: {}\n");
        f.commit("compose");
        f.feature(&[("calc.py", GOOD)]);

        let (code, report) = f.run(&[]);
        assert_eq!(code, 1, "{report}");
        assert_eq!(statuses(&report), expected, "{report}");
        assert_eq!(report["steps"][1]["cleanup_error"], Value::Null, "{report}");
        let calls = f.log("docker.log");
        assert!(calls.contains("down --remove-orphans"), "{calls}");
        assert!(calls.contains("-ci-"), "its own project: {calls}");
        let ports = f.log("ports.json");
        assert!(!ports.contains("#ci-"), "ports released: {ports}");
        assert!(f.claims().is_empty());
        f.assert_no_extra_worktree();
    }
}

#[test]
fn claims_the_agent_or_another_agent_held_stay() {
    let f = Fixture::new(&pipeline(&[CLAIM, FAIL]));
    f.feature(&[("calc.py", &GOOD.replace("a - b", "-b + a"))]);

    // The agent's own claim survives; the one the run added does not.
    let out = f.yonk(&["claim", "calc.py::add"]);
    assert!(out.status.success(), "{}", text(&out));
    let (code, report) = f.run(&[]);
    assert_eq!(code, 1, "{report}");
    assert_eq!(statuses(&report), ["passed", "failed"], "{report}");
    assert_eq!(f.claims(), [("a1".to_string(), "add".to_string())]);

    // Another agent's claim stops the run.
    let out = f.yonk(&["claim", "calc.py::sub", "--agent", "other"]);
    assert!(out.status.success(), "{}", text(&out));
    let (code, report) = f.run(&[]);
    assert_eq!(code, 1, "{report}");
    assert_eq!(statuses(&report), ["failed", "not-run"], "{report}");
    assert!(detail(&report, 0).contains("held by other"), "{report}");
    let claims = f.claims();
    assert_eq!(claims.len(), 2, "{claims:?}");
}

#[test]
fn a_queue_step_before_a_required_step_fails() {
    let f = Fixture::new(&pipeline(&[QUEUE, CHECK]));
    let out = f.yonk(&["ci", "run"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(shown.contains("move it before the queue"), "{shown}");
    assert!(shown.contains("not-run"), "{shown}");
    assert!(shown.contains("yonk ci: failed at queue"), "{shown}");
}

const CONFIG: &str = ".yonk/ci.toml";
const NOTICE: &str = "running the working tree's pipeline";

/// `yonk ci run` ends in an error that has every one of `needles`, and does
/// not fall back to the working tree's pipeline.
fn assert_refused(f: &Fixture, needles: &[&str]) {
    let out = f.yonk(&["ci", "run"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    let err = String::from_utf8_lossy(&out.stderr);
    for needle in needles {
        assert!(err.contains(needle), "no {needle:?} in: {err}");
    }
    assert!(!err.contains(NOTICE), "{err}");
}

#[test]
fn a_change_cannot_remove_or_loosen_its_own_gate() {
    let optional = format!("{FAIL}\nrequired = false");
    let cases = [(pipeline(&[CHECK]), 1), (pipeline(&[CHECK, &optional]), 2)];
    for (config, planned) in cases {
        for committed in [true, false] {
            let f = Fixture::new(&pipeline(&[CHECK, FAIL]));
            f.feature(&[("calc.py", GOOD)]);
            f.write(CONFIG, &config);
            if committed {
                f.commit("loosen");
            }
            let (code, report) = f.run(&[]);
            let case = format!("committed {committed}, {config}: {report}");
            assert_eq!(code, 1, "{case}");
            assert_eq!(statuses(&report), ["passed", "failed"], "{case}");
            assert_eq!(report["steps"][1]["required"], true, "{case}");

            // `plan` still shows the working tree's pipeline.
            let plan = f.yonk(&["ci", "plan", "--json"]);
            let doc: Value = serde_json::from_slice(&plan.stdout).unwrap();
            let steps = doc["steps"].as_array().unwrap();
            assert_eq!(steps.len(), planned, "{doc}");
            if let Some(step) = steps.get(1) {
                assert_eq!(step["required"], false, "{doc}");
            }
        }
    }
}

#[test]
fn an_added_step_runs_only_once_it_is_on_main() {
    let f = Fixture::new(&pipeline(&[CHECK]));
    f.feature(&[(CONFIG, &pipeline(&[CHECK, FAIL]))]);
    let (code, report) = f.run(&[]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(statuses(&report), ["passed"], "{report}");

    f.git(&["branch", "-f", "main", "feature"]);
    f.write("calc.py", GOOD);
    f.commit("next change");
    let (code, report) = f.run(&[]);
    assert_eq!(code, 1, "{report}");
    assert_eq!(statuses(&report), ["passed", "failed"], "{report}");
}

#[test]
fn a_changed_main_or_remote_is_refused() {
    let config = pipeline(&[CHECK]);
    let cases = [
        (
            config.replace("main = \"main\"", "main = \"other\""),
            ["main = \"other\"", "main = \"main\""],
        ),
        (
            // Git can fetch from `.`, the repository itself.
            format!("remote = \".\"\n{config}"),
            ["remote = \".\"", "remote = (unset)"],
        ),
    ];
    for (changed, values) in cases {
        let f = Fixture::new(&config);
        f.git(&["branch", "other", "main"]);
        f.feature(&[(CONFIG, &changed)]);
        assert_refused(&f, &values);
        assert_refused(&f, &["can't choose the branch it is gated by"]);
    }
}

#[test]
fn without_a_config_on_main_the_working_trees_runs() {
    let f = Fixture::new(&pipeline(&[CHECK]));
    f.git(&["rm", "-q", CONFIG]);
    f.commit("no pipeline");
    f.feature(&[(CONFIG, &pipeline(&[CHECK, FAIL]))]);
    let out = f.yonk(&["ci", "run"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(shown.contains("lint"), "{shown}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("no .yonk/ci.toml on main"), "{err}");
    assert!(err.contains(NOTICE), "{err}");

    // With one on main there is nothing to say.
    let f = Fixture::new(&pipeline(&[CHECK]));
    f.feature(&[("calc.py", GOOD)]);
    let out = f.yonk(&["ci", "run"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(!text(&out).contains(NOTICE), "{}", text(&out));
}

#[test]
fn an_unusable_config_on_main_is_an_error() {
    let good = pipeline(&[CHECK]);

    let f = Fixture::new("main = \"main\"\n[[step]]\nkind = \"deploy\"\n");
    f.feature(&[(CONFIG, &good)]);
    assert_refused(
        &f,
        &["invalid .yonk/ci.toml on main", "unknown kind deploy"],
    );

    let f = Fixture::new(&good);
    fs::write(f.repo().join(CONFIG), b"main = \"\xff\xfe\"\n").unwrap();
    f.commit("not UTF-8");
    f.feature(&[(CONFIG, &good)]);
    assert_refused(&f, &["not a UTF-8 file"]);

    // Main's `.yonk` tree object is missing: unreadable is not absent.
    let f = Fixture::new(&pipeline(&[CHECK, FAIL]));
    f.feature(&[(CONFIG, &good)]);
    let tree = f.git(&["rev-parse", "main:.yonk"]);
    let (dir, file) = tree.trim().split_at(2);
    fs::remove_file(f.repo().join(".git/objects").join(dir).join(file)).unwrap();
    assert_refused(&f, &["looking for .yonk/ci.toml on main"]);
}
