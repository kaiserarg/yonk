//! `yonk claim` / `yonk who`: run the built binary in a temp git repo and check
//! exit codes and output for a new claim, a conflicting claim, an expired claim,
//! a release, and `who` (text and JSON). No network: only local `git init`.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use test_support::TempDir;

/// Exit code `yonk claim` uses when another agent holds an overlapping claim.
const EXIT_CONFLICT: i32 = 4;

/// A fresh git repo under the temp dir, removed on drop.
struct Repo(TempDir);

impl Repo {
    fn new(name: &str) -> Self {
        let dir = TempDir::new(&format!("claims-cli-{name}"));
        let st = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .expect("git is installed");
        assert!(st.success(), "git init failed");
        Repo(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// Run `yonk <args>` inside the repo with no `YONK_AGENT` from the caller.
    fn yonk(&self, args: &[&str]) -> Output {
        yonk_in(&self.0, args)
    }

    fn board_file(&self) -> PathBuf {
        self.0.join(".git").join("yonk").join("claims.json")
    }
}

fn yonk_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(args)
        .current_dir(dir)
        .env_remove("YONK_AGENT_ID")
        .env_remove("YONK_AGENT")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir))
        .output()
        .expect("run yonk")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("yonk exited normally")
}

#[test]
fn new_claim_succeeds_and_shows_in_who() {
    let repo = Repo::new("new");
    let o = repo.yonk(&["claim", "--agent", "alice", "src/a.ts::foo"]);
    assert_eq!(code(&o), 0, "stderr: {}", stderr(&o));
    assert!(
        stdout(&o).contains("claimed src/a.ts::foo as alice"),
        "{}",
        stdout(&o)
    );
    assert!(repo.board_file().is_file(), "board written under .git/yonk");

    let o = repo.yonk(&["who"]);
    assert_eq!(code(&o), 0);
    let out = stdout(&o);
    assert!(out.contains("src/a.ts::foo"), "{out}");
    assert!(out.contains("alice"), "{out}");
}

#[test]
fn conflicting_claim_exits_4_without_writing() {
    let repo = Repo::new("conflict");
    assert_eq!(
        code(&repo.yonk(&["claim", "--agent", "alice", "src/a.ts::foo"])),
        0
    );

    // A whole-file claim overlaps alice's symbol claim.
    let o = repo.yonk(&["claim", "--agent", "bob", "src/a.ts"]);
    assert_eq!(code(&o), EXIT_CONFLICT, "stderr: {}", stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("overlap: src/a.ts::foo"), "{err}");
    assert!(err.contains("not claimed"), "{err}");
    assert!(!stdout(&o).contains("claimed"), "{}", stdout(&o));

    // Bob's claim was not recorded.
    let o = repo.yonk(&["who", "--json"]);
    assert_eq!(code(&o), 0);
    let live: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let agents: Vec<&str> = live["claims"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["agent"].as_str().unwrap())
        .collect();
    assert_eq!(agents, ["alice"]);

    // A different symbol in the same file does not conflict.
    let o = repo.yonk(&["claim", "--agent", "bob", "src/a.ts::bar"]);
    assert_eq!(code(&o), 0, "stderr: {}", stderr(&o));
}

#[test]
fn force_claims_despite_overlap() {
    let repo = Repo::new("force");
    assert_eq!(code(&repo.yonk(&["claim", "--agent", "alice", "x.py"])), 0);
    let o = repo.yonk(&["claim", "--agent", "bob", "--force", "x.py"]);
    assert_eq!(code(&o), 0, "stderr: {}", stderr(&o));
    assert!(stderr(&o).contains("overlap: x.py"), "{}", stderr(&o));
    assert!(stdout(&o).contains("claimed x.py as bob"));
}

#[test]
fn expired_claim_neither_blocks_nor_shows() {
    let repo = Repo::new("expired");
    // An old claim by alice, long expired (created at t=1 with a 60s TTL).
    let file = repo.board_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        r#"{"version":1,"claims":[{"agent":"alice","branch":"main","path":"src/a.ts","created_at":1,"ttl_secs":60}]}"#,
    )
    .unwrap();

    let o = repo.yonk(&["who"]);
    assert_eq!(code(&o), 0);
    assert_eq!(stdout(&o).trim(), "no live claims");

    let o = repo.yonk(&["claim", "--agent", "bob", "src/a.ts"]);
    assert_eq!(code(&o), 0, "stderr: {}", stderr(&o));
    assert!(!stderr(&o).contains("overlap"), "{}", stderr(&o));

    let o = repo.yonk(&["who", "--json"]);
    let live: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let live = live["claims"].as_array().unwrap();
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(live[0]["agent"], "bob");
}

