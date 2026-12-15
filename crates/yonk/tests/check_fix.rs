//! `yonk check --fix`: replay recorded refactors (`Yonk-Refactor:`
//! trailers) onto callers a rebase, cherry-pick or forge merge left broken.
//! Real temp git repos, the built binary, local git only.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const LIB: &str = "export function foo(n: number): number {\n  return n + 1;\n}\n";
const APP: &str = "import { foo } from './lib';\n\nexport function main() {\n  return foo(1);\n}\n";
/// A new caller of `foo`, in a file only the feature branch has.
const EXTRA: &str =
    "import { foo } from './lib';\n\nexport function extra() {\n  return foo(2);\n}\n";
/// A new caller the rename can't be replayed onto: a parameter shadows `foo`.
const SHADOWED: &str = "import { foo } from './lib';\n\nexport function extra() {\n  return foo(2);\n}\n\nfunction g(foo: number) {\n  return foo;\n}\n";

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

impl Repo {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("yonk-check-fix-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        r.write("src/lib.ts", LIB);
        r.write("src/app.ts", APP);
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "-m", "base"]);
        r
    }

    fn cmd(&self, program: &str, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        c.args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .env("YONK_AGENT", "0");
        c
    }

    fn git_out(&self, args: &[&str]) -> Output {
        self.cmd("git", args).output().expect("git is installed")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.git_out(args);
        assert!(out.status.success(), "git {args:?}: {}", text(&out.stderr));
        text(&out.stdout).trim().to_string()
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"), args)
            .output()
            .expect("yonk runs")
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.0.join(rel)).unwrap()
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// `feature` adds `extra` as src/extra.ts; `main` renames `foo` to `bar`
    /// with `yonk refactor --commit` (recording the trailer). Ends on
    /// `feature`.
    fn diverge(&self, extra: &str) {
        self.git(&["checkout", "-q", "-b", "feature"]);
        self.write("src/extra.ts", extra);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "a new caller of foo"]);
        self.git(&["checkout", "-q", "main"]);
        let out = self.yonk(&["refactor", "rename", "src/lib.ts::foo", "bar", "--commit"]);
        assert!(out.status.success(), "refactor: {}", text(&out.stderr));
        self.git(&["checkout", "-q", "feature"]);
    }
}

fn code(o: &Output) -> Option<i32> {
    o.status.code()
}

