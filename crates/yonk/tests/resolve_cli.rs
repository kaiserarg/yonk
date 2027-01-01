//! End to end for `yonk resolve` (bead yonk-dff.4): a real `git merge` with
//! yonk as the merge driver leaves a conflict in `main`; a good fix is
//! accepted and leaves the file clean and staged, a fix that still calls a
//! function the other side renamed is refused with exit 2 and JSON reasons.

use std::path::PathBuf;
use std::process::{Command, Output};

const BASE: &str = "def helper():\n    return 1\n\n\ndef main():\n    return 0\n";

struct Repo(PathBuf);

impl Repo {
    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.0)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG_COUNT")
            .env("GIT_CONFIG_GLOBAL", self.0.join(".no-global-config"))
            .env("GIT_CEILING_DIRECTORIES", self.0.parent().unwrap())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid");
        c
    }

    fn git(&self, args: &[&str]) -> Output {
        let out = self.cmd("git").args(args).output().unwrap();
        assert!(
            out.status.success() || args[0] == "merge",
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .output()
            .unwrap()
    }

    fn write(&self, name: &str, text: &str) {
        let p = self.0.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap()
    }

    /// Ours renames `helper` to `assist` and edits `main`; theirs edits
    /// `main` to call `helper`. The merge conflicts in `main` only.
    fn conflicted(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-resolve-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        let bin = env!("CARGO_BIN_EXE_yonk");
        r.git(&[
            "config",
            "merge.yonk.driver",
            &format!("'{bin}' merge --marker-size %L %O %A %B %P"),
        ]);
        r.write(".gitattributes", "*.py merge=yonk\n");
        r.write("src/app.py", BASE);
        r.git(&["add", "."]);
        r.git(&["commit", "-qm", "base"]);
        r.git(&["checkout", "-qb", "feature"]);
        r.write(
            "src/app.py",
            &BASE.replace("return 0", "return helper() * 2"),
        );
        r.git(&["commit", "-qam", "feat: double the helper"]);
        r.git(&["checkout", "-q", "main"]);
        r.write(
            "src/app.py",
            &BASE
                .replace("helper", "assist")
                .replace("return 0", "return assist() + 1"),
        );
        r.git(&["commit", "-qam", "refactor: rename helper to assist"]);
        let out = r.git(&["merge", "-q", "feature"]);
        assert!(!out.status.success(), "the merge conflicts");
        let text = r.read("src/app.py");
        assert!(text.contains("(yonk: main, "), "{text}");
        r
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const PACKET: &str = ".git/yonk/conflicts/src/app.py.json";

fn json(out: &Output) -> serde_json::Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{e}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

#[test]
fn a_good_fix_is_accepted_and_the_file_is_clean() {
    let r = Repo::conflicted("good");
    r.write("fix.py", "def main():\n    return assist() * 2 + 1\n");
    let out = r.yonk(&["resolve", "src/app.py::main", "--with", "fix.py"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v["status"], "resolved");
    assert_eq!(v["clean"], true);
    assert_eq!(v["staged"], true);
    assert_eq!(
        r.read("src/app.py"),
        "def assist():\n    return 1\n\n\ndef main():\n    return assist() * 2 + 1\n"
    );
    assert!(!r.0.join(PACKET).exists(), "the packet is gone");
    let status = r.git(&["status", "--porcelain", "--", "src/app.py"]);
    assert_eq!(String::from_utf8_lossy(&status.stdout), "M  src/app.py\n");
}

#[test]
fn a_fix_that_leaves_an_unresolved_name_is_refused() {
    let r = Repo::conflicted("bad");
    let before = r.read("src/app.py");
    r.write("fix.py", "def main():\n    return helper() * 2 + 1\n");
    let out = r.yonk(&["resolve", "src/app.py::main", "--with", "fix.py"]);
    assert_eq!(out.status.code(), Some(2));
    let v = json(&out);
    assert_eq!(v["status"], "refused");
    assert_eq!(v["reasons"][0]["kind"], "unresolved-name");
    assert_eq!(v["reasons"][0]["symbol"], "helper");
    assert_eq!(r.read("src/app.py"), before, "nothing written");
    assert!(r.0.join(PACKET).exists(), "the packet stays");
}

#[test]
fn a_resolver_command_gets_the_packet_and_its_fix_is_checked() {
    let r = Repo::conflicted("resolver");
    // The resolver sees the packet narrowed to `main`, then prints a fix.
    let script =
        "grep -q '\"entity\": \"main\"' && printf 'def main():\\n    return assist() * 3\\n'";
    let out = r.yonk(&["resolve", "src/app.py", "--resolver", script]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v[0]["status"], "resolved");
    assert!(r.read("src/app.py").ends_with("return assist() * 3\n"));

    let r = Repo::conflicted("resolver-bad");
    let out = r.yonk(&[
        "resolve",
        "src/app.py::main",
        "--resolver",
        "printf 'def main():\\n    return helper()\\n'",
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["reasons"][0]["kind"], "unresolved-name");

    let out = r.yonk(&["resolve", "src/app.py::main", "--resolver", "exit 3"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["reasons"][0]["kind"], "resolver-failed");
}

#[test]
fn take_ours_and_stdin() {
    let r = Repo::conflicted("take");
    let out = r.yonk(&["resolve", "src/app.py::main", "--take", "ours"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(r.read("src/app.py").ends_with("return assist() + 1\n"));

    let r = Repo::conflicted("stdin");
    let mut child = r
        .cmd(env!("CARGO_BIN_EXE_yonk"))
        .args(["resolve", "src/app.py::main", "--with", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"def main():\n    return assist()\n")
        .unwrap();
    assert!(child.wait_with_output().unwrap().status.success());
    assert!(r.read("src/app.py").ends_with("return assist()\n"));
}

#[test]
fn unknown_entity_is_an_error() {
    let r = Repo::conflicted("unknown");
    let out = r.yonk(&["resolve", "src/app.py::nope", "--take", "ours"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("open: main"));
}

#[test]
fn dry_run_checks_the_fix_and_writes_nothing() {
    let r = Repo::conflicted("dry");
    let before = r.read("src/app.py");
    r.write("fix.py", "def main():\n    return assist() * 2 + 1\n");
    let out = r.yonk(&[
        "--dry-run",
        "resolve",
        "src/app.py::main",
        "--with",
        "fix.py",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v["status"], "would-resolve");
    assert_eq!(v["clean"], true);
    assert_eq!(v["staged"], false);
    assert_eq!(r.read("src/app.py"), before, "nothing written");
    assert!(r.0.join(PACKET).exists(), "the packet stays");
}

#[test]
fn a_partial_fix_keeps_the_packet_current() {
    // Two conflicted functions: fixing one rewrites the packet so that only
    // the other is left, with its hunk's new line number.
    let dir = std::env::temp_dir().join(format!("yonk-resolve-two-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let r = Repo(dir);
    r.git(&["init", "-q", "-b", "main"]);
    let bin = env!("CARGO_BIN_EXE_yonk");
    r.git(&[
        "config",
        "merge.yonk.driver",
        &format!("'{bin}' merge --marker-size %L %O %A %B %P"),
    ]);
    r.write(".gitattributes", "*.py merge=yonk\n");
    // Distinct texts per function: the packet matches blocks to entities by
    // text, and identical blocks are a known packet weakness (see Follow-ups).
    let base = "def a():\n    return 0\n\n\ndef keep():\n    x = 1\n    y = 2\n    return x + y\n\n\ndef b():\n    return 9\n";
    r.write("src/app.py", base);
    r.git(&["add", "."]);
    r.git(&["commit", "-qm", "base"]);
    r.git(&["checkout", "-qb", "feature"]);
    r.write(
        "src/app.py",
        &base
            .replace("return 0", "return 2")
            .replace("return 9", "return 20"),
    );
    r.git(&["commit", "-qam", "theirs"]);
    r.git(&["checkout", "-q", "main"]);
    r.write(
        "src/app.py",
        &base
            .replace("return 0", "return 1")
            .replace("return 9", "return 10"),
    );
    r.git(&["commit", "-qam", "ours"]);
    assert!(!r.git(&["merge", "-q", "feature"]).status.success());

    r.write("fix.py", "def a():\n    return 3\n");
    let out = r.yonk(&["resolve", "src/app.py::a", "--with", "fix.py"]);
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v["clean"], false);
    assert_eq!(v["remaining"], serde_json::json!(["b"]));
    let packet: serde_json::Value =
        serde_json::from_str(&r.read(PACKET)).expect("packet still there");
    let names: Vec<&str> = packet["conflicts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["entity"].as_str())
        .collect();
    assert_eq!(names, ["b"]);
    let hunks = packet["hunks"].as_array().unwrap();
    assert_eq!(hunks.len(), 1);
    let text = r.read("src/app.py");
    let open = text.lines().position(|l| l.starts_with("<<<<<<<")).unwrap() + 1;
    assert_eq!(hunks[0]["line"], open);
    assert_eq!(packet["conflicts"][0]["lines"], serde_json::json!([open]));
    assert!(text.starts_with("def a():\n    return 3\n"), "{text}");
    // The listing still reads the rewritten packet.
    let out = r.yonk(&["conflicts", "--json"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("src/app.py"));
}

/// Two conflicted functions, `a` (c1) and `b` (c2), in `src/app.py`.
fn two_conflicts(name: &str) -> Repo {
    let dir = std::env::temp_dir().join(format!("yonk-resolve-ids-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let r = Repo(dir);
    r.git(&["init", "-q", "-b", "main"]);
    let bin = env!("CARGO_BIN_EXE_yonk");
    r.git(&[
        "config",
        "merge.yonk.driver",
        &format!("'{bin}' merge --marker-size %L %O %A %B %P"),
    ]);
    r.write(".gitattributes", "*.py merge=yonk\n");
    let base = "def a():\n    return 0\n\n\ndef keep():\n    x = 1\n    y = 2\n    return x + y\n\n\ndef b():\n    return 9\n";
    r.write("src/app.py", base);
    r.git(&["add", "."]);
    r.git(&["commit", "-qm", "base"]);
    r.git(&["checkout", "-qb", "feature"]);
    r.write(
        "src/app.py",
        &base
            .replace("return 0", "return 2")
            .replace("return 9", "return 20"),
    );
    r.git(&["commit", "-qam", "theirs"]);
    r.git(&["checkout", "-q", "main"]);
    r.write(
        "src/app.py",
        &base
            .replace("return 0", "return 1")
            .replace("return 9", "return 10"),
    );
    r.git(&["commit", "-qam", "ours"]);
    assert!(!r.git(&["merge", "-q", "feature"]).status.success());
    r
}

#[test]
fn conflicts_shows_short_ids_in_text_and_json() {
    let r = two_conflicts("show");
    let out = r.yonk(&["conflicts", "src/app.py"]);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("  c1 function a\n"), "{text}");
    assert!(text.contains("  c2 function b\n"), "{text}");
    assert!(text.contains("yonk resolve src/app.py c1="), "{text}");
    let out = r.yonk(&["conflicts", "--json"]);
    let v = json(&out);
    assert_eq!(
        v["packets"][0]["ids"],
        serde_json::json!({ "c1": "a", "c2": "b" })
    );
}

#[test]
fn short_ids_resolve_several_conflicts_in_one_call() {
    let r = two_conflicts("many");
    r.write("fix.py", "def a():\n    return 3\n");
    let out = r.yonk(&[
        "resolve",
        "src/app.py",
        "c1=@fix.py",
        "c2=def b(): return 30",
    ]);
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    let reports = v.as_array().expect("one report per id");
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0]["id"], "c1");
    assert_eq!(reports[0]["entity"], "a");
    assert_eq!(reports[1]["id"], "c2");
    assert_eq!(reports[1]["entity"], "b");
    assert_eq!(reports[1]["clean"], true);
    assert_eq!(reports[1]["staged"], true);
    let text = r.read("src/app.py");
    assert!(text.starts_with("def a():\n    return 3\n"), "{text}");
    assert!(text.contains("def b(): return 30"), "{text}");
    assert!(!text.contains("<<<<<<<"), "{text}");
    assert!(!r.0.join(PACKET).exists());
}

#[test]
fn short_id_sides_and_entity_by_id() {
    let r = two_conflicts("sides");
    // `<path>::c2` names `b` by its id.
    let out = r.yonk(&["resolve", "src/app.py::c2", "--take", "theirs"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(
        (v["id"].as_str(), v["entity"].as_str()),
        (Some("c2"), Some("b"))
    );
    // Ids are renumbered: `a` is still c1, and the only one left.
    let out = r.yonk(&["resolve", "src/app.py", "c1=ours"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v[0]["clean"], true);
    let text = r.read("src/app.py");
    assert!(text.contains("def a():\n    return 1\n"), "{text}");
    assert!(text.contains("def b():\n    return 20\n"), "{text}");
}

#[test]
fn a_bad_short_id_changes_nothing() {
    let r = two_conflicts("bad");
    let before = r.read("src/app.py");
    let packet = r.read(PACKET);
    for args in [
        &["resolve", "src/app.py", "c1=ours", "c3=theirs"][..],
        &["resolve", "src/app.py", "c1=ours", "c1=theirs"],
        &["resolve", "src/app.py", "a=ours"],
        &["resolve", "src/app.py", "c1"],
        &["resolve", "src/app.py", "c1="],
        &["resolve", "src/app.py::a", "c1=ours"],
        &["resolve", "src/app.py", "c1=ours", "--take", "theirs"],
        &["resolve", "src/app.py::c9", "--take", "theirs"],
        &["resolve", "src/app.py", "c1=ours", "c2=@missing.py"],
    ] {
        let out = r.yonk(args);
        assert!(!out.status.success(), "{args:?} should fail");
        assert_eq!(r.read("src/app.py"), before, "{args:?}");
        assert_eq!(r.read(PACKET), packet, "{args:?}");
    }
    let out = r.yonk(&["resolve", "src/app.py", "c1=ours", "c3=theirs"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("no conflict c3") && err.contains("a (c1), b (c2)"),
        "{err}"
    );
}

#[test]
fn a_refused_short_id_fix_keeps_going_and_exits_2() {
    let r = two_conflicts("refused");
    // c1's text does not parse; c2's is fine.
    let out = r.yonk(&["resolve", "src/app.py", "c1=def a(:", "c2=theirs"]);
    assert_eq!(out.status.code(), Some(2));
    let v = json(&out);
    assert_eq!(v[0]["status"], "refused");
    assert_eq!(v[1]["status"], "resolved");
    assert!(r.read("src/app.py").contains("<<<<<<<"));
}

#[test]
fn a_failed_git_add_is_reported_and_exits_1() {
    let r = Repo::conflicted("stage-fail");
    // Another git process holds the index: `git add` cannot take the lock.
    std::fs::write(r.0.join(".git/index.lock"), "").unwrap();
    r.write("fix.py", "def main():\n    return assist() * 2 + 1\n");
    let out = r.yonk(&["resolve", "src/app.py::main", "--with", "fix.py"]);
    std::fs::remove_file(r.0.join(".git/index.lock")).unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v["status"], "resolved");
    assert_eq!(v["clean"], true);
    assert_eq!(v["staged"], false);
    let err = v["stage_error"].as_str().unwrap_or_default();
    assert!(err.contains("index.lock"), "{v}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("git add -- src/app.py"), "{stderr}");
    // The fix is written and the packet is gone; git still sees the
    // conflict until the file is staged.
    assert_eq!(
        r.read("src/app.py"),
        "def assist():\n    return 1\n\n\ndef main():\n    return assist() * 2 + 1\n"
    );
    assert!(!r.0.join(PACKET).exists(), "the packet is gone");
    let status = r.git(&["status", "--porcelain", "--", "src/app.py"]);
    assert_eq!(String::from_utf8_lossy(&status.stdout), "UU src/app.py\n");
}

#[test]
fn dry_run_with_several_ids_checks_each_fix_on_top_of_the_earlier_ones() {
    // Bead yonk-f2tl: c2 is checked on the file with c1 fixed, so it is the
    // last fix and the file comes out clean, as in a real run.
    let r = two_conflicts("dry-many");
    let before = r.read("src/app.py");
    let packet = r.read(PACKET);
    let out = r.yonk(&[
        "--dry-run",
        "resolve",
        "src/app.py",
        "c1=ours",
        "c2=def b(): return 30",
    ]);
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v[0]["status"], "would-resolve");
    assert_eq!(v[0]["clean"], false);
    assert_eq!(v[0]["remaining"], serde_json::json!(["b"]));
    assert_eq!(v[1]["status"], "would-resolve");
    assert_eq!(v[1]["clean"], true, "{v}");
    assert_eq!(v[1]["remaining"], serde_json::json!([]));
    assert_eq!(v[1]["staged"], false);
    assert_eq!(r.read("src/app.py"), before, "nothing written");
    assert_eq!(r.read(PACKET), packet, "the packet is untouched");
}

#[test]
fn dry_run_refuses_fixes_that_only_clash_together_like_a_real_run() {
    // Each fix adds a `c`: alone, either is fine; together, `c` is defined
    // twice. The dry run must refuse c2 just as the real run does.
    let r = two_conflicts("dry-clash");
    let before = r.read("src/app.py");
    let packet = r.read(PACKET);
    let fixes = [
        "c1=def a():\n    return 3\n\n\ndef c():\n    return 1\n",
        "c2=def b():\n    return 30\n\n\ndef c():\n    return 2\n",
    ];
    let mut dry = vec!["--dry-run", "resolve", "src/app.py"];
    dry.extend(fixes);
    let out = r.yonk(&dry);
    assert_eq!(
        out.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let v = json(&out);
    assert_eq!(v[0]["status"], "would-resolve");
    assert_eq!(v[1]["status"], "refused");
    assert_eq!(v[1]["reasons"][0]["kind"], "duplicate-definition", "{v}");
    assert_eq!(r.read("src/app.py"), before, "nothing written");
    assert_eq!(r.read(PACKET), packet, "the packet is untouched");

    // The real run agrees.
    let mut real = vec!["resolve", "src/app.py"];
    real.extend(fixes);
    let out = r.yonk(&real);
    assert_eq!(out.status.code(), Some(2));
    let w = json(&out);
    assert_eq!(w[0]["status"], "resolved");
    assert_eq!(w[1]["status"], "refused");
    assert_eq!(w[1]["reasons"], v[1]["reasons"]);
}

/// A member in conflict is named by its key or as the source spells it.
#[test]
fn a_quoted_member_is_resolved_in_any_spelling() {
    let r = Repo::conflicted("quoted");
    r.git(&["merge", "--abort"]);
    r.write(".gitattributes", "*.ts merge=yonk\n");
    let base = "class C {\n  'k'() {\n    return 0;\n  }\n}\n";
    r.write("a.ts", base);
    r.git(&["add", "."]);
    r.git(&["commit", "-qm", "ts"]);
    r.git(&["checkout", "-qb", "side"]);
    r.write("a.ts", &base.replace('0', "1"));
    r.git(&["commit", "-qam", "one"]);
    r.git(&["checkout", "-q", "main"]);
    r.write("a.ts", &base.replace('0', "2"));
    r.git(&["commit", "-qam", "two"]);
    for name in ["C.k", "C.'k'", "C[\"k\"]"] {
        assert!(!r.git(&["merge", "-q", "side"]).status.success());
        let other = r.yonk(&["resolve", "a.ts::C.'j'", "--take", "theirs"]);
        assert!(!other.status.success());
        let out = r.yonk(&["resolve", &format!("a.ts::{name}"), "--take", "theirs"]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{name}: {err}");
        assert_eq!(r.read("a.ts"), base.replace('0', "1"), "{name}");
        r.git(&["reset", "-q", "--hard"]);
    }
}

/// The key of a TypeScript type's member writes the dots of its name `%2E`.
/// The texts of `yonk conflicts` show the dots, and both JSON documents give
/// the shown name as `display` beside the key; any other name has none.
#[test]
fn a_dotted_member_is_shown_with_its_dots() {
    let r = Repo::conflicted("dotted");
    r.git(&["merge", "--abort"]);
    r.write(".gitattributes", "*.ts merge=yonk\n");
    let base = "interface D {\n  'x.y': number;\n  b: string;\n  z: number;\n}\n";
    let commit = |to: &str| {
        r.write("a.ts", &base.replace("number", to));
        r.git(&["add", "."]);
        r.git(&["commit", "-qm", to]);
    };
    commit("number");
    r.git(&["checkout", "-qb", "side"]);
    commit("number | null");
    r.git(&["checkout", "-q", "main"]);
    commit("number | string");
    assert!(!r.git(&["merge", "-q", "side"]).status.success());

    let text = r.yonk(&["conflicts", "a.ts"]);
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.contains("both-edited D.x.y: both sides edited `D.x.y`;"), "{text}");
    assert!(!text.contains("D.x%2Ey"), "{text}");

    let doc = json(&r.yonk(&["conflicts", "--json"]));
    let p = &doc["packets"][0];
    let of = |list: &serde_json::Value, key: &str| -> Vec<(String, Option<String>)> {
        let text = |v: &serde_json::Value| v.as_str().map(str::to_owned);
        list.as_array()
            .unwrap()
            .iter()
            .map(|e| (text(&e[key]).unwrap(), text(&e["display"])))
            .collect()
    };
    let dotted = ("D.x%2Ey".to_owned(), Some("D.x.y".to_owned()));
    let plain = ("D.z".to_owned(), None);
    assert_eq!(of(&p["entities"], "name"), [dotted.clone(), plain.clone()]);
    assert_eq!(of(&p["conflicts"], "entity"), [dotted.clone(), plain]);
    let findings = &p["conflicts"][0]["findings"];
    assert_eq!(of(findings, "symbol"), [dotted]);
    let message = findings[0]["message"].as_str().unwrap();
    assert!(message.starts_with("both sides edited `D.x.y`;"), "{message}");
    assert!(!r.read(".git/yonk/conflicts/a.ts.json").contains("\"display\""));

    let done = json(&r.yonk(&["resolve", "a.ts::D.x.y", "--take", "ours"]));
    assert_eq!(done["status"], "resolved", "{done}");
    assert_eq!((&done["entity"], &done["display"]), (&"D.x%2Ey".into(), &"D.x.y".into()));
    let done = json(&r.yonk(&["resolve", "a.ts::D.z", "--take", "ours"]));
    assert_eq!(done["status"], "resolved", "{done}");
    assert!(done.get("display").is_none(), "{done}");
}
