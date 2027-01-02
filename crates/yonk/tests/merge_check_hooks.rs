//! The merge check hooks `yonk setup` installs (bead yonk-slg.16), end to end
//! through real `git merge` runs with the built binary on `PATH`. Local git
//! only, no network.
//!
//! - prometheus f6beddd492fd (`tests/fixtures/go_crossfile_dropped_field`):
//!   a field one side drops while the other side's new test reads it. Each
//!   file merges cleanly, the build breaks; the hook stops the merge commit.
//! - express c319fe260ade (`tests/fixtures/js_rename_vs_new_calls`): a rename
//!   against new calls to the old name in the same file conflicts.
//! - yonk-0rbx (`yonk bench`): a rename in `lib.js` against a new caller of
//!   the old name in `app.js`. The driver merges `app.js` cleanly; the hook
//!   stops the merge commit.

#[path = "../src/test_support.rs"]
mod test_support;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

/// A temp git repo with an isolated config, removed on drop.
struct Repo {
    root: PathBuf,
    dir: PathBuf,
    path_env: OsString,
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fixture(rel: &str) -> String {
    let p = test_support::manifest_dir()
        .join("../../tests/fixtures")
        .join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

impl Repo {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("yonk-hooks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(root.join("gitconfig"), "").unwrap();
        // The hooks and the merge driver run `yonk` from PATH: the built binary.
        let bin = Path::new(env!("CARGO_BIN_EXE_yonk")).parent().unwrap();
        let mut paths = vec![bin.to_path_buf()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let r = Repo {
            root,
            dir,
            path_env: std::env::join_paths(paths).unwrap(),
        };
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("PATH", &self.path_env)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.root.join("gitconfig"))
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com");
        c
    }

    fn git_out(&self, args: &[&str]) -> Output {
        self.cmd("git")
            .args(args)
            .output()
            .expect("git is installed")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.git_out(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}{}",
            text(&out.stdout),
            text(&out.stderr)
        );
        text(&out.stdout).trim().to_string()
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .output()
            .expect("run yonk")
    }

    fn setup(&self) -> String {
        let out = self.yonk(&["setup"]);
        assert!(out.status.success(), "{}", text(&out.stderr));
        text(&out.stdout)
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir.join(rel)).unwrap()
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--no-verify", "-m", msg]);
    }

    fn merging(&self) -> bool {
        self.git_out(&["rev-parse", "-q", "--verify", "MERGE_HEAD"])
            .status
            .success()
    }
}

const TEST_GO: &str = "cmd/prometheus/features_test.go";
const MAIN_GO: &str = "cmd/prometheus/main.go";
const PARSE_GO: &str = "promql/parser/parse.go";

/// One version of the prometheus case: the test file from the case itself,
/// its companions from `crossfile/<v>`.
fn prometheus(r: &Repo, test: &str, companions: &str) {
    let case = "go_crossfile_dropped_field";
    r.write(TEST_GO, &fixture(&format!("{case}/{test}.go")));
    for p in [MAIN_GO, PARSE_GO] {
        r.write(p, &fixture(&format!("{case}/crossfile/{companions}/{p}")));
    }
}

#[test]
fn prometheus_dropped_field_blocks_the_merge_commit() {
    let r = Repo::new("prometheus");
    r.setup();
    // The shape the merge leaves behind, as a merge git completes on its own:
    // theirs drops `EnableUnquotedUTF8Names` (parse.go and its use in main.go,
    // as the prometheus resolution did), ours adds a test that reads it.
    prometheus(&r, "base", "ours");
    r.commit("base: the field exists");
    r.git(&["checkout", "-q", "-b", "theirs"]);
    prometheus(&r, "theirs", "theirs");
    r.commit("theirs: drop the field");
    r.git(&["checkout", "-q", "main"]);
    prometheus(&r, "ours", "ours");
    r.commit("ours: test the field");
    let before = r.git(&["rev-parse", "HEAD"]);

    let out = r.git_out(&["merge", "--no-edit", "theirs"]);
    let err = text(&out.stderr);
    assert!(!out.status.success(), "merge committed: {err}");
    assert_eq!(r.git(&["rev-parse", "HEAD"]), before, "no merge commit");
    assert!(err.contains("merge commit stopped"), "{err}");
    assert!(err.contains(TEST_GO), "names the file: {err}");
    assert!(
        err.contains("`EnableUnquotedUTF8Names`"),
        "names the symbol: {err}"
    );
    assert!(err.contains("git commit"), "gives the next step: {err}");
    // The merged result stays for the agent to fix.
    assert!(r.merging());
    let merged = r.read(TEST_GO);
    assert!(merged.contains("UnquotedUTF8Names(t *testing.T)"));
    assert!(merged.contains("OTLPDeltaToCumulativeDeprecated"));
    assert!(!r.read(PARSE_GO).contains("EnableUnquotedUTF8Names"));

    // Fix it (keep the field) and finish the merge: the check passes.
    r.write(
        PARSE_GO,
        &fixture("go_crossfile_dropped_field/crossfile/ours/promql/parser/parse.go"),
    );
    r.git(&["add", "-A"]);
    let out = r.git_out(&["commit", "--no-edit"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(!text(&out.stderr).contains("yonk"), "{}", text(&out.stderr));
    assert!(!r.merging());
    let parents = r.git(&["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split(' ').count(), 3, "HEAD is the merge commit");
}

#[test]
fn prometheus_conflict_resolution_that_drops_the_field_is_blocked() {
    // The real history: main.go conflicts, and the resolution takes theirs
    // for main.go and parse.go. `git commit` concludes the merge (the
    // pre-commit hook; pre-merge-commit only runs for clean merges).
    let r = Repo::new("prometheus-resolve");
    r.setup();
    prometheus(&r, "base", "base");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "theirs"]);
    prometheus(&r, "theirs", "theirs");
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    prometheus(&r, "ours", "ours");
    r.commit("ours");

    let out = r.git_out(&["merge", "--no-edit", "theirs"]);
    assert!(!out.status.success(), "main.go conflicts");
    assert!(r.read(MAIN_GO).contains("<<<<<<<"));
    // The test file's new code calls `setFeatureListOptions`, which conflicts
    // in main.go: git's conflict is kept (bead yonk-slg.60).
    assert!(r.read(TEST_GO).contains("<<<<<<<"), "test file conflicts");
    // Resolve the test file by keeping both tests (the entity merge's
    // result), so the field the resolution below drops is still read.
    r.write(TEST_GO, &fixture("go_crossfile_dropped_field/expected.go"));
    for p in [MAIN_GO, PARSE_GO] {
        r.write(
            p,
            &fixture(&format!("go_crossfile_dropped_field/crossfile/merged/{p}")),
        );
    }
    r.git(&["add", "-A"]);
    let out = r.git_out(&["commit", "--no-edit"]);
    let err = text(&out.stderr);
    assert!(!out.status.success(), "resolution committed: {err}");
    assert!(
        err.contains(TEST_GO) && err.contains("EnableUnquotedUTF8Names"),
        "{err}"
    );
    // The cross-file link (bead yonk-slg.61): the test's new code uses
    // `setFeatureListOptions`, which conflicted in main.go, whose
    // resolution dropped the field the test reads.
    assert!(
        err.contains("which conflicted in cmd/prometheus/main.go")
            && err.contains("the resolution of cmd/prometheus/main.go dropped"),
        "{err}"
    );
    assert!(r.merging(), "the merge is still in progress");

    // `--no-verify` is the documented way to commit anyway.
    r.git(&["commit", "-q", "--no-edit", "--no-verify"]);
    assert!(!r.merging());
}

/// The real prometheus f6beddd492fd shape (bead yonk-slg.60): both sides
/// append a test to features_test.go (git conflicts it, the entity merge
/// would not), and main.go conflicts inside `setFeatureListOptions`, which
/// the new tests call. git merges main.go first (it merges paths in reverse
/// order), so the test file keeps git's conflict.
#[test]
fn prometheus_test_file_using_a_conflicted_function_keeps_gits_conflict() {
    let r = Repo::new("prometheus-crossfile");
    r.setup();
    prometheus(&r, "base", "base");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "theirs"]);
    prometheus(&r, "theirs", "theirs");
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    prometheus(&r, "ours", "ours");
    r.commit("ours");

    let out = r.git_out(&["merge", "--no-edit", "theirs"]);
    let err = text(&out.stderr);
    assert!(!out.status.success(), "{err}");
    let unmerged = r.git(&["diff", "--name-only", "--diff-filter=U"]);
    assert!(unmerged.lines().any(|l| l == TEST_GO), "{unmerged}\n{err}");
    assert!(unmerged.lines().any(|l| l == MAIN_GO), "{unmerged}");
    let merged = r.read(TEST_GO);
    assert!(
        merged.contains("<<<<<<<") && merged.contains(">>>>>>>"),
        "{merged}"
    );
    assert!(
        err.contains(&format!("{TEST_GO}: kept git's conflict"))
            && err.contains("setFeatureListOptions")
            && err.contains(MAIN_GO),
        "{err}"
    );
    // parse.go (only ours changed it) stays clean.
    assert!(!r.read(PARSE_GO).contains("<<<<<<<"));
    let stats = r.read(".git/yonk/stats.jsonl");
    assert_eq!(
        stats
            .matches(r#""strategy":"line:cross-file-conflict""#)
            .count(),
        1,
        "{stats}"
    );
    // `yonk conflicts` lists the test file next to main.go's conflict
    // (bead yonk-0hko).
    let linked = linked_to(&r, MAIN_GO);
    assert_eq!(
        linked,
        [(
            TEST_GO.to_string(),
            "flagConfig.setFeatureListOptions".to_string(),
            "conflict".to_string()
        )],
        "{err}"
    );
    assert!(linked_to(&r, TEST_GO).is_empty());
    let listing = text(&r.yonk(&["conflicts"]).stdout);
    assert!(
        listing.contains(&format!("linked: {TEST_GO} (kept git's conflict) uses `")),
        "{listing}"
    );
}

/// The `linked` entries of `path`'s packet in `yonk conflicts --json`:
/// `(linked path, entity, merged)`.
fn linked_to(r: &Repo, path: &str) -> Vec<(String, String, String)> {
    let out = r.yonk(&["conflicts", "--json"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let packet = doc["packets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"] == path)
        .unwrap_or_else(|| panic!("no packet for {path}: {doc}"));
    packet["linked"]
        .as_array()
        .unwrap_or_else(|| panic!("no linked field: {packet}"))
        .iter()
        .map(|l| {
            let s = |k: &str| l[k].as_str().unwrap().to_string();
            (s("path"), s("entity"), s("merged"))
        })
        .collect()
}

/// The control: the same merge, but the new tests call a function nothing
/// conflicts in. The entity merge's clean result stands (no added conflict).
#[test]
fn new_code_using_only_non_conflicted_entities_stays_clean() {
    let r = Repo::new("prometheus-crossfile-control");
    r.setup();
    let case = "go_crossfile_dropped_field";
    let other = |v: &str| {
        fixture(&format!("{case}/{v}.go")).replace("c.setFeatureListOptions(", "c.applyFeatures(")
    };
    let write = |v: &str| {
        r.write(TEST_GO, &other(v));
        for p in [MAIN_GO, PARSE_GO] {
            r.write(p, &fixture(&format!("{case}/crossfile/{v}/{p}")));
        }
    };
    write("base");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "theirs"]);
    write("theirs");
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    write("ours");
    r.commit("ours");

    let out = r.git_out(&["merge", "--no-edit", "theirs"]);
    let err = text(&out.stderr);
    assert!(!out.status.success(), "main.go still conflicts: {err}");
    let unmerged = r.git(&["diff", "--name-only", "--diff-filter=U"]);
    assert_eq!(unmerged.trim(), MAIN_GO, "{err}");
    let merged = r.read(TEST_GO);
    assert!(!merged.contains("<<<<<<<"), "{merged}");
    assert!(merged.contains("UnquotedUTF8Names(t *testing.T)"));
    assert!(merged.contains("OTLPDeltaToCumulativeDeprecated"));
    assert!(!err.contains("kept git's conflict"), "{err}");
    // Nothing links to main.go's conflict.
    assert!(linked_to(&r, MAIN_GO).is_empty());
}