#[test]
fn release_frees_the_target() {
    let repo = Repo::new("release");
    assert_eq!(
        code(&repo.yonk(&["claim", "--agent", "alice", "a.go", "b.go"])),
        0
    );

    // Release one target.
    let o = repo.yonk(&["claim", "--agent", "alice", "--release", "a.go"]);
    assert_eq!(code(&o), 0, "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o).trim(), "released 1 claim(s)");

    // Bob can now take it; b.go is still held.
    assert_eq!(code(&repo.yonk(&["claim", "--agent", "bob", "a.go"])), 0);
    assert_eq!(
        code(&repo.yonk(&["claim", "--agent", "bob", "b.go"])),
        EXIT_CONFLICT
    );

    // Release with no targets drops all of alice's claims.
    let o = repo.yonk(&["claim", "--agent", "alice", "--release"]);
    assert_eq!(code(&o), 0);
    assert_eq!(stdout(&o).trim(), "released 1 claim(s)");
    assert_eq!(code(&repo.yonk(&["claim", "--agent", "bob", "b.go"])), 0);

    // Releasing someone else's claim releases nothing.
    let o = repo.yonk(&["claim", "--agent", "alice", "--release", "a.go"]);
    assert_eq!(code(&o), 0);
    assert_eq!(stdout(&o).trim(), "released 0 claim(s)");
}

#[test]
fn who_filters_and_reports_empty_board() {
    let repo = Repo::new("who");
    let o = repo.yonk(&["who"]);
    assert_eq!(code(&o), 0, "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o).trim(), "no live claims");

    let o = repo.yonk(&["who", "--json"]);
    assert_eq!(code(&o), 0);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["claims"], serde_json::json!([]));

    assert_eq!(
        code(&repo.yonk(&["claim", "--agent", "alice", "src/a.ts::foo"])),
        0
    );
    assert_eq!(
        code(&repo.yonk(&["claim", "--agent", "bob", "lib/b.py"])),
        0
    );

    let o = repo.yonk(&["who", "src/a.ts"]);
    assert_eq!(code(&o), 0);
    let out = stdout(&o);
    assert!(out.contains("alice"), "{out}");
    assert!(!out.contains("bob"), "{out}");

    let o = repo.yonk(&["who", "--json", "lib/b.py"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let v = v["claims"].as_array().unwrap();
    assert_eq!(v.len(), 1);
    assert_eq!(v[0]["agent"], "bob");
    assert_eq!(v[0]["path"], "lib/b.py");
}

#[test]
fn agent_defaults_to_yonk_agent_env() {
    let repo = Repo::new("envagent");
    let o = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["claim", "f.ts"])
        .current_dir(repo.path())
        .env_remove("YONK_AGENT_ID")
        .env("YONK_AGENT", "carol")
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "stderr: {}", stderr(&o));
    assert!(
        stdout(&o).contains("claimed f.ts as carol"),
        "{}",
        stdout(&o)
    );
}

/// `$YONK_AGENT_ID` names the agent, and wins over `$YONK_AGENT`, as it does
/// for the auto-claim hook.
#[test]
fn agent_defaults_to_yonk_agent_id_env_over_yonk_agent() {
    let repo = Repo::new("envagentid");
    let run = |args: &[&str], env: &[(&str, &str)]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
        cmd.args(args)
            .current_dir(repo.path())
            .env_remove("YONK_AGENT_ID")
            .env_remove("YONK_AGENT")
            .env("GIT_CEILING_DIRECTORIES", repo.path().parent().unwrap());
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.output().unwrap()
    };
    let o = run(&["claim", "f.ts"], &[("YONK_AGENT_ID", "dave")]);
    assert_eq!(code(&o), 0, "stderr: {}", stderr(&o));
    assert!(
        stdout(&o).contains("claimed f.ts as dave"),
        "{}",
        stdout(&o)
    );

    let both = [("YONK_AGENT_ID", "erin"), ("YONK_AGENT", "frank")];
    let o = run(&["claim", "g.ts"], &both);
    assert_eq!(code(&o), 0, "stderr: {}", stderr(&o));
    assert!(
        stdout(&o).contains("claimed g.ts as erin"),
        "{}",
        stdout(&o)
    );

    // An empty $YONK_AGENT_ID counts as unset.
    let o = run(
        &["claim", "h.ts"],
        &[("YONK_AGENT_ID", ""), ("YONK_AGENT", "gina")],
    );
    assert_eq!(code(&o), 0, "stderr: {}", stderr(&o));
    assert!(
        stdout(&o).contains("claimed h.ts as gina"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn bad_input_fails_without_panicking() {
    let repo = Repo::new("bad");
    for args in [
        &["claim", "--agent", "a"][..],
        &["claim", "--agent", "a", "f.ts::"],
        &["claim", "--agent", "a", "--ttl", "0", "f.ts"],
        &["claim", "--agent", "a", "--ttl", "soon", "f.ts"],
    ] {
        let o = repo.yonk(args);
        let c = code(&o);
        assert!(c != 0 && c != EXIT_CONFLICT, "{args:?} exited {c}");
        assert!(!stderr(&o).contains("panicked"), "{args:?}: {}", stderr(&o));
    }
}

#[test]
fn outside_a_git_repo_fails_cleanly() {
    let dir = TempDir::new("claims-cli-nogit");
    for args in [&["claim", "--agent", "a", "f.ts"][..], &["who"]] {
        let o = yonk_in(&dir, args);
        let c = code(&o);
        assert!(c != 0 && c != EXIT_CONFLICT, "{args:?} exited {c}");
        assert!(
            stderr(&o).contains("not inside a git repository"),
            "{args:?}: {}",
            stderr(&o)
        );
    }
}

/// Every (held, requested) intent pair and whether the request clashes.
const INTENT_PAIRS: [(&str, &str, bool); 16] = [
    ("replace", "replace", true),
    ("replace", "extend", true),
    ("replace", "remove", true),
    ("replace", "read", false),
    ("extend", "replace", true),
    ("extend", "extend", false),
    ("extend", "remove", true),
    ("extend", "read", false),
    ("remove", "replace", true),
    ("remove", "extend", true),
    ("remove", "remove", true),
    ("remove", "read", false),
    ("read", "replace", false),
    ("read", "extend", false),
    ("read", "remove", false),
    ("read", "read", false),
];

#[test]
fn claim_intents_clash_by_the_table() {
    let repo = Repo::new("intents");
    for (i, (held, wanted, clash)) in INTENT_PAIRS.iter().enumerate() {
        let target = format!("src/f{i}.ts::run");
        let o = repo.yonk(&["claim", "--agent", "alice", "--intent", held, &target]);
        assert_eq!(code(&o), 0, "{held}: {}", stderr(&o));
        assert!(
            stdout(&o).contains(&format!("as alice ({held})")),
            "{}",
            stdout(&o)
        );

        // `who --intent` answers before claiming; exit 4 means a clash.
        let file = format!("src/f{i}.ts");
        let o = repo.yonk(&["who", "--agent", "bob", "--intent", wanted, &file]);
        let want_code = if *clash { EXIT_CONFLICT } else { 0 };
        assert_eq!(
            code(&o),
            want_code,
            "who {held} vs {wanted}: {}",
            stdout(&o)
        );
        if *clash {
            let out = stdout(&o);
            assert!(
                out.contains(&format!("[{held} clashes with your {wanted}]")),
                "{out}"
            );
        } else {
            assert!(stdout(&o).contains("no clashing claims"), "{}", stdout(&o));
        }
        let o = repo.yonk(&["who", "--json", "--agent", "bob", "--intent", wanted, &file]);
        let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
        let v = v["claims"].as_array().unwrap();
        assert_eq!(v.len(), usize::from(*clash));
        if *clash {
            assert_eq!(v[0]["intent"], *held);
        }

        let o = repo.yonk(&["claim", "--agent", "bob", "--intent", wanted, &file]);
        assert_eq!(code(&o), want_code, "{held} vs {wanted}: {}", stderr(&o));
        if *clash {
            let err = stderr(&o);
            assert!(err.contains("alice on"), "{err}");
            assert!(err.contains(&format!("intent={held}")), "{err}");
        }
    }
}

#[test]
fn old_board_without_intent_still_loads_and_blocks_writers() {
    let repo = Repo::new("oldboard");
    let file = repo.board_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        r#"{"version":1,"claims":[{"agent":"alice","branch":"main","path":"a.ts","created_at":1,"ttl_secs":99999999999}]}"#,
    )
    .unwrap();
    let o = repo.yonk(&["who", "--json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["claims"][0]["intent"], "replace");
    let o = repo.yonk(&["claim", "--agent", "bob", "--intent", "extend", "a.ts"]);
    assert_eq!(code(&o), EXIT_CONFLICT);
    let o = repo.yonk(&["claim", "--agent", "bob", "--intent", "read", "a.ts"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
}

#[test]
fn bad_intent_is_rejected() {
    let repo = Repo::new("badintent");
    for args in [
        &["claim", "--agent", "a", "--intent", "write", "f.ts"][..],
        &["who", "--intent", "read"],
    ] {
        let o = repo.yonk(args);
        let c = code(&o);
        assert!(c != 0 && c != EXIT_CONFLICT, "{args:?} exited {c}");
        assert!(!stderr(&o).contains("panicked"), "{}", stderr(&o));
    }
}
