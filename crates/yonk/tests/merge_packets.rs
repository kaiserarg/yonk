//! The merge driver's conflict packets (bead yonk-dff.25): a conflicted git
//! merge writes `.git/yonk/conflicts/<path>.json` and names the conflicted
//! entity and the packet in the opening marker; a clean merge writes none;
//! the packet goes once the file is resolved; a packet write error never
//! changes the merge. Runs the built binary as git's merge driver in a temp
//! repo. Local git only.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use test_support::TempDir;

const PY: &str =
    "def total(xs):\n    return sum(xs)\n\n\ndef greet(name):\n    return 'hi ' + name\n";

const PACKET: &str = ".git/yonk/conflicts/src/app.py.json";

struct Repo {
    dir: TempDir,
}

impl Repo {
    fn new() -> Self {
        let r = Repo {
            dir: TempDir::new("merge-packets"),
        };
        r.git(&["init", "-q", "-b", "main"]);
        let driver = format!(
            "'{}' merge --marker-size %L %O %A %B %P",
            env!("CARGO_BIN_EXE_yonk")
        );
        r.git(&["config", "merge.yonk.driver", &driver]);
        r.write(".gitattributes", "*.py merge=yonk\n");
        r.write("src/app.py", PY);
        r.commit("base");
        r
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(self.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com");
        c
    }

    fn git_out(&self, args: &[&str]) -> Output {
        self.cmd("git")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .expect("git is installed")
    }

    fn git(&self, args: &[&str]) {
        let out = self.git_out(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path().join(rel)).unwrap()
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .output()
            .unwrap()
    }

    /// Branch `other` gets `theirs`, `main` gets `ours`, then `git merge
    /// other` runs the driver. Whether git's merge succeeded.
    fn merge(&self, ours: &str, theirs: &str) -> bool {
        self.git(&["checkout", "-q", "-b", "other"]);
        self.write("src/app.py", theirs);
        self.commit("theirs");
        self.git(&["checkout", "-q", "main"]);
        self.write("src/app.py", ours);
        self.commit("ours");
        self.git_out(&["merge", "-q", "other"]).status.success()
    }

    fn packet(&self) -> Option<Value> {
        let text = std::fs::read_to_string(self.path().join(PACKET)).ok()?;
        Some(serde_json::from_str(&text).expect("the packet is JSON"))
    }

    /// Run the driver by hand, as git would, on copies of base/ours/theirs.
    fn driver(&self, ours: &str, theirs: &str) -> (Output, String) {
        self.write("m/base.py", PY);
        self.write("m/ours.py", ours);
        self.write("m/theirs.py", theirs);
        let out = self.yonk(&[
            "merge",
            "--marker-size",
            "7",
            "m/base.py",
            "m/ours.py",
            "m/theirs.py",
            "src/app.py",
        ]);
        (out, self.read("m/ours.py"))
    }
}

/// Both sides change `total`: a real conflict in one function.
fn conflicting() -> (String, String) {
    (
        PY.replace("sum(xs)", "sum(xs) + 2"),
        PY.replace("sum(xs)", "sum(xs) + 1"),
    )
}

fn opening_markers(text: &str) -> Vec<&str> {
    text.lines().filter(|l| l.starts_with("<<<<<<<")).collect()
}

#[test]
fn a_conflicted_merge_writes_the_packet_with_the_conflicted_entity() {
    let r = Repo::new();
    let (ours, theirs) = conflicting();
    assert!(!r.merge(&ours, &theirs), "the merge must conflict");

    let packet = r
        .packet()
        .unwrap_or_else(|| panic!("no packet at {PACKET}"));
    assert_eq!(packet["path"], "src/app.py");
    let names: Vec<&str> = packet["entities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["total"], "{packet}");

    // The opening marker names the entity and the packet; the code between
    // the markers is untouched.
    let file = r.read("src/app.py");
    let markers = opening_markers(&file);
    assert_eq!(markers.len(), 1, "{file}");
    assert!(
        markers[0].ends_with(&format!(" (yonk: total, {PACKET})")),
        "{}",
        markers[0]
    );
    assert!(file.contains("sum(xs) + 2") && file.contains("sum(xs) + 1"));
    assert!(file.contains("def greet(name):\n    return 'hi ' + name\n"));
}

#[test]
fn a_clean_merge_writes_no_packet() {
    let r = Repo::new();
    let ours = PY.replace("sum(xs)", "sum(xs) + 2");
    let theirs = PY.replace("'hi '", "'hey '");
    assert!(r.merge(&ours, &theirs), "the merge must be clean");
    assert!(r.packet().is_none());
    assert!(!r.path().join(".git/yonk/conflicts").exists());
    assert!(!r.read("src/app.py").contains("yonk:"));
}

#[test]
fn the_packet_is_removed_once_the_file_is_resolved() {
    // Resolved by a later clean merge of the same path.
    let r = Repo::new();
    let (ours, theirs) = conflicting();
    assert!(!r.merge(&ours, &theirs));
    assert!(r.packet().is_some());
    let (out, _) = r.driver(&ours, &PY.replace("'hi '", "'hey '"));
    assert_eq!(out.status.code(), Some(0));
    assert!(r.packet().is_none(), "a clean merge keeps a stale packet");
    assert!(!r.path().join(".git/yonk/conflicts/src").exists());

    // Resolved by hand: no markers left, so the next run removes it.
    let r = Repo::new();
    assert!(!r.merge(&ours, &theirs));
    assert!(r.packet().is_some());
    r.write("src/app.py", &PY.replace("sum(xs)", "sum(xs) + 3"));
    let out = r.yonk(&["conflicts", "--json"]);
    assert!(out.status.success());
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["removed"], 1, "{doc}");
    assert!(r.packet().is_none(), "a resolved file keeps its packet");
}

#[test]
fn a_packet_write_error_never_changes_the_result_or_exit_code() {
    let (ours, theirs) = conflicting();
    let good = Repo::new();
    let (good_out, good_text) = good.driver(&ours, &theirs);
    assert_eq!(good_out.status.code(), Some(1));
    assert!(good.packet().is_some());

    // A file where the packet directory should be: the write fails.
    let bad = Repo::new();
    bad.write(".git/yonk/conflicts", "not a directory\n");
    let (bad_out, bad_text) = bad.driver(&ours, &theirs);
    assert_eq!(bad_out.status.code(), good_out.status.code());
    assert_eq!(bad_text, good_text);
    let stderr = String::from_utf8_lossy(&bad_out.stderr);
    assert!(
        stderr.contains("could not write conflict packet"),
        "{stderr}"
    );

    // Outside a repository (no packet anywhere), the markers stay plain and
    // the exit code is the same.
    let dir = TempDir::new("merge-packets-norepo");
    for (name, text) in [("base.py", PY), ("ours.py", &ours), ("theirs.py", &theirs)] {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .current_dir(dir.path())
        .env("GIT_CEILING_DIRECTORIES", dir.path().parent().unwrap())
        .env_remove("GIT_DIR")
        .args(["merge", "base.py", "ours.py", "theirs.py", "src/app.py"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), good_out.status.code());
    let plain = std::fs::read_to_string(dir.path().join("ours.py")).unwrap();
    assert!(!plain.contains("yonk:"), "{plain}");
    // Apart from the marker annotation, the texts are identical.
    let strip = |t: &str| {
        t.lines()
            .map(|l| match l.find(" (yonk: ") {
                Some(i) if l.starts_with("<<<<<<<") => &l[..i],
                _ => l,
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(strip(&good_text), strip(&plain));
}

#[test]
fn jj_output_and_bare_merges_keep_plain_markers() {
    let r = Repo::new();
    let (ours, theirs) = conflicting();
    r.write("m/base.py", PY);
    r.write("m/ours.py", &ours);
    r.write("m/theirs.py", &theirs);
    let out = r.yonk(&[
        "merge",
        "-o",
        "m/out.py",
        "m/base.py",
        "m/ours.py",
        "m/theirs.py",
        "src/app.py",
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert!(!r.read("m/out.py").contains("yonk:"));
    let out = r.yonk(&["merge", "m/base.py", "m/ours.py", "m/theirs.py"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(!r.read("m/ours.py").contains("yonk:"));
    assert!(r.packet().is_none());
}

/// `git <args>` must conflict or not as `clean` says, and prints this.
fn git_text(r: &Repo, args: &[&str], clean: bool) -> String {
    let out = r.git_out(args);
    let code = if clean { 0 } else { 1 };
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(code), "git {args:?}: {stderr}");
    String::from_utf8(out.stdout).unwrap()
}

/// `git merge-tree` keeps its result in memory: no file of the work tree
/// conflicts, so no packet may say so, and no marker may name one.
#[test]
fn a_merge_tree_leaves_no_packet() {
    let r = Repo::new();
    let (ours, theirs) = conflicting();
    assert!(!r.merge(&ours, &theirs));
    r.git(&["merge", "--abort"]);
    r.yonk(&["conflicts"]);
    assert!(r.packet().is_none());

    let out = git_text(&r, &["merge-tree", "--write-tree", "main", "other"], false);
    assert!(r.packet().is_none(), "merge-tree left a packet");
    let blob = format!("{}:src/app.py", out.lines().next().unwrap());
    let merged = git_text(&r, &["show", &blob], true);
    assert_eq!(opening_markers(&merged), ["<<<<<<< ours"], "{merged}");

    // Nor does showing a merge commit as a diff against its merge.
    r.git_out(&["merge", "-q", "other"]);
    r.write("src/app.py", &PY.replace("sum(xs)", "sum(xs) + 3"));
    r.commit("merged");
    r.yonk(&["conflicts"]);
    assert!(r.packet().is_none());
    let diff = git_text(&r, &["show", "--remerge-diff", "HEAD"], true);
    assert!(diff.contains("-<<<<<<<"), "{diff}");
    assert!(!diff.contains("yonk:"), "{diff}");
    assert!(r.packet().is_none());
}

/// The packet of a merge in progress survives a `git merge-tree` that merges
/// the same file, whether that one conflicts or not.
#[test]
fn a_merge_tree_keeps_the_packet_of_the_merge_in_progress() {
    let r = Repo::new();
    let (ours, theirs) = conflicting();
    r.git(&["checkout", "-q", "-b", "clean"]);
    r.write("src/app.py", &PY.replace("'hi '", "'hey '"));
    r.commit("another function");
    r.git(&["checkout", "-q", "-b", "clash", "main"]);
    r.write("src/app.py", &PY.replace("'hi '", "'yo '"));
    r.commit("the same function");
    r.git(&["checkout", "-q", "main"]);
    assert!(!r.merge(&ours, &theirs));
    let before = r.packet().expect("a packet");

    git_text(&r, &["merge-tree", "--write-tree", "main", "clean"], true);
    assert_eq!(r.packet().as_ref(), Some(&before), "after a clean one");
    git_text(&r, &["merge-tree", "--write-tree", "clean", "clash"], false);
    assert_eq!(r.packet().as_ref(), Some(&before), "after a conflict");
}

/// The other git commands that merge into the work tree set no `GITHEAD_*`
/// for the driver, like `merge-tree`, and still write the packet.
#[test]
fn every_merge_into_the_work_tree_writes_the_packet() {
    let (ours, theirs) = conflicting();
    for args in [
        &["cherry-pick", "other"][..],
        &["rebase", "other"],
        &["rebase", "--apply", "other"],
        &["stash", "apply"],
        &["checkout", "-q", "-m", "other"],
        &["checkout", "-q", "-m", "src/app.py"],
    ] {
        let r = Repo::new();
        assert!(!r.merge(&ours, &theirs));
        if args.last() != Some(&"src/app.py") {
            r.git(&["merge", "--abort"]);
        }
        if args[0] == "stash" {
            r.write("src/app.py", &PY.replace("sum(xs)", "sum(xs) + 4"));
            r.git(&["stash", "-q"]);
            r.git(&["checkout", "-q", "other"]);
        } else if args.contains(&"other") && args[0] == "checkout" {
            r.write("src/app.py", &PY.replace("sum(xs)", "sum(xs) + 5"));
        }
        let _ = std::fs::remove_file(r.path().join(PACKET));
        r.git_out(args);
        assert!(r.packet().is_some(), "git {args:?}");
        let file = r.read("src/app.py");
        assert!(file.contains(&format!("(yonk: total, {PACKET})")), "{file}");
    }
}

// ---------------------------------------------------------------------------
// bead yonk-vqca: packets are built from yonk-core (callers, findings,
// `--max-bytes`), as packet version 2.

/// `report` calls `total`; both sides change `total`.
fn with_caller() -> (String, String, String) {
    let base = format!("{PY}\n\ndef report(xs):\n    return 'total: ' + str(total(xs))\n");
    (
        base.clone(),
        base.replace("sum(xs)", "sum(xs) + 2"),
        base.replace("sum(xs)", "sum(xs) + 1"),
    )
}

#[test]
fn the_packet_carries_cores_entries_with_callers_as_version_2() {
    let r = Repo::new();
    let (base, ours, theirs) = with_caller();
    r.write("src/app.py", &base);
    r.commit("add report");
    assert!(!r.merge(&ours, &theirs), "the merge must conflict");

    let packet = r.packet().expect("a packet");
    assert_eq!(packet["version"], 2, "{packet}");
    assert_eq!(packet["language"], "python");
    // The version 1 fields are still there.
    assert_eq!(packet["entities"][0]["name"], "total", "{packet}");
    assert_eq!(packet["hunks"].as_array().unwrap().len(), 1, "{packet}");
    // yonk-core's entry: the entity's three texts and who calls it.
    let conflicts = packet["conflicts"].as_array().unwrap();
    assert_eq!(conflicts.len(), 1, "{packet}");
    let c = &conflicts[0];
    assert_eq!(c["entity"], "total");
    assert!(c["base"].as_str().unwrap().contains("return sum(xs)\n"));
    assert!(c["ours"].as_str().unwrap().contains("sum(xs) + 2"));
    assert!(c["theirs"].as_str().unwrap().contains("sum(xs) + 1"));
    let callers: Vec<&str> = c["callers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["name"].as_str().unwrap())
        .collect();
    assert_eq!(callers, ["report"], "{packet}");
    assert!(c["findings"].is_array());
    assert!(packet["findings"].is_array());
    assert_eq!(packet["trimmed"]["callers"], 0);

    // `yonk conflicts` shows them, and --json lists the same entries.
    let out = r.yonk(&["conflicts", "src/app.py"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("function total\n  called by: report\n"),
        "{text}"
    );
    let out = r.yonk(&["conflicts", "--json"]);
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["packets"][0]["conflicts"], packet["conflicts"], "{doc}");

    // --max-bytes drops the callers first; the JSON stays valid, the texts
    // stay whole, and the packet file on disk is unchanged.
    for args in [
        &["conflicts", "--json", "--max-bytes", "1"][..],
        &["conflicts", "--json", "--max-bytes=10"],
    ] {
        let out = r.yonk(args);
        assert!(out.status.success(), "{args:?}");
        let doc: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
        let p = &doc["packets"][0];
        assert_eq!(p["conflicts"][0]["callers"], serde_json::json!([]), "{p}");
        assert_eq!(p["trimmed"]["callers"], 1, "{p}");
        assert_eq!(p["conflicts"][0]["ours"], c["ours"]);
    }
    let out = r.yonk(&["conflicts", "src/app.py", "--max-bytes", "1"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("called by"), "{text}");
    assert!(text.contains("trimmed to fit: 1 caller(s)"), "{text}");
    assert_eq!(r.packet().unwrap(), packet);
    // A budget the packet fits changes nothing.
    let out = r.yonk(&["conflicts", "--json", "--max-bytes", "1000000"]);
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["packets"][0]["conflicts"], packet["conflicts"]);
}

#[test]
fn the_driver_trims_a_packet_to_the_default_budget() {
    // Many callers of `total`: the written packet keeps under the default
    // budget by dropping callers, and says how many.
    let r = Repo::new();
    let callers: String = (0..400)
        .map(|n| {
            format!(
                "\n\ndef use_{n}(xs):\n    return total(xs) + {n} # {}\n",
                "x".repeat(40)
            )
        })
        .collect();
    let base = format!("{PY}{callers}");
    r.write("src/app.py", &base);
    r.commit("many callers");
    let ours = base.replacen("sum(xs)", "sum(xs) + 2", 1);
    let theirs = base.replacen("sum(xs)", "sum(xs) + 1", 1);
    assert!(!r.merge(&ours, &theirs), "the merge must conflict");
    let text = r.read(PACKET);
    let packet: Value = serde_json::from_str(&text).expect("valid JSON");
    assert!(text.len() <= 32 * 1024, "{} bytes", text.len());
    let kept = packet["conflicts"][0]["callers"].as_array().unwrap().len();
    let dropped = packet["trimmed"]["callers"].as_u64().unwrap() as usize;
    assert!(kept > 0 && dropped > 0, "kept {kept}, dropped {dropped}");
    assert_eq!(kept + dropped, 400);
}

// ---------------------------------------------------------------------------
// bead yonk-tcnl: the driver fills `conflicts[].findings` with real content.

#[test]
fn a_signature_change_in_a_conflicted_function_fills_its_findings() {
    // Ours adds a required parameter to `total`; theirs edits `total`'s body
    // (so `total` conflicts) and adds `report`, which calls `total` with the
    // old single argument. Resolving the conflict to ours breaks `report`.
    let r = Repo::new();
    let ours = PY.replace(
        "def total(xs):\n    return sum(xs)\n",
        "def total(xs, start):\n    return sum(xs) + start\n",
    );
    let theirs = format!(
        "{}\n\ndef report(xs):\n    return 'total: ' + str(total(xs))\n",
        PY.replace("sum(xs)", "sum(xs) + 1")
    );
    assert!(!r.merge(&ours, &theirs), "the merge must conflict");
    // The conflict stays a conflict: both sides' `total` are in the file.
    let file = r.read("src/app.py");
    assert_eq!(opening_markers(&file).len(), 1, "{file}");
    assert!(file.contains("def total(xs, start):") && file.contains("sum(xs) + 1"));

    let packet = r.packet().expect("a packet");
    let conflicts = packet["conflicts"].as_array().unwrap();
    assert_eq!(conflicts.len(), 1, "{packet}");
    let c = &conflicts[0];
    assert_eq!(c["entity"], "total", "{packet}");
    assert_eq!(c["callers"][0]["name"], "report", "{packet}");

    // The arity finding: real content, attached to `total`, not file-level.
    let findings = c["findings"].as_array().unwrap();
    let arity: Vec<&Value> = findings
        .iter()
        .filter(|f| f["kind"] == "arity-mismatch")
        .collect();
    assert_eq!(arity.len(), 1, "{packet}");
    let f = arity[0];
    assert_eq!(f["symbol"], "total", "{f}");
    assert_eq!(f["side"], "ours", "{f}");
    let message = f["message"].as_str().unwrap();
    assert!(
        message.contains("`total`") && message.contains("2 arguments"),
        "{message}"
    );
    assert!(message.contains("1 call with 1 argument"), "{message}");
    // Both sides edited `total`: that finding is there too.
    assert!(
        findings
            .iter()
            .any(|f| f["kind"] == "both-edited" && f["symbol"] == "total"),
        "{packet}"
    );
    // Every finding has its fields filled.
    for f in findings {
        for key in ["kind", "symbol", "message"] {
            assert!(!f[key].as_str().unwrap_or("").is_empty(), "{key}: {f}");
        }
    }
    assert_eq!(packet["findings"], serde_json::json!([]), "{packet}");
    assert_eq!(packet["trimmed"]["findings"], 0);

    // `yonk conflicts` shows the finding under the entity; --json carries
    // the same entries.
    let out = r.yonk(&["conflicts", "src/app.py"]);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("function total\n  called by: report\n  findings\n"),
        "{text}"
    );
    assert!(
        text.contains(&format!("    arity-mismatch total (ours): {message}\n")),
        "{text}"
    );
    let out = r.yonk(&["conflicts", "--json"]);
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["packets"][0]["conflicts"], packet["conflicts"], "{doc}");
}

#[test]
fn a_body_only_conflict_has_no_arity_finding() {
    // The control: both sides edit `total`'s body, no signature changes, so
    // no arity finding is invented.
    let r = Repo::new();
    let (base, ours, theirs) = with_caller();
    r.write("src/app.py", &base);
    r.commit("add report");
    assert!(!r.merge(&ours, &theirs), "the merge must conflict");
    let packet = r.packet().expect("a packet");
    let findings = packet["conflicts"][0]["findings"].as_array().unwrap();
    assert!(
        findings.iter().all(|f| f["kind"] != "arity-mismatch"),
        "{packet}"
    );
}

/// The packet file is yonk-core's packet (bead yonk-flpf): read as a
/// `yonk_core::packet::Packet`, it equals what `packet::build` makes from
/// the same merge, callers, findings and both sides' intent included.
#[test]
fn the_packet_file_is_the_core_packet_of_the_merge() {
    let base = format!("{PY}\n\ndef report(xs):\n    return total(xs) * 2\n");
    let r = Repo::new();
    r.write("src/app.py", &base);
    r.commit("add report");
    let ours = base.replace("sum(xs)", "sum(xs) + 2");
    let theirs = base.replace("sum(xs)", "sum(xs) + 1");
    assert!(!r.merge(&ours, &theirs), "the merge must conflict");

    let text = std::fs::read_to_string(r.path().join(PACKET)).expect("a packet");
    let got: yonk_core::packet::Packet =
        serde_json::from_str(&text).expect("the packet file is a yonk-core packet");
    let merged = r.read("src/app.py");
    let input = yonk_core::packet::PacketInput {
        path: "src/app.py",
        base: &base,
        ours: &ours,
        theirs: &theirs,
        merged: &merged,
        marker_size: 7,
    };
    let intent = yonk_core::packet::Intent {
        ours: Some("ours".into()),
        theirs: Some("theirs".into()),
    };
    let want = yonk_core::packet::Packet {
        version: 2,
        ..yonk_core::packet::build(&input, intent)
    };
    assert_eq!(got, want, "{text}");
    let callers: Vec<&str> = got.conflicts[0]
        .callers
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(callers, ["report"]);

    // `yonk conflicts` reads the same file, callers included.
    let out = r.yonk(&["conflicts", "--json"]);
    assert!(out.status.success());
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    let p = &doc["packets"][0];
    assert_eq!(p["conflicts"][0]["callers"][0]["name"], "report");
    assert_eq!(p["intent"]["theirs"], "theirs");
    assert_eq!(p["entities"][0]["name"], "total");
}

// ---------------------------------------------------------------------------
// bead yonk-36o8: `merge_cmd::annotate` reads the built packet in place
// instead of cloning it to drop loose blocks. A file with both an entity
// conflict and a loose top-level conflict must keep git's plain marker on
// the loose block, name the entity on the other, and still write every
// block (loose included) into the packet.

/// Both sides change `total`, and both append a different top-level line.
fn entity_and_loose() -> (String, String) {
    let (ours, theirs) = conflicting();
    (
        format!("{ours}\nprint(2)\n"),
        format!("{theirs}\nprint(1)\n"),
    )
}

#[test]
fn a_loose_block_keeps_gits_marker_next_to_a_named_entity_block() {
    let r = Repo::new();
    let (ours, theirs) = entity_and_loose();
    let (out, text) = r.driver(&ours, &theirs);
    assert_eq!(out.status.code(), Some(1), "{text}");

    // Byte for byte: only the entity block's opening marker is annotated;
    // the loose block keeps exactly the marker `git merge` writes.
    let expected = format!(
        "def total(xs):\n\
         <<<<<<< ours (yonk: total, {PACKET})\n    return sum(xs) + 2\n=======\n    return sum(xs) + 1\n>>>>>>> theirs\n\
         \n\n\
         def greet(name):\n    return 'hi ' + name\n\
         \n\
         <<<<<<< ours\nprint(2)\n=======\nprint(1)\n>>>>>>> theirs\n"
    );
    assert_eq!(text, expected);

    // The packet still carries both blocks, the loose one unnamed: it was
    // not filtered to annotate the markers.
    let packet = r.packet().expect("packet written");
    let conflicts = packet["conflicts"].as_array().unwrap();
    let blocks: Vec<(Option<&str>, &Value)> = conflicts
        .iter()
        .map(|c| (c["entity"].as_str(), &c["lines"]))
        .collect();
    assert_eq!(
        blocks,
        [
            (Some("total"), &serde_json::json!([2])),
            (None, &serde_json::json!([12])),
        ],
        "{packet}"
    );
    assert_eq!(conflicts[1]["kind"], "lines", "{packet}");
}
