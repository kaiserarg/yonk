//! C# as people get it: `yonk setup` sends `*.cs` to Yonk, a real `git merge`
//! then merges C# by member, and every package we ship links the C# grammar.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::Path;
use std::process::{Command, Output};

use test_support::TempDir;

const BASE: &str = "namespace Shop;

public class Cart
{
    public int Count() => 1;
}
";

/// `BASE` with `member` after `Count`.
fn with(member: &str) -> String {
    BASE.replace("=> 1;\n", &format!("=> 1;\n\n    {member}\n"))
}

fn run(dir: &Path, program: &str, args: &[&str]) -> Output {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir).args(args);
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ] {
        cmd.env_remove(name);
    }
    // `yonk setup` wants a `yonk` that git will find later.
    let bin = Path::new(env!("CARGO_BIN_EXE_yonk")).parent().unwrap();
    let old = std::env::var_os("PATH").unwrap_or_default();
    let dirs = std::iter::once(bin.to_owned()).chain(std::env::split_paths(&old));
    cmd.env("PATH", std::env::join_paths(dirs).unwrap())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join(".config"))
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global-config"))
        .env("GIT_AUTHOR_NAME", "yonk-test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "yonk-test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .env("YONK_STATS", "0")
        .output()
        .unwrap_or_else(|e| panic!("run {program}: {e}"))
}

fn ok(dir: &Path, program: &str, args: &[&str]) {
    let out = run(dir, program, args);
    assert!(out.status.success(), "{program} {args:?}: {out:?}");
}

/// Merge `theirs` into `ours`, both made from `BASE`: whether git calls it
/// clean, and the file it leaves.
fn merge(name: &str, setup: bool, ours: &str, theirs: &str) -> (bool, String) {
    let tmp = TempDir::new(name);
    let dir = tmp.path();
    let file = dir.join("Cart.cs");
    let commit = |text: &str, message: &str| {
        std::fs::write(&file, text).unwrap();
        ok(dir, "git", &["add", "Cart.cs"]);
        ok(dir, "git", &["commit", "-q", "-m", message]);
    };
    ok(dir, "git", &["init", "-q", "-b", "main"]);
    ok(dir, "git", &["config", "core.autocrlf", "false"]);
    if setup {
        ok(dir, env!("CARGO_BIN_EXE_yonk"), &["setup"]);
        let attributes = std::fs::read_to_string(dir.join(".gitattributes")).unwrap();
        assert!(
            attributes.lines().any(|l| l == "*.cs merge=yonk"),
            "{attributes}"
        );
    }
    commit(BASE, "base");
    ok(dir, "git", &["checkout", "-q", "-b", "feature"]);
    commit(theirs, "theirs");
    ok(dir, "git", &["checkout", "-q", "main"]);
    commit(ours, "ours");
    let out = run(dir, "git", &["merge", "--no-edit", "feature"]);
    (out.status.success(), std::fs::read_to_string(&file).unwrap())
}

#[test]
fn git_merges_csharp_by_member_after_setup() {
    let (total, clear) = ("public int Total() => 2;", "public void Clear() { }");
    let (ours, theirs) = (with(total), with(clear));
    let (clean, text) = merge("csharp-git", false, &ours, &theirs);
    assert!(!clean && text.contains("<<<<<<<"), "git alone: {text}");

    let (clean, text) = merge("csharp-yonk", true, &ours, &theirs);
    assert!(clean, "{text}");
    assert_eq!(text, with(&format!("{total}\n\n    {clear}")));
}

#[test]
fn two_edits_of_one_csharp_member_still_conflict() {
    let (ours, theirs) = (BASE.replace("=> 1", "=> 2"), BASE.replace("=> 1", "=> 3"));
    let (clean, text) = merge("csharp-conflict", true, &ours, &theirs);
    assert!(!clean, "{text}");
    for part in ["<<<<<<<", "=> 2", "=> 3", ">>>>>>>"] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

/// The command, the npm and Python libraries and the playground.
#[test]
fn every_package_links_the_csharp_grammar() {
    let root = test_support::manifest_dir().join("../..");
    for package in ["yonk", "yonk-node", "yonk-py", "yonk-wasm"] {
        let out = Command::new("cargo")
            .current_dir(&root)
            .args(["tree", "--locked", "-p", package, "-e", "normal"])
            .args(["--prefix", "none", "--format", "{p}"])
            .output()
            .expect("cargo runs");
        assert!(out.status.success(), "{package}: {out:?}");
        let tree = String::from_utf8(out.stdout).unwrap();
        assert!(
            tree.lines().any(|l| l.starts_with("tree-sitter-c-sharp ")),
            "{package} has no C# grammar:\n{tree}"
        );
    }
}
