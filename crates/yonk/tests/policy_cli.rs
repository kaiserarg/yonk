//! `yonk policy check --base --head` against the built binary in temp git
//! repos. No network: only local git.

use std::path::PathBuf;
use std::process::{Command, Output};

const POLICY: &str = r#"{ "rules": [
  { "name": "payments-docs-ok", "effect": "allow", "paths": ["payments/docs/**"] },
  { "name": "no-agent-payments", "effect": "deny", "actors": ["agent"],
    "paths": ["payments/"], "message": "agents can't change payments/" },
  { "name": "auth-review", "effect": "review", "paths": ["src/auth.ts"], "entities": ["verify*"] }
] }"#;

const AUTH: &str = "export function verifyToken(t: string): boolean {\n  return t.length > 0;\n}\n\nexport function logout(): void {\n  return;\n}\n";
const CHARGE: &str =
    "def charge(amount):\n    return amount\n\n\ndef refund(amount):\n    return -amount\n";

struct Repo(PathBuf);

impl Repo {
    /// A repo whose `main` has the policy (unless `policy` is None), a
    /// payments module and an auth module.
    fn new(name: &str, policy: Option<&str>) -> Self {
        let dir =
            std::env::temp_dir().join(format!("yonk-policy-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let repo = Repo(dir);
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "user.email", "t@example.com"]);
        repo.git(&["config", "user.name", "t"]);
        repo.git(&["config", "commit.gpgsign", "false"]);
        if let Some(p) = policy {
            repo.write(".yonk/policy.json", p);
        }
        repo.write("payments/charge.py", CHARGE);
        repo.write("src/auth.ts", AUTH);
        repo.write("README.md", "hi\n");
        repo.commit("base");
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .expect("git is installed");
        assert!(out.status.success(), "git {args:?} failed: {out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn write(&self, path: &str, text: &str) {
        let p = self.0.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    /// A branch off main with `files` changed.
    fn branch(&self, name: &str, files: &[(&str, &str)]) {
        self.git(&["checkout", "-q", "-b", name, "main"]);
        for (p, t) in files {
            self.write(p, t);
        }
        self.commit(name);
        self.git(&["checkout", "-q", "main"]);
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.yonk_in("", args)
    }

    /// Run `yonk` in the directory `dir` of the repo.
    fn yonk_in(&self, dir: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(self.0.join(dir))
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap()
    }

    fn check(&self, head: &str, extra: &[&str]) -> Output {
        let mut args = vec!["policy", "check", "--base", "main", "--head", head];
        args.extend_from_slice(extra);
        self.yonk(&args)
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", stdout(o)))
}

#[test]
fn agent_change_in_payments_is_denied_and_names_the_rule() {
    let repo = Repo::new("deny", Some(POLICY));
    repo.branch(
        "agent/pay",
        &[(
            "payments/charge.py",
            &CHARGE.replace("return amount", "return amount * 2"),
        )],
    );
    let out = repo.check("agent/pay", &[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let text = stdout(&out);
    assert!(text.contains("no-agent-payments"), "{text}");
    assert!(text.contains("payments/charge.py"), "{text}");
    assert!(text.contains("agents can't change payments/"), "{text}");
    assert!(text.contains("DENIED"), "{text}");

    // The same change by a human is allowed: the rule only covers agents.
    let out = repo.check("agent/pay", &["--actor", "human"]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
}

#[test]
fn allowed_changes_exit_0() {
    let repo = Repo::new("allow", Some(POLICY));
    // (branch, files) that the policy allows for an agent.
    let cases: [(&str, &[(&str, &str)]); 3] = [
        ("readme", &[("README.md", "hello\n")]),
        // The allow rule comes first: an exception inside payments/.
        ("pay-docs", &[("payments/docs/guide.md", "how to pay\n")]),
        // auth.ts changed, but not a verify* entity.
        (
            "logout",
            &[(
                "src/auth.ts",
                &AUTH.replace("  return;\n", "  console.log('bye');\n"),
            )],
        ),
    ];
    for (branch, files) in cases {
        repo.branch(branch, files);
        let out = repo.check(branch, &[]);
        assert_eq!(out.status.code(), Some(0), "{branch}: {}", stdout(&out));
        let v = json(&repo.check(branch, &["--json"]));
        assert_eq!(v["verdict"], "allow", "{branch}");
        assert_eq!(v["violations"], serde_json::json!([]), "{branch}");
    }
}

#[test]
fn review_findings_are_printed_but_exit_0() {
    let repo = Repo::new("review", Some(POLICY));
    repo.branch(
        "verify",
        &[("src/auth.ts", &AUTH.replace("t.length > 0", "t.length > 8"))],
    );
    let out = repo.check("verify", &[]);
    assert_eq!(out.status.code(), Some(0));
    let text = stdout(&out);
    assert!(text.contains("auth-review"), "{text}");
    assert!(text.contains("src/auth.ts::verifyToken"), "{text}");
}

#[test]
fn missing_config_exits_0_with_a_note() {
    let repo = Repo::new("missing", None);
    repo.branch(
        "agent/pay",
        &[("payments/charge.py", "def charge(a):\n    return 0\n")],
    );
    let out = repo.check("agent/pay", &[]);
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout(&out).contains("no policy found"), "{}", stdout(&out));
    let v = json(&repo.check("agent/pay", &["--json"]));
    assert_eq!(v["verdict"], "allow");
    assert!(v["note"].as_str().unwrap().contains("no policy found"));
}

#[test]
fn policy_is_read_from_base_so_a_branch_cannot_loosen_it() {
    let repo = Repo::new("loosen", Some(POLICY));
    repo.branch(
        "agent/sneaky",
        &[
            (".yonk/policy.json", r#"{ "rules": [] }"#),
            ("payments/charge.py", "def charge(a):\n    return 0\n"),
        ],
    );
    let out = repo.check("agent/sneaky", &[]);
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
}

#[test]
fn json_lists_violations_with_rule_path_and_entity() {
    let repo = Repo::new("json", Some(POLICY));
    repo.branch(
        "agent/both",
        &[
            (
                "payments/charge.py",
                &CHARGE.replace("return -amount", "return 0"),
            ),
            ("src/auth.ts", &AUTH.replace("t.length > 0", "t.length > 8")),
        ],
    );
    let out = repo.check("agent/both", &["--json"]);
    assert_eq!(out.status.code(), Some(1));
    let v = json(&out);
    assert_eq!(v["verdict"], "deny");
    assert_eq!(v["actor"], "agent");
    let found: Vec<(String, String, Option<String>)> = v["violations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            (
                x["rule"].as_str().unwrap().to_string(),
                x["path"].as_str().unwrap().to_string(),
                x["entity"].as_str().map(str::to_string),
            )
        })
        .collect();
    let want = |r: &str, p: &str, e: Option<&str>| (r.into(), p.into(), e.map(str::to_string));
    // The deny rule fires on the path and on the changed entity.
    assert!(
        found.contains(&want("no-agent-payments", "payments/charge.py", None)),
        "{found:?}"
    );
    assert!(
        found.contains(&want(
            "no-agent-payments",
            "payments/charge.py",
            Some("refund")
        )),
        "{found:?}"
    );
    assert!(
        found.contains(&want("auth-review", "src/auth.ts", Some("verifyToken"))),
        "{found:?}"
    );
    // Unchanged entities are not targets.
    assert!(
        !found.iter().any(|f| f.2.as_deref() == Some("charge")),
        "{found:?}"
    );
    assert!(
        !found.iter().any(|f| f.2.as_deref() == Some("logout")),
        "{found:?}"
    );
}

#[test]
fn explicit_config_file_is_used_and_must_exist() {
    let repo = Repo::new("config", None);
    repo.branch("agent/pay", &[("payments/x.py", "x = 1\n")]);
    let cfg = repo.0.join("policy-outside.json");
    std::fs::write(&cfg, POLICY).unwrap();
    let cfg_s = cfg.to_string_lossy().into_owned();
    let out = repo.check("agent/pay", &["--config", &cfg_s]);
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));

    let missing = repo.0.join("nope.json");
    let out = repo.check("agent/pay", &["--config", &missing.to_string_lossy()]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "a typo must not switch the gate off"
    );
}

#[test]
fn errors_are_reported_not_panics() {
    let repo = Repo::new("errors", Some("{ not json"));
    repo.branch("b", &[("README.md", "x\n")]);
    let bad_policy = repo.check("b", &[]);
    assert_eq!(bad_policy.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_policy.stderr).contains("invalid policy"));
    let bad_ref = repo.check("no-such-branch", &[]);
    assert_eq!(bad_ref.status.code(), Some(2));
    let bad_actor = repo.check("b", &["--actor", "robot"]);
    assert_eq!(bad_actor.status.code(), Some(2));
}

/// Point the submodule at `path` to the commit `id` and commit that.
fn link(repo: &Repo, path: &str, id: &str) {
    let info = format!("160000,{id},{path}");
    repo.git(&["update-index", "--add", "--cacheinfo", &info]);
    repo.git(&["commit", "-q", "-m", &format!("{path} at {id}")]);
}

#[test]
fn a_submodule_is_a_changed_path() {
    const VENDOR: &str =
        r#"{"rules":[{"name":"no-vendor","effect":"deny","paths":["vendor/","moved.ts"]}]}"#;
    const ID: [&str; 2] = [
        "1111111111111111111111111111111111111111",
        "2222222222222222222222222222222222222222",
    ];
    let repo = Repo::new("submodule", Some(VENDOR));
    // `git diff` leaves this submodule out unless told not to.
    repo.write(
        ".gitmodules",
        "[submodule \"lib\"]\n\tpath = vendor/lib\n\turl = ../lib\n\tignore = all\n",
    );
    repo.write("moved.ts", AUTH);
    repo.commit("files");
    link(&repo, "vendor/lib", ID[0]);

    let start = |name: &str| repo.git(&["checkout", "-q", "-f", "-B", name, "main"]);
    start("bump");
    link(&repo, "vendor/lib", ID[1]);
    start("add");
    link(&repo, "vendor/new", ID[0]);
    start("remove");
    repo.git(&["update-index", "--force-remove", "vendor/lib"]);
    repo.git(&["commit", "-q", "-m", "remove"]);
    start("file-to-submodule");
    repo.git(&["update-index", "--force-remove", "moved.ts"]);
    link(&repo, "moved.ts", ID[0]);
    start("elsewhere");
    link(&repo, "third_party/lib", ID[0]);

    for (head, path) in [
        ("bump", "vendor/lib"),
        ("add", "vendor/new"),
        ("remove", "vendor/lib"),
        ("file-to-submodule", "moved.ts"),
    ] {
        let out = repo.check(head, &["--json"]);
        assert_eq!(out.status.code(), Some(1), "{head}: {out:?}");
        let v = json(&out);
        assert_eq!(v["changes"], 1, "{head}: {v}");
        assert_eq!(v["violations"][0]["rule"], "no-vendor", "{head}: {v}");
        assert_eq!(v["violations"][0]["path"], path, "{head}: {v}");
    }
    let out = repo.check("elsewhere", &["--json"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(json(&out)["changes"], 1);

    // `--history` judges the same changes.
    repo.git(&["checkout", "-q", "-f", "bump"]);
    let out = repo.yonk(&[
        "policy", "check", "--base", "bump", "--history", "1", "--json",
    ]);
    assert_eq!(json(&out)["changes"][0]["verdict"], "deny", "{out:?}");
}

/// `diff.relative` makes `git diff` in a subdirectory leave out every path
/// outside it.
#[test]
fn a_subdirectory_checks_the_whole_change_whatever_diff_relative_says() {
    let repo = Repo::new("relative", Some(POLICY));
    repo.branch(
        "agent/charge",
        &[
            ("payments/charge.py", "def charge(amount):\n    return 0\n"),
            ("src/auth.ts", "export function logout(): void {}\n"),
        ],
    );
    let args = ["policy", "check", "--base", "main", "--head"];
    let args = [&args[..], &["agent/charge", "--actor", "agent", "--json"]].concat();
    let root = repo.yonk_in("", &args);
    assert_eq!(root.status.code(), Some(1), "{root:?}");
    for relative in ["false", "true"] {
        repo.git(&["config", "diff.relative", relative]);
        // `src` has one of the two changed files, `payments` the denied one.
        for dir in ["", "src", "payments"] {
            let o = repo.yonk_in(dir, &args);
            assert_eq!(o.status.code(), Some(1), "{relative}, {dir:?}: {o:?}");
            assert_eq!(json(&o), json(&root), "{relative}, {dir:?}");
        }
    }
}
