#[path = "../src/test_support.rs"]
mod test_support;

use std::{fs, process::Command};
use test_support::{manifest_dir, TempDir};

fn available() -> bool {
    ["bash", "git"]
        .iter()
        .all(|tool| Command::new(tool).arg("--version").output().is_ok())
}

fn run(body: &str) {
    if !available() {
        return;
    }
    let dir = TempDir::new("agent-docs");
    let root = manifest_dir().join("../..");
    fs::create_dir_all(dir.path().join("scripts/githooks")).unwrap();
    for file in [
        "scripts/agent-docs.sh",
        "scripts/githooks/post-merge",
        "scripts/githooks/post-rewrite",
    ] {
        fs::copy(root.join(file), dir.path().join(file)).unwrap();
    }
    let setup = r#"
set -euxo pipefail
git init -b main
git config user.name test
git config user.email test@example.org
git config core.hooksPath scripts/githooks
echo 'llms.txt merge=union' > .gitattributes
printf 'header\nold\nend\n' > llms.txt
git add .
git commit -m base
base=$(git rev-parse HEAD)
export YONK_AGENT_DOCS_REGEN='cp llms.txt marker && echo regenerated > llms.txt'
docs() { bash scripts/agent-docs.sh "$@"; }
"#;
    let out = Command::new("bash")
        .arg("-c")
        .arg(format!("{setup}\n{body}"))
        .current_dir(dir.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn commits_only_regenerated_files() {
    run(r#"
echo mine > other
git add other
docs --commit
test "$(git rev-parse HEAD^)" = "$base"
test "$(git log -1 --format=%s)" = 'docs: regenerate agent docs after merge'
test "$(git diff --name-only HEAD^ HEAD)" = llms.txt
test "$(git diff --cached --name-only)" = other
docs --commit
test "$(git rev-parse HEAD^)" = "$base"
"#);
}

#[test]
fn protects_local_edits_and_propagates_failure() {
    run(r#"
echo mine > llms.txt
status=0
docs --commit || status=$?
test "$status" = 1
test ! -e marker
test "$(cat llms.txt)" = mine
git add llms.txt
git restore --source=HEAD llms.txt
if docs --commit; then exit 1; fi
test ! -e marker
git restore --staged llms.txt
if YONK_AGENT_DOCS_REGEN='echo partial > llms.txt; exit 7' docs --commit; then exit 1; fi
test "$(git rev-parse HEAD)" = "$base"
git diff --cached --quiet
docs | grep -Fx llms.txt
test "$(cat llms.txt)" = regenerated
test "$(git rev-parse HEAD)" = "$base"
"#);
}

#[test]
fn union_merge_repairs_resurrected_row() {
    run(r#"
git checkout -b topic
printf 'header\nold\nnew\nend\n' > llms.txt
git commit -am addition
git checkout main
printf 'header\nend\n' > llms.txt
git commit -am removal
git merge --no-edit topic
grep -Fx old marker
grep -Fx new marker
git show HEAD:llms.txt | grep -Fx regenerated
git diff --quiet HEAD
rm marker
git checkout -b unrelated
git commit --allow-empty -m unrelated
git checkout main
git merge unrelated
test ! -e marker
"#);
}

#[test]
fn rebase_checks_union_paths_only() {
    run(r#"
git checkout -b topic
echo work > work
git add work
git commit -m work
git checkout main
git commit --allow-empty -m unrelated
git checkout topic
git rebase main
test ! -e marker
git checkout main
echo new >> llms.txt
git commit -am addition
git checkout topic
git rebase main
grep -Fx new marker
git show HEAD:llms.txt | grep -Fx regenerated
git diff --quiet HEAD
"#);
}

#[test]
fn hooks_skip_missing_base_and_amend_and_report_failures() {
    run(r#"
scripts/githooks/post-merge
test ! -e marker
git update-ref ORIG_HEAD HEAD
echo new >> llms.txt
git commit -am addition
scripts/githooks/post-rewrite amend
test ! -e marker
YONK_AGENT_DOCS_REGEN=false scripts/githooks/post-merge 2>err
grep -F 'UPDATE_AGENT_DOCS=1 cargo test -p yonk --bin yonk agent_docs' err
"#);
}

#[test]
fn union_paths_match_generated() {
    if !available() {
        return;
    }
    let out = Command::new("bash")
        .arg(manifest_dir().join("../../scripts/agent-docs.sh"))
        .arg("--list-paths")
        .output()
        .unwrap();
    assert!(out.status.success());
    let src = fs::read_to_string(manifest_dir().join("src/init.rs")).unwrap();
    let entries = src
        .split_once("const GENERATED:")
        .unwrap()
        .1
        .split_once("];")
        .unwrap()
        .0;
    let mut expected: Vec<_> = entries
        .split_once("= &[")
        .unwrap()
        .1
        .split("),")
        .filter_map(|entry| entry.split('"').nth(1))
        .collect();
    let paths = String::from_utf8(out.stdout).unwrap();
    let mut actual: Vec<_> = paths.lines().collect();
    actual.sort();
    expected.sort();
    assert_eq!(actual, expected);
}