/// `a.go` with `Parse`, whose body is `body`.
fn parse_go(body: &str) -> String {
    format!("package p\n\nfunc Parse(s string) int {{\n{body}\n}}\n")
}

/// On `main`, next to a branch `theirs`: both change `Parse` in `a.go`, which
/// conflicts, and both add a test that calls it to `b_test.go`, which doesn't.
fn parse_conflict_repo(name: &str) -> Repo {
    let r = Repo::new(name);
    r.setup();
    let test = |tests: &[&str]| {
        let mut t =
            "package p\n\nimport \"testing\"\n\nfunc TestBase(t *testing.T) {}\n".to_string();
        for name in tests {
            t.push_str(&format!(
                "\nfunc {name}(t *testing.T) {{\n\t_ = Parse(\"{name}\")\n}}\n"
            ));
        }
        t
    };
    r.write("a.go", &parse_go("\treturn 0"));
    r.write("b_test.go", &test(&[]));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "theirs"]);
    r.write("a.go", &parse_go("\treturn 2"));
    r.write("b_test.go", &test(&["TestTheirs"]));
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write("a.go", &parse_go("\treturn 1"));
    r.write("b_test.go", &test(&["TestOurs"]));
    r.commit("ours");
    r
}

/// git merges paths in reverse order, so a file can merge before the file
/// whose conflict it depends on: `a.go` (merged second) conflicts in
/// `Parse`, which `b_test.go` (merged first, cleanly by Yonk where git
/// conflicts) newly calls. Its result is final by then, so the link is
/// reported on stderr instead, and the merge still stops on the conflict.
#[test]
fn a_later_conflict_reports_an_earlier_clean_file_that_uses_it() {
    let r = parse_conflict_repo("crossfile-order");
    let out = r.git_out(&["merge", "--no-edit", "theirs"]);
    let err = text(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(r.read("a.go").contains("<<<<<<<"));
    assert!(
        err.contains(
            "b_test.go: merged cleanly, but its new code uses `Parse`, which conflicts in a.go"
        ),
        "{err}"
    );
    // The line merge that found git conflicts `b_test.go` is counted once
    // and reused by the stats record (bead yonk-e8v9).
    let stats = r.read(".git/yonk/stats.jsonl");
    assert!(
        stats.lines().any(|l| l.contains(r#""outcome":"clean""#)
            && l.contains(r#""strategy":"entity""#)
            && !l.contains(r#""line_conflicts":0"#)),
        "{stats}"
    );
    // The clean file is listed next to the conflict it depends on, in the
    // listing, the full packet and the JSON (bead yonk-0hko).
    assert_eq!(
        linked_to(&r, "a.go"),
        [(
            "b_test.go".to_string(),
            "Parse".to_string(),
            "clean".to_string()
        )]
    );
    let listing = text(&r.yonk(&["conflicts"]).stdout);
    assert!(
        listing.contains("linked: b_test.go (merged cleanly) uses `Parse`"),
        "{listing}"
    );
    let full = text(&r.yonk(&["conflicts", "a.go"]).stdout);
    assert!(
        full.contains("linked files") && full.contains("  b_test.go uses `Parse` (merged cleanly)"),
        "{full}"
    );
    // After the merge is aborted the record belongs to no merge in
    // progress: a new conflicted merge of other commits lists no stale link.
    r.git(&["merge", "--abort"]);
    r.git(&["checkout", "-q", "-b", "other", "main~1"]);
    r.write("a.go", &parse_go("\treturn 3"));
    r.commit("other");
    r.git(&["checkout", "-q", "main"]);
    let out = r.git_out(&["merge", "--no-edit", "other"]);
    assert!(!out.status.success(), "{}", text(&out.stderr));
    assert!(linked_to(&r, "a.go").is_empty());
}

/// `MERGE_HEAD` holds the id of an annotated tag, and the record of the merge
/// the commit it points to. The linked file is listed as for the branch.
#[test]
fn a_merge_of_an_annotated_tag_lists_the_linked_files() {
    let r = parse_conflict_repo("crossfile-tag");
    r.git(&["tag", "-a", "-m", "v1", "v1", "theirs"]);
    r.git(&["tag", "-a", "-m", "a tag of a tag", "v1-again", "v1"]);
    for tag in ["v1", "v1-again"] {
        let out = r.git_out(&["merge", "--no-edit", tag]);
        assert!(!out.status.success(), "{tag}: {}", text(&out.stderr));
        let linked = linked_to(&r, "a.go");
        let listing = text(&r.yonk(&["conflicts"]).stdout);
        assert_eq!(linked.len(), 1, "{tag}: {listing}");
        assert!(
            listing.contains("linked: b_test.go (merged cleanly) uses `Parse`"),
            "{tag}: {listing}"
        );
        r.git(&["merge", "--abort"]);
    }
    // The record of the last merge is not one of another tag's merge.
    let record = r.read(".git/yonk/merge-run");
    r.git(&["checkout", "-q", "-b", "other", "main~1"]);
    r.write("a.go", &parse_go("\treturn 3"));
    r.commit("other");
    r.git(&["tag", "-a", "-m", "v2", "v2", "other"]);
    r.git(&["checkout", "-q", "main"]);
    let out = r.git_out(&["merge", "--no-edit", "v2"]);
    assert!(!out.status.success(), "{}", text(&out.stderr));
    r.write(".git/yonk/merge-run", &record);
    assert!(linked_to(&r, "a.go").is_empty());
}

/// A re-run of the same merge after `git merge --abort` is another git
/// process: its first driver run claims the cross-file record (keyed on
/// `HEAD`, the merged commits and git's pid), so `yonk conflicts` lists no
/// link the aborted run found, even when the re-run records nothing itself
/// (bead yonk-jqn7). Here the re-run merges the Go files with git's text
/// driver (`.git/info/attributes`) and Yonk merges only `notes.md`.
#[test]
fn a_rerun_of_an_aborted_merge_lists_no_link_of_the_aborted_run() {
    let r = Repo::new("crossfile-rerun");
    r.setup();
    let lib = |body: &str| format!("package p\n\nfunc Parse(s string) int {{\n{body}\n}}\n");
    let test = |tests: &[&str]| {
        let mut t =
            "package p\n\nimport \"testing\"\n\nfunc TestBase(t *testing.T) {}\n".to_string();
        for name in tests {
            t.push_str(&format!(
                "\nfunc {name}(t *testing.T) {{\n\t_ = Parse(\"{name}\")\n}}\n"
            ));
        }
        t
    };
    let notes = |a: &str, b: &str| format!("{a}\nkeep\nkeep\nkeep\nkeep\n{b}\n");
    r.write("a.go", &lib("\treturn 0"));
    r.write("b_test.go", &test(&[]));
    r.write("notes.md", &notes("base", "base"));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "theirs"]);
    r.write("a.go", &lib("\treturn 2"));
    r.write("b_test.go", &test(&["TestTheirs"]));
    r.write("notes.md", &notes("base", "theirs"));
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write("a.go", &lib("\treturn 1"));
    r.write("b_test.go", &test(&["TestOurs"]));
    r.write("notes.md", &notes("ours", "base"));
    r.commit("ours");

    let out = r.git_out(&["merge", "--no-edit", "theirs"]);
    assert!(!out.status.success(), "{}", text(&out.stderr));
    assert_eq!(linked_to(&r, "a.go").len(), 1);
    r.git(&["merge", "--abort"]);

    // The same merge again, with Yonk driving only `notes.md`.
    r.write(".git/info/attributes", "*.go merge=text\n");
    let out = r.git_out(&["merge", "--no-edit", "theirs"]);
    assert!(!out.status.success(), "{}", text(&out.stderr));
    assert!(r.read("a.go").contains("<<<<<<<"));
    assert_eq!(r.read("notes.md"), notes("ours", "theirs"));
    assert!(linked_to(&r, "a.go").is_empty());
    let listing = text(&r.yonk(&["conflicts"]).stdout);
    assert!(!listing.contains("linked:"), "{listing}");
}

/// The code file of the rival-test merges: each side changes `clearCookie`.
fn clear_cookie(body: &str) -> String {
    format!(
        "'use strict'\n\nvar res = module.exports = {{}}\n\n\
         res.clearCookie = function clearCookie(name, options) {{\n  {body}\n}};\n"
    )
}

/// Write `files` (`[base, ours, theirs]` each), commit them on `main` and
/// `theirs`, and merge `theirs`: git's output.
fn merge_sides(r: &Repo, files: &[(&str, [String; 3])]) -> Output {
    let commit = |i: usize, msg: &str| {
        for (path, versions) in files {
            r.write(path, &versions[i]);
        }
        r.commit(msg);
    };
    commit(0, "base");
    r.git(&["checkout", "-q", "-b", "theirs"]);
    commit(2, "theirs");
    r.git(&["checkout", "-q", "main"]);
    commit(1, "ours");
    r.git_out(&["merge", "--no-edit", "theirs"])
}

/// `clear_cookie` in conflict: ours and theirs change the same line.
fn clashing_code() -> [String; 3] {
    ["return 0", "return expires(1)", "return ignored(2)"].map(clear_cookie)
}

/// The express test file of `js_describe_rival_case_adds_conflict`.
fn express_tests() -> [String; 3] {
    ["base", "ours", "theirs"]
        .map(|v| fixture(&format!("js_describe_rival_case_adds_conflict/{v}.js")))
}

/// The `rival_tests` field of `path`'s packet in `yonk conflicts --json`.
fn rivals_of(r: &Repo, path: &str) -> serde_json::Value {
    let out = r.yonk(&["conflicts", "--json"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let packet = doc["packets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"] == path)
        .unwrap_or_else(|| panic!("no packet for {path}: {doc}"));
    packet["rival_tests"].clone()
}

/// The pair `(ours, theirs)` of `test` is reported once by the merge
/// (`err`), and in each output of `yonk conflicts` for `code`.
fn assert_rivals(r: &Repo, err: &str, test: &str, code: &str, block: &str, pair: [&str; 2]) {
    let [ours, theirs] = pair;
    let message = format!(
        "{test}: ours adds test `{ours}` and theirs adds test `{theirs}` in `{block}`; \
         both use `res.clearCookie`, which conflicts in {code}: review them together"
    );
    assert_eq!(
        err.matches(&format!("yonk merge: {message}")).count(),
        1,
        "{err}"
    );
    for args in [&["conflicts"][..], &["conflicts", code]] {
        let out = text(&r.yonk(args).stdout);
        assert_eq!(
            out.matches(&format!("  rival tests: {message}\n")).count(),
            1,
            "{args:?}: {out}"
        );
    }
    assert_eq!(
        rivals_of(r, code),
        serde_json::json!([{
            "path": test,
            "block": block,
            "ours": ours,
            "theirs": theirs,
            "entity": "res.clearCookie",
        }])
    );
}

/// The express merge (bead yonk-s7emb): both sides add tests that expect
/// opposite behaviour of `clearCookie`, which conflicts in the code file.
/// git merges paths in reverse order, so `test/` merges before `lib/` and
/// `spec/` after `src/`: the pair is reported either way.
#[test]
fn rival_tests_of_a_conflicted_function_are_reported_in_either_order() {
    for (name, test, code) in [
        ("test-first", "test/res.clearCookie.js", "lib/response.js"),
        ("code-first", "spec/res.clearCookie.js", "src/response.js"),
    ] {
        let r = Repo::new(&format!("rivals-{name}"));
        r.setup();
        let out = merge_sides(&r, &[(test, express_tests()), (code, clashing_code())]);
        let err = text(&out.stderr);
        assert!(!out.status.success(), "{name}: {err}");
        assert!(r.read(code).contains("<<<<<<<"), "{name}");
        assert_rivals(
            &r,
            &err,
            test,
            code,
            ".clearCookie(name, options)",
            ["should set expires when passed", "should ignore maxAge"],
        );
    }
}

/// Titles that share no word give the title rule nothing, so the test file
/// merges cleanly with both tests; the code file merged after it still
/// reports the pair. A later merge lists nothing of the aborted one.
#[test]
fn rival_tests_in_a_clean_test_file_are_reported_and_forgotten_after_an_abort() {
    let r = Repo::new("rivals-clean");
    r.setup();
    let suite = |case: &str| {
        format!(
            "describe('cookies', () => {{\n  it('works', () => {{\n    noop()\n  }})\n{case}}})\n"
        )
    };
    let case = |title: &str, arg: &str| {
        suite(&format!(
            "\n  it('{title}', () => {{\n    check(res.clearCookie('{arg}'))\n  }})\n"
        ))
    };
    let (test, code) = ("test/cookies.js", "lib/response.js");
    let tests = [
        suite(""),
        case("honours expiry", "a"),
        case("drops lifetime", "b"),
    ];
    let out = merge_sides(&r, &[(test, tests), (code, clashing_code())]);
    let err = text(&out.stderr);
    assert!(!out.status.success(), "{err}");
    let unmerged = r.git(&["diff", "--name-only", "--diff-filter=U"]);
    assert_eq!(unmerged, code, "{err}");
    let merged = r.read(test);
    assert!(
        merged.contains("honours expiry") && merged.contains("drops lifetime"),
        "{merged}"
    );
    let titles = ["honours expiry", "drops lifetime"];
    assert_rivals(&r, &err, test, code, "cookies", titles);

    r.git(&["merge", "--abort"]);
    r.git(&["checkout", "-q", "-b", "other", "main~1"]);
    r.write(code, &clear_cookie("return other(3)"));
    r.commit("other");
    r.git(&["checkout", "-q", "main"]);
    let out = r.git_out(&["merge", "--no-edit", "other"]);
    let err = text(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(!err.contains("review them together"), "{err}");
    assert_eq!(rivals_of(&r, code), serde_json::json!([]));
}

/// The control: only one side changes the code, so it merges cleanly and
/// the tests have no conflict to be rivals over.
#[test]
fn tests_of_code_that_merges_cleanly_are_no_rivals() {
    let r = Repo::new("rivals-control");
    r.setup();
    let (test, code) = ("test/res.clearCookie.js", "lib/response.js");
    let [base, ours, _] = clashing_code();
    let out = merge_sides(
        &r,
        &[
            (test, express_tests()),
            (code, [base.clone(), ours.clone(), base]),
        ],
    );
    let err = text(&out.stderr);
    assert_eq!(r.read(code), ours, "{err}");
    assert!(!err.contains("review them together"), "{err}");
    let listing = text(&r.yonk(&["conflicts"]).stdout);
    assert!(!listing.contains("rival tests"), "{listing}");
}

/// `lib.go` whose sides move and change `Parse` next to duplicate `init`s:
/// the entity merge gives up and git's line merge conflicts inside `Parse`.
fn line_fallback_lib(version: &str) -> String {
    let parse = |ret: &str| format!("func Parse(s string) int {{\n\treturn {ret}\n}}\n");
    let other = "func Other() int {\n\treturn 5\n}\n";
    let body = match version {
        "base" => format!("{}\n{other}", parse("0")),
        "ours" => format!("{other}\n{}", parse("1")),
        _ => format!("{}\n{other}", parse("2")),
    };
    format!("package p\n\nfunc init() {{}}\n\n{body}\nfunc init() {{}}\n")
}

/// A Go test file where each side appends a test calling `Parse`: git
/// conflicts (both add at the end), the entity merge is clean.
fn parse_tests(tests: &[&str]) -> String {
    let mut t = "package p\n\nimport \"testing\"\n\nfunc TestBase(t *testing.T) {}\n".to_string();
    for name in tests {
        t.push_str(&format!(
            "\nfunc {name}(t *testing.T) {{\n\t_ = Parse(\"{name}\")\n}}\n"
        ));
    }
    t
}

/// Commit base, theirs (branch `theirs`) and ours (on `main`) of `lib` and
/// `test`, then run `git merge theirs`: its stderr.
fn merge_line_fallback(r: &Repo, lib: &str, test: &str) -> String {
    r.write(lib, &line_fallback_lib("base"));
    r.write(test, &parse_tests(&[]));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "theirs"]);
    r.write(lib, &line_fallback_lib("theirs"));
    r.write(test, &parse_tests(&["TestTheirs"]));
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write(lib, &line_fallback_lib("ours"));
    r.write(test, &parse_tests(&["TestOurs"]));
    r.commit("ours");
    let out = r.git_out(&["merge", "--no-edit", "theirs"]);
    let err = text(&out.stderr);
    assert!(!out.status.success(), "{lib} conflicts: {err}");
    assert!(r.read(lib).contains("<<<<<<<"), "{err}");
    // The library itself fell back because of ambiguity.
    let stats = r.read(".git/yonk/stats.jsonl");
    assert_eq!(
        stats
            .lines()
            .filter(|l| l.contains(r#""outcome":"conflict""#)
                && l.contains(r#""strategy":"line:ambiguous""#))
            .count(),
        1,
        "{stats}"
    );
    err
}

/// Bead yonk-h25e: a file that fell back to the line merge records the
/// entities its conflicts fall in, so a file merged after it (git merges
/// paths in reverse order: `z_lib.go` before `a_test.go`) whose new tests
/// call the conflicted `Parse` keeps git's conflict, as with an entity
/// merge's conflict.
#[test]
fn a_line_fallback_conflict_links_a_later_file_that_uses_it() {
    let r = Repo::new("crossfile-line-later");
    r.setup();
    let err = merge_line_fallback(&r, "z_lib.go", "a_test.go");
    let stats = r.read(".git/yonk/stats.jsonl");
    assert_eq!(
        stats
            .matches(r#""strategy":"line:cross-file-conflict""#)
            .count(),
        1,
        "{stats}"
    );
    assert!(
        err.contains("a_test.go: kept git's conflict: its new code uses `Parse`, which conflicts in z_lib.go"),
        "{err}"
    );
    assert!(r.read("a_test.go").contains("<<<<<<<"));
    let unmerged = r.git(&["diff", "--name-only", "--diff-filter=U"]);
    assert_eq!(
        unmerged.lines().collect::<Vec<_>>(),
        ["a_test.go", "z_lib.go"],
        "{err}"
    );
    assert_eq!(
        linked_to(&r, "z_lib.go"),
        [(
            "a_test.go".to_string(),
            "Parse".to_string(),
            "conflict".to_string()
        )]
    );
}

/// Bead yonk-h25e, the other order: `b_test.go` merges first (cleanly by
/// Yonk where git conflicts), then `a_lib.go` falls back to the line merge
/// and conflicts in `Parse`; the earlier clean file is reported and linked.
#[test]
fn a_line_fallback_conflict_reports_an_earlier_clean_file_that_uses_it() {
    let r = Repo::new("crossfile-line-earlier");
    r.setup();
    let err = merge_line_fallback(&r, "a_lib.go", "b_test.go");
    assert!(
        err.contains(
            "b_test.go: merged cleanly, but its new code uses `Parse`, which conflicts in a_lib.go"
        ),
        "{err}"
    );
    assert!(!r.read("b_test.go").contains("<<<<<<<"));
    assert_eq!(
        linked_to(&r, "a_lib.go"),
        [(
            "b_test.go".to_string(),
            "Parse".to_string(),
            "clean".to_string()
        )]
    );
}

/// express's `History.md` (bead yonk-d6fw): both sides add a changelog
/// line naming `mime`, which conflicts in `lib/utils.js` (merged first, as
/// git merges paths in reverse order). git conflicts the changelog (both
/// add at the top), Yonk merges it cleanly, and that clean merge stands:
/// prose naming an entity is not code that uses it.
#[test]
fn a_changelog_naming_a_conflicted_entity_is_not_linked() {
    let r = Repo::new("crossfile-changelog");
    r.setup();
    let lib =
        |body: &str| format!("function mime(type) {{\n{body}\n}}\n\nmodule.exports = mime;\n");
    let history = |entry: &str| {
        format!("{entry}4.17.0 / 2019-05-16\n===================\n\n  * deps: express\n")
    };
    r.write("lib/utils.js", &lib("  return type;"));
    r.write("History.md", &history(""));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "theirs"]);
    r.write("lib/utils.js", &lib("  return type.toLowerCase();"));
    r.write(
        "History.md",
        &history("unreleased\n==========\n\n  * fix mime casing in express\n\n"),
    );
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write("lib/utils.js", &lib("  return type.trim();"));
    r.write(
        "History.md",
        &history("unreleased\n==========\n\n  * trim mime in express\n\n"),
    );
    r.commit("ours");

    let out = r.git_out(&["merge", "--no-edit", "theirs"]);
    let err = text(&out.stderr);
    assert!(!out.status.success(), "lib/utils.js conflicts: {err}");
    assert!(r.read("lib/utils.js").contains("<<<<<<<"), "{err}");
    assert!(!err.contains("History.md: kept git's conflict"), "{err}");
    assert!(!err.contains("History.md: merged cleanly"), "{err}");
    let unmerged = r.git(&["diff", "--name-only", "--diff-filter=U"]);
    assert!(
        !unmerged.lines().any(|l| l == "History.md"),
        "{unmerged}\n{err}"
    );
    let merged = r.read("History.md");
    assert!(!merged.contains("<<<<<<<"), "{merged}");
    assert!(
        merged.contains("trim mime") && merged.contains("fix mime casing"),
        "{merged}"
    );
}

#[test]
fn express_rename_vs_new_calls_conflicts() {
    let r = Repo::new("express");
    r.setup();
    let case = "js_rename_vs_new_calls";
    let app = "lib/application.js";
    r.write(app, &fixture(&format!("{case}/base.js")));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "theirs"]);
    r.write(app, &fixture(&format!("{case}/theirs.js")));
    r.commit("theirs: rename setPrototyeOf");
    r.git(&["checkout", "-q", "main"]);
    r.write(app, &fixture(&format!("{case}/ours.js")));
    r.commit("ours: new calls to the old name");
    let before = r.git(&["rev-parse", "HEAD"]);

    let out = r.git_out(&["merge", "--no-edit", "theirs"]);
    assert!(!out.status.success(), "{}", text(&out.stdout));
    assert_eq!(r.git(&["rev-parse", "HEAD"]), before);
    assert!(r.read(app).contains("<<<<<<<"), "{}", r.read(app));
    assert!(r.merging());
}

/// A repository of `n` files with two branches that each change one file.
fn big_repo(name: &str, n: usize) -> Repo {
    let r = Repo::new(name);
    for i in 0..n {
        let body = match i % 3 {
            0 => format!("package p{i}\n\nfunc F{i}() int {{\n\treturn {i}\n}}\n"),
            1 => format!("def f{i}():\n    return {i}\n"),
            _ => format!("export function f{i}() {{\n  return {i};\n}}\n"),
        };
        let ext = ["go", "py", "ts"][i % 3];
        r.write(&format!("src/d{}/f{i}.{ext}", i % 20), &body);
    }
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "side"]);
    r.write("src/d1/f1.py", "def f1():\n    return 100\n");
    r.commit("side");
    r.git(&["checkout", "-q", "main"]);
    r.write(
        "src/d0/f0.go",
        "package p0\n\nfunc F0() int {\n\treturn 1000\n}\n",
    );
    r.commit("main");
    r
}

#[test]
fn clean_merge_in_a_1k_file_repo_is_silent_and_fast() {
    let r = big_repo("big", 1000);
    r.setup();
    let out = r.git_out(&["merge", "--no-ff", "--no-edit", "side"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let all = format!("{}{}", text(&out.stdout), text(&out.stderr));
    assert!(!all.contains("yonk"), "hook output on a clean merge: {all}");
    assert_eq!(
        r.git(&["rev-list", "--parents", "-n", "1", "HEAD"])
            .split(' ')
            .count(),
        3
    );

    // The time the hooks add to that merge: pre-merge-commit with the merge in
    // progress, then post-merge on the commit it cleared. Best of five, and
    // the budget scales with how slow the machine is right now (see
    // `hook_budget`), so a busy machine does not fail the test.
    let side = r.git(&["rev-parse", "side"]);
    let before = machine_pace(&r);
    let time = |args: &[&str]| -> Duration {
        (0..5)
            .map(|_| {
                let t = Instant::now();
                // What git sets for pre-merge-commit: the commit being merged.
                let out = r
                    .cmd(env!("CARGO_BIN_EXE_yonk"))
                    .args(args)
                    .env(format!("GITHEAD_{side}"), "side")
                    .output()
                    .expect("run yonk");
                let took = t.elapsed();
                assert!(out.status.success());
                assert!(
                    out.stdout.is_empty() && out.stderr.is_empty(),
                    "{}",
                    text(&out.stderr)
                );
                took
            })
            .min()
            .unwrap()
    };
    r.git(&["reset", "-q", "--hard", "HEAD^"]);
    r.git(&["merge", "-q", "--no-ff", "--no-commit", "side"]);
    let pre = time(&["check", "--hook", "pre-merge-commit"]);
    let cleared = std::fs::read_to_string(r.dir.join(".git/yonk/merge-check-cleared")).unwrap();
    assert_eq!(
        cleared, side,
        "pre-merge-commit checked the merge and cleared it"
    );
    r.git(&["commit", "-q", "--no-verify", "--no-edit"]);
    let post = time(&["check", "--hook", "post-merge"]);
    let pace = before.max(machine_pace(&r));
    let budget = hook_budget(pace);
    eprintln!("pre-merge-commit {pre:?}, post-merge {post:?}, pace {pace:?}, budget {budget:?}");
    assert!(
        pre + post < budget,
        "hooks took {pre:?} + {post:?}, budget {budget:?} (pace {pace:?})"
    );
}

/// Sequential `git` runs that make up [`machine_pace`]: about the number of
/// git processes the two hooks start.
const PACE_RUNS: usize = 10;

/// How long [`PACE_RUNS`] trivial `git` processes take in `r` right now, best
/// of five: the floor for the hooks, which are mostly git processes too. It
/// grows with machine load the same way the hooks' time does.
fn machine_pace(r: &Repo) -> Duration {
    (0..5)
        .map(|_| {
            let t = Instant::now();
            for _ in 0..PACE_RUNS {
                r.git(&["rev-parse", "--verify", "-q", "HEAD"]);
            }
            t.elapsed()
        })
        .min()
        .unwrap()
}

/// The time the hooks may add to a clean merge: 200 ms on an idle machine
/// (where they take about 30 ms and the pace is about 30 ms), five paces when
/// the machine is busy: with 16 busy loops on 4 cores the hooks took 330 to
/// 500 ms against a pace of 300 to 360 ms. Work that grows with the
/// repository, like reading or parsing its 1000 files, still blows the
/// budget: the pace does not grow with the repository.
fn hook_budget(pace: Duration) -> Duration {
    Duration::from_millis(200).max(pace * 5)
}

#[test]
fn hook_budget_is_200ms_idle_and_scales_with_load() {
    let ms = Duration::from_millis;
    for (pace, budget) in [
        (ms(0), ms(200)),
        (ms(15), ms(200)),
        (ms(40), ms(200)),
        (ms(50), ms(250)),
        (ms(300), ms(1500)),
    ] {
        assert_eq!(hook_budget(pace), budget, "pace {pace:?}");
    }
}

#[test]
fn ordinary_commits_and_fast_forwards_are_silent() {
    let r = Repo::new("ordinary");
    r.setup();
    r.write("a.py", "def a():\n    return 1\n");
    r.git(&["add", "-A"]);
    let out = r.git_out(&["commit", "-m", "a"]);
    assert!(out.status.success());
    assert!(!text(&out.stderr).contains("yonk"), "{}", text(&out.stderr));
    r.git(&["checkout", "-q", "-b", "ff"]);
    r.write("a.py", "def a():\n    return 2\n");
    r.commit("ff");
    r.git(&["checkout", "-q", "main"]);
    let out = r.git_out(&["merge", "ff"]);
    assert!(out.status.success());
    assert!(!text(&out.stderr).contains("yonk"), "{}", text(&out.stderr));
}

#[test]
fn post_merge_reports_a_broken_merge_that_skipped_the_check() {
    let r = Repo::new("post");
    r.write("prices.py", "def net(gross):\n    return gross\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "caller"]);
    r.write(
        "summary.py",
        "from prices import net\n\n\ndef s(g):\n    return net(g)\n",
    );
    r.commit("caller");
    r.git(&["checkout", "-q", "main"]);
    r.write("prices.py", "def net_price(gross):\n    return gross\n");
    r.commit("rename");
    // Merged elsewhere, without the hooks.
    r.git(&["checkout", "-q", "-b", "merged"]);
    r.git(&["merge", "-q", "--no-edit", "caller"]);
    r.git(&["checkout", "-q", "main"]);
    r.setup();
    // A fast-forward to that merge cannot be stopped, but is reported.
    let out = r.git_out(&["merge", "--ff-only", "merged"]);
    assert!(out.status.success());
    let err = text(&out.stderr);
    assert!(err.contains("merge commit HEAD may break"), "{err}");
    assert!(err.contains("summary.py: `net`"), "{err}");
}

#[test]
fn existing_hook_is_chained_and_restored() {
    let r = Repo::new("chain");
    let hooks = r.dir.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let user_hook =
        "#!/bin/sh\necho user-hook-ran > \"$(git rev-parse --git-dir)/user-hook-ran\"\n";
    let hook = hooks.join("pre-commit");
    std::fs::write(&hook, user_hook).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    r.setup();
    let installed = std::fs::read_to_string(&hook).unwrap();
    assert!(
        installed.contains("yonk check --hook pre-commit"),
        "{installed}"
    );
    assert!(
        installed.ends_with(&user_hook["#!/bin/sh\n".len()..]),
        "{installed}"
    );

    r.write("a.txt", "a\n");
    r.git(&["add", "-A"]);
    r.git(&["commit", "-q", "-m", "a"]);
    assert!(
        r.dir.join(".git/user-hook-ran").exists(),
        "the user's hook still runs"
    );

    let out = r.yonk(&["setup", "--uninstall"]);
    assert!(out.status.success());
    assert_eq!(std::fs::read_to_string(&hook).unwrap(), user_hook);
    assert!(!hooks.join("pre-merge-commit").exists());
    assert!(!hooks.join("post-merge").exists());
}

#[test]
fn no_merge_check_opts_out() {
    let r = Repo::new("optout");
    let out = r.yonk(&["setup", "--no-merge-check"]);
    assert!(out.status.success());
    assert!(!r.dir.join(".git/hooks/pre-merge-commit").exists());
    let out = r.yonk(&["init", "--no-merge-check"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(!r.dir.join(".git/hooks/pre-merge-commit").exists());
}

#[test]
fn init_installs_the_hooks_and_undo_removes_them() {
    let r = Repo::new("init");
    let out = r.yonk(&["init"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let receipt: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let hooks: Vec<&str> = receipt["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["what"] == "merge-check-hook")
        .map(|c| c["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        hooks,
        [
            ".git/hooks/pre-merge-commit",
            ".git/hooks/pre-commit",
            ".git/hooks/post-merge",
            ".git/hooks/post-commit",
            ".git/hooks/post-rewrite"
        ]
    );
    assert!(r.dir.join(".git/hooks/pre-merge-commit").is_file());
    let out = r.yonk(&["init", "--undo"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    for h in [
        "pre-merge-commit",
        "pre-commit",
        "post-merge",
        "post-commit",
        "post-rewrite",
    ] {
        assert!(!r.dir.join(".git/hooks").join(h).exists(), "{h}");
    }
}

#[test]
fn both_fixtures_are_in_the_regression_corpus() {
    // `crates/yonk-core/tests/fixtures.rs` runs every directory under
    // `tests/fixtures/`; this checks the two cases through the CLI driver too:
    // the express file conflicts, the prometheus test file merges cleanly.
    let r = Repo::new("corpus");
    for (case, ext, clean) in [
        ("js_rename_vs_new_calls", "js", false),
        ("go_crossfile_dropped_field", "go", true),
    ] {
        for v in ["base", "ours", "theirs"] {
            r.write(
                &format!("{case}/{v}.{ext}"),
                &fixture(&format!("{case}/{v}.{ext}")),
            );
        }
        let at = |v: &str| format!("{case}/{v}.{ext}");
        let out = r.yonk(&["merge", &at("base"), &at("ours"), &at("theirs"), &at("x")]);
        let merged = r.read(&at("ours"));
        if clean {
            assert_eq!(out.status.code(), Some(0), "{case}: {}", text(&out.stderr));
            assert_eq!(merged, fixture(&format!("{case}/expected.{ext}")), "{case}");
        } else {
            assert_eq!(out.status.code(), Some(1), "{case}: {merged}");
            assert!(merged.contains("<<<<<<<"), "{case}: {merged}");
        }
    }
    let dir = test_support::manifest_dir().join("../../tests/fixtures");
    assert!(dir.join("js_rename_vs_new_calls/expect_conflict").is_file());
}

/// The yonk-0rbx shape, found by `yonk bench` (yonk-slg.19): one side renames
/// a helper in `lib.js` and updates its caller in `app.js`; the other side
/// adds a new caller of the old name in `app.js`. Git conflicts on `app.js`;
/// the merge driver, which sees only `app.js`, merges it cleanly. The
/// `pre-merge-commit` hook sees both files and stops the merge commit, in
/// both merge directions.
#[test]
fn cross_file_rename_vs_new_caller_blocks_the_merge_commit() {
    const LIB: &str = "lib.js";
    const APP: &str = "app.js";
    // The bench's own fixture (crates/yonk/tests/bench_checked.rs).
    let lib_base = "function setPrototyeOf(obj, proto) { obj.__proto__ = proto; return obj; }\n";
    let lib_renamed =
        "function setPrototypeOf(obj, proto) { obj.__proto__ = proto; return obj; }\n";
    let app_base = "function init(app) { setPrototyeOf(app, {}); }\n";
    let app_renamed = "function init(app) { setPrototypeOf(app, {}); }\n";
    let app_caller =
        "function handle(req, res) { setPrototyeOf(req, {}); setPrototyeOf(res, {}); }\n\
                      function init(app) { setPrototyeOf(app, {}); }\n";

    // (name, main renames?) : the renaming side is ours, then theirs.
    for (name, main_renames) in [("rename-ours", true), ("rename-theirs", false)] {
        let r = Repo::new(&format!("crossfile-{name}"));
        r.setup();
        r.write(LIB, lib_base);
        r.write(APP, app_base);
        r.commit("base");
        let rename = |r: &Repo| {
            r.write(LIB, lib_renamed);
            r.write(APP, app_renamed);
            r.commit("rename setPrototyeOf");
        };
        let caller = |r: &Repo| {
            r.write(APP, app_caller);
            r.commit("new caller of the old name");
        };
        r.git(&["checkout", "-q", "-b", "other"]);
        if main_renames {
            caller(&r)
        } else {
            rename(&r)
        }
        r.git(&["checkout", "-q", "main"]);
        if main_renames {
            rename(&r)
        } else {
            caller(&r)
        }
        let before = r.git(&["rev-parse", "HEAD"]);

        // Without Yonk, git's line merge conflicts on app.js.
        if name == "rename-ours" {
            for (f, body) in [
                ("b.js", app_base),
                ("o.js", app_renamed),
                ("t.js", app_caller),
            ] {
                std::fs::write(r.root.join(f), body).unwrap();
            }
            let plain = r
                .cmd("git")
                .current_dir(&r.root)
                .args(["merge-file", "-p", "o.js", "b.js", "t.js"])
                .output()
                .unwrap();
            assert_eq!(
                plain.status.code(),
                Some(1),
                "git conflicts: {}",
                text(&plain.stdout)
            );
        }

        let out = r.git_out(&["merge", "--no-edit", "other"]);
        let err = text(&out.stderr);
        assert!(!out.status.success(), "{name}: merge committed: {err}");
        assert_eq!(
            r.git(&["rev-parse", "HEAD"]),
            before,
            "{name}: no merge commit"
        );
        // The driver merged app.js cleanly: no markers, both changes kept.
        let merged = r.read(APP);
        assert!(!merged.contains("<<<<<<<"), "{name}: {merged}");
        assert!(merged.contains("function handle("), "{name}: {merged}");
        assert!(merged.contains("setPrototypeOf(app"), "{name}: {merged}");
        assert!(r.read(LIB).contains("function setPrototypeOf("), "{name}");
        // The hook names the file, the stale symbol and the next step.
        assert!(err.contains("merge commit stopped"), "{name}: {err}");
        assert!(err.contains("app.js: `setPrototyeOf`"), "{name}: {err}");
        assert!(err.contains("broken-reference"), "{name}: {err}");
        assert!(err.contains("git commit"), "{name}: {err}");
        assert!(r.merging(), "{name}");

        // `yonk check` during the merge reports the same break, exit 2.
        let out = r.yonk(&["check"]);
        assert_eq!(out.status.code(), Some(2), "{name}: {}", text(&out.stdout));
        assert!(text(&out.stdout).contains("setPrototyeOf"), "{name}");

        // Fix the new caller and finish the merge: the check passes.
        r.write(APP, &merged.replace("setPrototyeOf", "setPrototypeOf"));
        r.git(&["add", "-A"]);
        let out = r.git_out(&["commit", "--no-edit"]);
        assert!(out.status.success(), "{name}: {}", text(&out.stderr));
        assert!(!r.merging(), "{name}");
    }
}

/// Bead yonk-o1mg: the yonk-0rbx shape reached by `git rebase` (and so by
/// `git pull --rebase`, which agents use to catch up). The rebase replays each
/// commit through the merge driver, file by file, and git runs none of the
/// merge hooks for the commits it makes; the `post-rewrite` hook checks each
/// replayed commit as the three-way merge git made and reports the break.
/// Both directions: the new caller replayed onto the rename, and the rename
/// replayed onto the new caller.
#[test]
fn rebase_onto_a_cross_file_rename_reports_the_new_caller() {
    const LIB: &str = "lib.js";
    const APP: &str = "app.js";
    let lib_base = "function setPrototyeOf(obj, proto) { obj.__proto__ = proto; return obj; }\n";
    let lib_renamed =
        "function setPrototypeOf(obj, proto) { obj.__proto__ = proto; return obj; }\n";
    let app_base = "function init(app) { setPrototyeOf(app, {}); }\n";
    let app_renamed = "function init(app) { setPrototypeOf(app, {}); }\n";
    let app_caller = "function handle(req) { setPrototyeOf(req, {}); }\n\
                      function init(app) { setPrototyeOf(app, {}); }\n";

    // (name, the branch being rebased adds the caller?)
    for (name, rebase_caller) in [("rebase-caller", true), ("rebase-rename", false)] {
        let r = Repo::new(&format!("rewrite-{name}"));
        r.setup();
        assert!(
            r.dir.join(".git/hooks/post-rewrite").is_file(),
            "setup installs post-rewrite"
        );
        r.write(LIB, lib_base);
        r.write(APP, app_base);
        r.commit("base");
        let rename = |r: &Repo| {
            r.write(LIB, lib_renamed);
            r.write(APP, app_renamed);
            r.commit("rename setPrototyeOf");
        };
        let caller = |r: &Repo| {
            r.write(APP, app_caller);
            r.commit("new caller of the old name");
            // A later commit that touches neither file: nothing to report.
            r.write("notes.txt", "unrelated\n");
            r.commit("unrelated");
        };
        r.git(&["checkout", "-q", "-b", "topic"]);
        if rebase_caller {
            caller(&r)
        } else {
            rename(&r)
        }
        r.git(&["checkout", "-q", "main"]);
        if rebase_caller {
            rename(&r)
        } else {
            caller(&r)
        }
        r.git(&["checkout", "-q", "topic"]);
        let out = r.git_out(&["rebase", "main"]);
        let err = text(&out.stderr);
        // The rebase itself goes through: the hook only reports.
        assert!(out.status.success(), "{name}: {err}");
        let merged = r.read(APP);
        assert!(!merged.contains("<<<<<<<"), "{name}: {merged}");
        assert!(merged.contains("setPrototyeOf(req"), "{name}: {merged}");
        assert!(merged.contains("setPrototypeOf(app"), "{name}: {merged}");
        // The replayed commit that holds the break is named, once.
        // git's progress lines end in `\r`, not `\n`.
        let reports: Vec<&str> = err
            .split(['\n', '\r'])
            .filter(|l| l.starts_with("yonk check: rebased commit"))
            .collect();
        assert_eq!(reports.len(), 1, "{name}: {err}");
        let culprit = if rebase_caller { "HEAD~1" } else { "HEAD" };
        let oid = r.git(&["rev-parse", culprit]);
        assert!(reports[0].contains(&oid[..12]), "{name}: {err}");
        assert!(err.contains("app.js: `setPrototyeOf`"), "{name}: {err}");
        assert!(err.contains("broken-reference"), "{name}: {err}");
        assert!(err.contains("new commit"), "{name}: {err}");
        // The rebase's picks are not reported again as cherry-picks.
        assert!(!err.contains("cherry-pick"), "{name}: {err}");
        // Its copy of git's input is gone.
        assert!(!r.dir.join(".git/yonk/post-rewrite").exists(), "{name}");
    }
}

/// The post-rewrite hook stays quiet when nothing broke, ignores
/// `git commit --amend`, and leaves git's stdin to a user's own
/// post-rewrite script.
#[test]
fn post_rewrite_hook_is_quiet_on_a_clean_rebase_and_keeps_the_user_hook() {
    let r = Repo::new("rewrite-clean");
    // The user's own shell hook, written before setup: it logs its input.
    let hook = r.dir.join(".git/hooks/post-rewrite");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(
        &hook,
        "#!/bin/sh\necho \"$1\" >> .git/user-rewrite.log\ncat >> .git/user-rewrite.log\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    r.setup();
    let script = std::fs::read_to_string(&hook).unwrap();
    assert!(
        script.contains("yonk check --hook post-rewrite"),
        "{script}"
    );
    assert!(script.contains("cat >> .git/user-rewrite.log"), "{script}");

    r.write("lib.js", "function a() { return 1; }\n");
    r.write("app.js", "function b() { return a(); }\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "topic"]);
    r.write(
        "app.js",
        "function b() { return a(); }\nfunction c() { return a(); }\n",
    );
    r.commit("new caller");
    r.git(&["checkout", "-q", "main"]);
    r.write("lib.js", "function a() { return 2; }\n");
    r.commit("change a's body");
    r.git(&["checkout", "-q", "topic"]);
    let old = r.git(&["rev-parse", "HEAD"]);
    let out = r.git_out(&["rebase", "main"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        !text(&out.stderr).contains("yonk check"),
        "{}",
        text(&out.stderr)
    );
    let new = r.git(&["rev-parse", "HEAD"]);
    // The user's hook still ran and still read git's `<old> <new>` line.
    let log = r.read(".git/user-rewrite.log");
    assert!(log.starts_with("rebase\n"), "{log}");
    assert!(log.contains(&format!("{old} {new}")), "{log}");

    // An amend is not a rebase: the hook does not check it.
    let out = r.git_out(&["commit", "--amend", "-q", "-m", "reworded"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(!text(&out.stderr).contains("yonk check"));
    let log = r.read(".git/user-rewrite.log");
    assert!(log.contains("amend\n"), "{log}");
}

// --- cherry-pick (bead yonk-1h13) ------------------------------------------

const PICK_LIB: &str = "lib.js";
const PICK_APP: &str = "app.js";
const LIB_BASE: &str =
    "function setPrototyeOf(obj, proto) { obj.__proto__ = proto; return obj; }\n";
const LIB_RENAMED: &str =
    "function setPrototypeOf(obj, proto) { obj.__proto__ = proto; return obj; }\n";
const APP_BASE: &str = "function init(app) { setPrototyeOf(app, {}); }\n";
const APP_RENAMED: &str = "function init(app) { setPrototypeOf(app, {}); }\n";
const APP_CALLER: &str = "function handle(req) { setPrototyeOf(req, {}); }\n\
                          function init(app) { setPrototyeOf(app, {}); }\n";

/// The yonk-0rbx shape on two branches: `main` renames the helper, `topic`
/// adds a caller of the old name. Each commit also writes `notes.txt` from
/// `notes` (`None`: leaves it alone), to force a conflict when wanted.
fn pick_repo(name: &str, notes: Option<(&str, &str)>) -> Repo {
    let r = Repo::new(&format!("pick-{name}"));
    r.setup();
    r.write(PICK_LIB, LIB_BASE);
    r.write(PICK_APP, APP_BASE);
    r.write("notes.txt", "base\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "topic"]);
    r.write(PICK_APP, APP_CALLER);
    if let Some((_, topic)) = notes {
        r.write("notes.txt", topic);
    }
    r.commit("new caller of the old name");
    r.git(&["checkout", "-q", "main"]);
    r.write(PICK_LIB, LIB_RENAMED);
    r.write(PICK_APP, APP_RENAMED);
    if let Some((main, _)) = notes {
        r.write("notes.txt", main);
    }
    r.commit("rename setPrototyeOf");
    r
}

/// The `yonk check` lines of a hook's stderr.
fn reports<'a>(err: &'a str, prefix: &str) -> Vec<&'a str> {
    err.split(['\n', '\r'])
        .filter(|l| l.starts_with(prefix))
        .collect()
}

/// A clean `git cherry-pick` runs no pre-commit hook; the post-commit hook
/// finds the picked commit (`CHERRY_PICK_HEAD`) and reports the break, in
/// both directions: the new caller picked onto the rename, and the rename
/// picked onto the new caller. Several commits picked at once are each
/// checked.
#[test]
fn cherry_pick_across_a_cross_file_rename_is_reported() {
    // (name, pick the caller onto the rename?)
    for (name, pick_caller) in [("caller", true), ("rename", false)] {
        let r = pick_repo(name, None);
        assert!(
            r.dir.join(".git/hooks/post-commit").is_file(),
            "setup installs post-commit"
        );
        let (onto, from) = if pick_caller {
            ("main", "topic")
        } else {
            ("topic", "main")
        };
        r.git(&["checkout", "-q", onto]);
        let picked = r.git(&["rev-parse", from]);
        let out = r.git_out(&["cherry-pick", from]);
        let err = text(&out.stderr);
        // The pick itself goes through: the hook only reports.
        assert!(out.status.success(), "{name}: {err}");
        let merged = r.read(PICK_APP);
        assert!(!merged.contains("<<<<<<<"), "{name}: {merged}");
        assert!(merged.contains("setPrototyeOf(req"), "{name}: {merged}");
        assert!(merged.contains("setPrototypeOf(app"), "{name}: {merged}");
        let lines = reports(&err, "yonk check: cherry-picked commit");
        assert_eq!(lines.len(), 1, "{name}: {err}");
        let head = r.git(&["rev-parse", "HEAD"]);
        assert!(lines[0].contains(&head[..12]), "{name}: {err}");
        assert!(lines[0].contains(&picked[..12]), "{name}: {err}");
        assert!(err.contains("app.js: `setPrototyeOf`"), "{name}: {err}");
        assert!(err.contains("broken-reference"), "{name}: {err}");
        assert!(err.contains("new commit"), "{name}: {err}");
    }

    // A range: the caller plus an unrelated commit; only the caller breaks.
    let r = pick_repo("range", None);
    r.git(&["checkout", "-q", "topic"]);
    r.write("other.txt", "unrelated\n");
    r.commit("unrelated");
    r.git(&["checkout", "-q", "main"]);
    let out = r.git_out(&["cherry-pick", "main..topic"]);
    let err = text(&out.stderr);
    assert!(out.status.success(), "{err}");
    let lines = reports(&err, "yonk check: cherry-picked commit");
    assert_eq!(lines.len(), 1, "{err}");
    let culprit = r.git(&["rev-parse", "HEAD~1"]);
    assert!(lines[0].contains(&culprit[..12]), "{err}");
}

/// A pick that conflicts is finished by `git cherry-pick --continue` (or
/// `git commit`), which runs pre-commit while `CHERRY_PICK_HEAD` is set: a
/// break stops the commit and keeps the result; once fixed it goes through,
/// and post-commit does not report it again.
#[test]
fn cherry_pick_finished_after_conflicts_is_stopped_on_a_break() {
    let r = pick_repo("conflict", Some(("main\n", "topic\n")));
    let before = r.git(&["rev-parse", "HEAD"]);
    let out = r.git_out(&["cherry-pick", "topic"]);
    assert!(!out.status.success(), "notes.txt conflicts");
    // The driver merged app.js cleanly; only notes.txt conflicts.
    let merged = r.read(PICK_APP);
    assert!(!merged.contains("<<<<<<<"), "{merged}");
    r.write("notes.txt", "both\n");
    r.git(&["add", "-A"]);

    let out = r.git_out(&["cherry-pick", "--continue"]);
    let err = text(&out.stderr);
    assert!(!out.status.success(), "the break was committed: {err}");
    assert_eq!(r.git(&["rev-parse", "HEAD"]), before, "no commit");
    let picked = r.git(&["rev-parse", "topic"]);
    let lines = reports(&err, "yonk check: cherry-pick of");
    assert_eq!(lines.len(), 1, "{err}");
    assert!(lines[0].contains(&picked[..12]), "{err}");
    assert!(err.contains("app.js: `setPrototyeOf`"), "{err}");
    assert!(err.contains("git cherry-pick --continue"), "{err}");
    assert!(
        r.git_out(&["rev-parse", "-q", "--verify", "CHERRY_PICK_HEAD"])
            .status
            .success(),
        "the pick is still in progress"
    );

    // Fix the new caller: the pick goes through, silently.
    r.write(PICK_APP, &merged.replace("setPrototyeOf", "setPrototypeOf"));
    r.git(&["add", "-A"]);
    let out = r.git_out(&["cherry-pick", "--continue"]);
    let err = text(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(!err.contains("yonk check"), "{err}");
    assert_ne!(r.git(&["rev-parse", "HEAD"]), before);
    assert!(!r.dir.join(".git/yonk/pick-check-cleared").exists());
}

/// After conflicts git has removed `CHERRY_PICK_HEAD` by the time
/// post-commit runs; a `-x` trailer still names the picked commit, so a
/// break committed with `--no-verify` is reported. Without the trailer there
/// is nothing to check against, and the hook stays quiet.
#[test]
fn cherry_pick_committed_without_the_check_is_reported_from_the_x_trailer() {
    // (name, cherry-pick -x?)
    for (name, x) in [("x", true), ("no-x", false)] {
        let r = pick_repo(&format!("nv-{name}"), Some(("main\n", "topic\n")));
        let picked = r.git(&["rev-parse", "topic"]);
        let mut args = vec!["cherry-pick"];
        if x {
            args.push("-x");
        }
        args.push("topic");
        assert!(!r.git_out(&args).status.success(), "{name}: conflicts");
        r.write("notes.txt", "both\n");
        r.git(&["add", "-A"]);
        let out = r.git_out(&["commit", "--no-verify", "--no-edit"]);
        let err = text(&out.stderr);
        assert!(out.status.success(), "{name}: {err}");
        let lines = reports(&err, "yonk check: cherry-picked commit");
        if x {
            assert_eq!(lines.len(), 1, "{name}: {err}");
            assert!(lines[0].contains(&picked[..12]), "{name}: {err}");
            assert!(err.contains("app.js: `setPrototyeOf`"), "{name}: {err}");
        } else {
            assert!(lines.is_empty(), "{name}: {err}");
            assert!(!err.contains("yonk check"), "{name}: {err}");
        }
    }
}

/// A pick with no break, ordinary commits and amends: post-commit prints
/// nothing.
#[test]
fn clean_cherry_pick_and_ordinary_commits_are_silent() {
    let r = Repo::new("pick-clean");
    r.setup();
    r.write("lib.js", "function a() { return 1; }\n");
    r.write("app.js", "function b() { return a(); }\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "topic"]);
    r.write(
        "app.js",
        "function b() { return a(); }\nfunction c() { return a(); }\n",
    );
    r.commit("new caller");
    r.git(&["checkout", "-q", "main"]);
    r.write("lib.js", "function a() { return 2; }\n");
    r.git(&["add", "-A"]);
    let out = r.git_out(&["commit", "-m", "change a's body"]);
    assert!(out.status.success());
    assert!(!text(&out.stderr).contains("yonk"), "{}", text(&out.stderr));
    let out = r.git_out(&["cherry-pick", "topic"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(!text(&out.stderr).contains("yonk"), "{}", text(&out.stderr));
    let out = r.git_out(&["commit", "--amend", "-q", "-m", "reworded"]);
    assert!(out.status.success());
    assert!(!text(&out.stderr).contains("yonk"), "{}", text(&out.stderr));

    // A pick finished after conflicts whose `-x` trailer names a commit this
    // repository lacks (picked from a fork): nothing to check, no warning.
    r.write("notes.txt", "main\n");
    r.commit("notes on main");
    r.git(&["checkout", "-q", "topic"]);
    r.write("notes.txt", "topic\n");
    r.commit("notes on topic");
    r.git(&["checkout", "-q", "main"]);
    assert!(!r.git_out(&["cherry-pick", "topic"]).status.success());
    r.write("notes.txt", "both\n");
    r.git(&["add", "-A"]);
    let msg = "notes\n\n(cherry picked from commit 0123456789abcdef0123456789abcdef01234567)\n";
    let out = r.git_out(&["commit", "-q", "--no-verify", "-m", msg]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(!text(&out.stderr).contains("yonk"), "{}", text(&out.stderr));
}