/// Acceptance: a branch with a new caller rebased onto a recorded rename.
/// `yonk check` flags it; `--fix --dry-run` changes nothing; `--fix`
/// rewrites the caller and the check is clean.
#[test]
fn rebase_onto_a_recorded_rename_is_fixed() {
    let r = Repo::new("rebase");
    r.diverge(EXTRA);
    r.git(&["rebase", "-q", "main"]);
    assert_eq!(
        r.read("src/extra.ts"),
        EXTRA,
        "the rebase leaves the caller stale"
    );

    let out = r.yonk(&["check", "--onto", "main"]);
    assert_eq!(code(&out), Some(2), "{}", text(&out.stdout));
    assert!(
        text(&out.stdout).contains("src/extra.ts"),
        "{}",
        text(&out.stdout)
    );

    let status_before = r.git(&["status", "--porcelain"]);
    let out = r.yonk(&["check", "--fix", "--dry-run", "--onto", "main"]);
    assert_eq!(code(&out), Some(2), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("would rewrite src/extra.ts (rename src/lib.ts::foo -> bar)"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(r.read("src/extra.ts"), EXTRA, "--dry-run changes nothing");
    assert_eq!(r.git(&["status", "--porcelain"]), status_before);

    // `--from` defaults to ORIG_HEAD, which the rebase set.
    let out = r.yonk(&["check", "--fix", "--onto", "main"]);
    assert_eq!(
        code(&out),
        Some(0),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert!(
        text(&out.stderr).contains("rewrote src/extra.ts"),
        "{}",
        text(&out.stderr)
    );
    assert!(text(&out.stdout).contains("clear"), "{}", text(&out.stdout));
    assert_eq!(r.read("src/extra.ts"), EXTRA.replace("foo", "bar"));
    // Only the broken caller changed; no stray temporary files.
    assert_eq!(r.git(&["status", "--porcelain"]), "M src/extra.ts");
    assert_eq!(code(&r.yonk(&["check", "--onto", "main"])), Some(0));
}

/// Acceptance: a refused replay never edits the file; the break stays
/// reported.
#[test]
fn refused_replay_leaves_the_file_alone() {
    let r = Repo::new("refused");
    r.diverge(SHADOWED);
    r.git(&["rebase", "-q", "main"]);
    let out = r.yonk(&["check", "--fix", "--onto", "main"]);
    assert_eq!(code(&out), Some(2), "{}", text(&out.stderr));
    let err = text(&out.stderr);
    assert!(err.contains("left src/extra.ts as is"), "{err}");
    assert_eq!(r.read("src/extra.ts"), SHADOWED);
    assert_eq!(r.git(&["status", "--porcelain"]), "");
}

/// A forge-style merge commit (no merge driver, so no replay) at HEAD:
/// `--fix` with no other argument repairs it in the working tree.
#[test]
fn merge_commit_at_head_is_fixed() {
    let r = Repo::new("merge");
    r.diverge(EXTRA);
    r.git(&["checkout", "-q", "main"]);
    r.git(&["merge", "-q", "--no-edit", "feature"]);
    assert_eq!(code(&r.yonk(&["check"])), Some(2));
    let out = r.yonk(&["check", "--fix"]);
    assert_eq!(code(&out), Some(0), "{}", text(&out.stderr));
    assert_eq!(r.read("src/extra.ts"), EXTRA.replace("foo", "bar"));
    // An older merge commit can't be repaired in the working tree.
    let out = r.yonk(&["check", "--fix", "HEAD~1"]);
    assert_eq!(code(&out), Some(1), "{}", text(&out.stderr));
}

/// A cherry-pick of the new caller onto the renamed main.
#[test]
fn cherry_pick_is_fixed() {
    let r = Repo::new("pick");
    r.diverge(EXTRA);
    let picked = r.git(&["rev-parse", "HEAD"]);
    r.git(&["checkout", "-q", "main"]);
    r.git(&["cherry-pick", &picked]);
    let out = r.yonk(&["check", "--fix", "--onto", "HEAD~1", "--from", &picked]);
    assert_eq!(code(&out), Some(0), "{}", text(&out.stderr));
    assert_eq!(r.read("src/extra.ts"), EXTRA.replace("foo", "bar"));
}

/// The post-rewrite hook suggests `--fix` when a recorded refactor matches
/// the break it reports.
#[test]
fn post_rewrite_hook_suggests_the_fix() {
    let r = Repo::new("hook");
    r.diverge(EXTRA);
    let old = r.git(&["rev-parse", "HEAD"]);
    r.git(&["rebase", "-q", "main"]);
    let new = r.git(&["rev-parse", "HEAD"]);
    let mut child = r
        .cmd(
            env!("CARGO_BIN_EXE_yonk"),
            &["check", "--hook", "post-rewrite"],
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{old} {new}").unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(code(&out), Some(0));
    let err = text(&out.stderr);
    assert!(err.contains("rebased commit"), "{err}");
    let onto = r.git(&["rev-parse", "--short", "HEAD~1"]);
    assert!(
        err.contains(&format!("yonk check --fix --onto {onto} --from ")),
        "{err}"
    );
    // Following the suggestion fixes it.
    let line = err
        .lines()
        .find(|l| l.contains("--fix --onto"))
        .unwrap()
        .to_string();
    let from = line
        .split("--from ")
        .nth(1)
        .and_then(|s| s.split('`').next())
        .unwrap()
        .trim()
        .to_string();
    let out = r.yonk(&["check", "--fix", "--onto", &onto, "--from", &from]);
    assert_eq!(code(&out), Some(0), "{}", text(&out.stderr));
    assert!(r.path().join("src/extra.ts").exists());
    assert_eq!(r.read("src/extra.ts"), EXTRA.replace("foo", "bar"));
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}{}", text(&o.stdout), text(&o.stderr)))
}

/// `--fix --json` lists what `--fix` rewrote, would rewrite (`--dry-run`)
/// or left as is, in a `fixes` array (bead yonk-tzkb); plain `--json` has
/// no `fixes`.
#[test]
fn fix_json_lists_the_rewrites() {
    let r = Repo::new("json");
    r.diverge(EXTRA);
    r.git(&["rebase", "-q", "main"]);

    let v = json(&r.yonk(&["check", "--json", "--onto", "main"]));
    assert!(v.get("fixes").is_none(), "{v}");

    let out = r.yonk(&["--dry-run", "check", "--fix", "--json", "--onto", "main"]);
    assert_eq!(code(&out), Some(2), "{}", text(&out.stderr));
    let v = json(&out);
    assert_eq!(
        v["fixes"],
        serde_json::json!([{
            "path": "src/extra.ts",
            "status": "would-rewrite",
            "ops": ["rename src/lib.ts::foo -> bar"],
            "reason": null,
        }]),
        "{v}"
    );
    assert_eq!(v["clear"], false, "nothing was written: {v}");
    assert_eq!(r.read("src/extra.ts"), EXTRA);

    let out = r.yonk(&["check", "--fix", "--json", "--onto", "main"]);
    assert_eq!(code(&out), Some(0), "{}", text(&out.stderr));
    let v = json(&out);
    assert_eq!(v["fixes"][0]["path"], "src/extra.ts", "{v}");
    assert_eq!(v["fixes"][0]["status"], "rewritten", "{v}");
    assert_eq!(v["fixes"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["clear"], true, "{v}");

    // Nothing left to fix: an empty array.
    let v = json(&r.yonk(&["check", "--fix", "--json", "--onto", "main"]));
    assert_eq!(v["fixes"], serde_json::json!([]), "{v}");
}

#[test]
fn fix_json_lists_refused_files() {
    let r = Repo::new("json-refused");
    r.diverge(SHADOWED);
    r.git(&["rebase", "-q", "main"]);
    let out = r.yonk(&["check", "--fix", "--json", "--onto", "main"]);
    assert_eq!(code(&out), Some(2), "{}", text(&out.stderr));
    let v = json(&out);
    let fixes = v["fixes"].as_array().expect("fixes array");
    assert_eq!(fixes.len(), 1, "{v}");
    assert_eq!(fixes[0]["path"], "src/extra.ts");
    assert_eq!(fixes[0]["status"], "refused");
    assert_eq!(fixes[0]["ops"], serde_json::json!([]));
    assert!(
        fixes[0]["reason"].as_str().is_some_and(|r| !r.is_empty()),
        "{v}"
    );
    assert_eq!(r.read("src/extra.ts"), SHADOWED);
}
