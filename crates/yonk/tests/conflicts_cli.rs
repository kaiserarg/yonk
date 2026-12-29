//! Conflict packets and `yonk conflicts` (bead yonk-dff.3.2): run the built
//! binary as git's merge driver in a temp repo, then list, filter and clean
//! up the packets. Local git only.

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
            dir: TempDir::new("conflicts-cli"),
        };
        r.git(&["init", "-q", "-b", "main"]);
        let driver = format!(
            "'{}' merge --marker-size %L %O %A %B %P",
            env!("CARGO_BIN_EXE_yonk")
        );
        r.git(&["config", "merge.yonk.driver", &driver]);
        r.write(".gitattributes", "*.py merge=yonk\n");
        r.write("src/app.py", PY);
        r.write("notes.txt", "hello\n");
        r.commit("base");
        r
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn cmd(&self, program: &str, dir: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(self.path().join(dir))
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
        self.cmd("git", "")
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

    fn yonk_in(&self, dir: &str, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"), dir)
            .args(args)
            .output()
            .unwrap()
    }

    fn yonk(&self, args: &[&str]) -> String {
        let out = self.yonk_in("", args);
        assert_eq!(
            out.status.code(),
            Some(0),
            "yonk {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.yonk(args)).unwrap()
    }

    /// Both branches change `total` (and `notes.txt`, which git merges);
    /// `greet` only on ours. The merge stops with both files conflicted.
    fn conflicted() -> Self {
        let r = Repo::new();
        r.git(&["checkout", "-q", "-b", "other"]);
        r.write("src/app.py", &PY.replace("sum(xs)", "sum(xs) + 1"));
        r.write("notes.txt", "theirs\n");
        r.commit("theirs: count one more");
        r.git(&["checkout", "-q", "main"]);
        r.write(
            "src/app.py",
            &PY.replace("sum(xs)", "sum(xs) + 2")
                .replace("'hi '", "'hello '"),
        );
        r.write("notes.txt", "ours\n");
        r.commit("ours: count two more");
        let merge = r.git_out(&["merge", "-q", "other"]);
        assert!(!merge.status.success(), "the merge must conflict");
        r
    }

    fn packet_exists(&self) -> bool {
        self.path().join(PACKET).exists()
    }
}

#[test]
fn conflicted_merge_writes_a_packet_and_resolving_removes_it() {
    let r = Repo::conflicted();
    assert!(r.packet_exists(), "no packet at {PACKET}");
    // Only files yonk merges get packets (notes.txt went to git's own merge).
    assert!(!r.path().join(".git/yonk/conflicts/notes.txt.json").exists());

    let doc = r.json(&["conflicts", "--json"]);
    assert_eq!(doc["schema"], "yonk/conflicts");
    assert_eq!(doc["removed"], 0);
    let packets = doc["packets"].as_array().unwrap();
    assert_eq!(packets.len(), 1, "{doc}");
    let p = &packets[0];
    assert_eq!(p["path"], "src/app.py");
    assert_eq!(p["packet_file"], PACKET);
    assert_eq!(p["marker_size"], 7);
    assert_eq!(p["intent"]["ours"], "ours: count two more");
    assert_eq!(p["intent"]["theirs"], "theirs: count one more");
    let names: Vec<&str> = p["entities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["total"], "{p}");
    assert_eq!(p["entities"][0]["ours"], "modified");
    let hunks = p["hunks"].as_array().unwrap();
    assert_eq!(hunks.len(), 1, "{p}");
    assert!(hunks[0]["ours"].as_str().unwrap().contains("sum(xs) + 2"));
    assert!(hunks[0]["theirs"].as_str().unwrap().contains("sum(xs) + 1"));
    // The block's line points at the opening marker in the work tree file.
    let line = hunks[0]["line"].as_u64().unwrap() as usize;
    let file = r.read("src/app.py");
    assert!(file.lines().nth(line - 1).unwrap().starts_with("<<<<<<<"));

    let text = r.yonk(&["conflicts"]);
    assert!(text.starts_with("src/app.py  (1 block(s)"), "{text}");
    assert!(text.contains("function total"), "{text}");

    // --dry-run lists the resolved file as gone but keeps its packet.
    r.write("src/app.py", &PY.replace("sum(xs)", "sum(xs) + 3"));
    let doc = r.json(&["--dry-run", "conflicts", "--json"]);
    assert_eq!(doc["packets"].as_array().unwrap().len(), 0);
    assert_eq!(doc["removed"], 1);
    assert!(r.packet_exists());

    // Resolved and re-run: the packet is gone, with its empty directories.
    let doc = r.json(&["conflicts", "--json"]);
    assert_eq!(doc["packets"].as_array().unwrap().len(), 0);
    assert_eq!(doc["removed"], 1);
    assert!(!r.packet_exists());
    assert!(!r.path().join(".git/yonk/conflicts/src").exists());
    assert_eq!(r.yonk(&["conflicts"]), "no open conflicts\n");
}

#[test]
fn filters_by_path_from_a_subdirectory() {
    let r = Repo::conflicted();
    let n = |dir: &str, args: &[&str]| {
        let out = r.yonk_in(dir, args);
        assert!(out.status.success(), "{args:?}");
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
        doc["packets"].as_array().unwrap().len()
    };
    assert_eq!(n("", &["conflicts", "--json", "src"]), 1);
    assert_eq!(n("", &["conflicts", "--json", "src/app.py"]), 1);
    assert_eq!(n("", &["conflicts", "--json", "notes.txt"]), 0);
    assert_eq!(n("", &["conflicts", "--json", "sr"]), 0);
    assert_eq!(n("src", &["conflicts", "--json", "."]), 1);
    assert_eq!(n("src", &["conflicts", "--json", "app.py"]), 1);
    assert_eq!(n("src", &["conflicts", "--json", "../notes.txt"]), 0);
    let out = r.yonk_in("", &["conflicts", "--json", "../x"]);
    assert_eq!(out.status.code(), Some(2));
}

/// Run the driver by hand, as git would, on copies of base/ours/theirs.
fn run_driver(r: &Repo, ours: &str, theirs: &str) -> (Output, String) {
    r.write("m/base.py", PY);
    r.write("m/ours.py", ours);
    r.write("m/theirs.py", theirs);
    let out = r.yonk_in(
        "",
        &[
            "merge",
            "--marker-size",
            "7",
            "m/base.py",
            "m/ours.py",
            "m/theirs.py",
            "src/app.py",
        ],
    );
    (out, r.read("m/ours.py"))
}

#[test]
fn a_clean_merge_of_the_path_removes_its_packet() {
    let r = Repo::conflicted();
    assert!(r.packet_exists());
    let (out, _) = run_driver(
        &r,
        &PY.replace("sum(xs)", "sum(xs) + 2"),
        &PY.replace("'hi '", "'hey '"),
    );
    assert_eq!(out.status.code(), Some(0));
    assert!(!r.packet_exists());
}

#[test]
fn a_packet_write_failure_never_changes_the_merge() {
    let ours = PY.replace("sum(xs)", "sum(xs) + 2");
    let theirs = PY.replace("sum(xs)", "sum(xs) + 1");

    let good = Repo::new();
    let (good_out, good_text) = run_driver(&good, &ours, &theirs);
    assert_eq!(good_out.status.code(), Some(1));
    assert!(good.packet_exists());

    // A file where the packet directory should be: the write must fail.
    let bad = Repo::new();
    bad.write(".git/yonk/conflicts", "not a directory\n");
    let (bad_out, bad_text) = run_driver(&bad, &ours, &theirs);
    assert_eq!(bad_out.status.code(), good_out.status.code());
    assert_eq!(bad_text, good_text);
    assert!(good_text.contains("<<<<<<<"), "{good_text}");
    let stderr = String::from_utf8_lossy(&bad_out.stderr);
    assert!(
        stderr.contains("could not write conflict packet"),
        "{stderr}"
    );
    assert!(!bad.packet_exists());

    // An unreadable packet is skipped, not an error.
    good.write(PACKET, "{ not json");
    let doc = good.json(&["conflicts", "--json"]);
    assert_eq!(doc["packets"].as_array().unwrap().len(), 0);
}

#[test]
fn no_packet_without_a_repo_path_or_with_output() {
    let r = Repo::new();
    let ours = PY.replace("sum(xs)", "sum(xs) + 2");
    let theirs = PY.replace("sum(xs)", "sum(xs) + 1");
    r.write("m/base.py", PY);
    r.write("m/ours.py", &ours);
    r.write("m/theirs.py", &theirs);
    // jj's form (`--output`) and a bare three-file merge write no packet.
    for args in [
        &[
            "merge",
            "-o",
            "m/out.py",
            "m/base.py",
            "m/ours.py",
            "m/theirs.py",
            "src/app.py",
        ][..],
        &["merge", "m/base.py", "m/ours.py", "m/theirs.py"],
    ] {
        let out = r.yonk_in("", args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
    }
    assert!(!r.path().join(".git/yonk/conflicts").exists());
}

// ---------------------------------------------------------------------------
// bead yonk-dff.26: list, show one, --json, empty, outside a repo.

#[test]
fn a_path_shows_its_packet_in_full() {
    let r = Repo::conflicted();
    let text = r.yonk(&["conflicts", "src/app.py"]);
    assert!(
        text.starts_with(&format!("src/app.py  (packet {PACKET})\n")),
        "{text}"
    );
    assert!(text.contains("  ours:   ours: count two more\n"), "{text}");
    assert!(
        text.contains("  theirs: theirs: count one more\n"),
        "{text}"
    );
    assert!(
        text.contains("  function total  ours: modified, theirs: modified\n"),
        "{text}"
    );
    assert!(text.contains("block 1 at line "), "{text}");
    assert!(text.contains("    return sum(xs) + 2\n"), "{text}");
    assert!(text.contains("    return sum(xs) + 1\n"), "{text}");
    // The list stays one summary per file, without the blocks' text.
    let list = r.yonk(&["conflicts"]);
    assert!(!list.contains("block 1"), "{list}");
    // A path with no open packet shows nothing to fix.
    assert_eq!(r.yonk(&["conflicts", "notes.txt"]), "no open conflicts\n");
}

#[test]
fn no_packets_is_an_empty_list() {
    let r = Repo::new();
    assert_eq!(r.yonk(&["conflicts"]), "no open conflicts\n");
    let doc = r.json(&["conflicts", "--json"]);
    assert_eq!(doc["schema"], "yonk/conflicts");
    assert_eq!(doc["packets"], serde_json::json!([]));
    assert_eq!(doc["removed"], 0);
}

#[test]
fn outside_a_repo_is_an_error_not_a_panic() {
    let dir = TempDir::new("conflicts-norepo");
    for args in [
        &["conflicts"][..],
        &["conflicts", "--json"],
        &["conflicts", "a.py"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
            .current_dir(dir.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_CEILING_DIRECTORIES", dir.path().parent().unwrap())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("not inside a git work tree"), "{err}");
        assert!(!err.contains("panicked"), "{err}");
    }
}

/// A packet in yonk-core's format (`yonk_core::packet`), as the merge
/// driver writes it once it builds packets in core.
#[test]
fn core_format_packets_are_listed_and_shown() {
    let r = Repo::conflicted();
    let core = serde_json::json!({
        "version": 1,
        "path": "src/app.py",
        "language": "python",
        "marker_size": 7,
        "intent": { "ours": "ours: count two more", "theirs": null },
        "conflicts": [
            {
                "entity": "total", "kind": "function", "lines": [1],
                "base": "def total(xs):\n    return sum(xs)\n",
                "ours": "def total(xs):\n    return sum(xs) + 2\n",
                "theirs": "def total(xs):\n    return sum(xs) + 1\n",
                "callers": [], "findings": []
            },
            {
                "entity": "helper", "kind": "function", "lines": [],
                "base": null, "ours": "def helper():\n    pass\n", "theirs": null
            },
            {
                "entity": null, "kind": "lines", "lines": [],
                "base": null, "ours": "x = 1\n", "theirs": "x = 2\n"
            }
        ],
        "findings": [],
        "trimmed": { "callers": 0, "findings": 0 }
    });
    r.write(PACKET, &serde_json::to_string_pretty(&core).unwrap());

    let doc = r.json(&["conflicts", "--json"]);
    let packets = doc["packets"].as_array().unwrap();
    assert_eq!(packets.len(), 1, "{doc}");
    let p = &packets[0];
    assert_eq!(p["path"], "src/app.py");
    assert_eq!(p["packet_file"], PACKET);
    assert_eq!(p["intent"]["theirs"], Value::Null);
    // Named entries are entities, with each side's change; loose lines are not.
    let ents: Vec<(&str, &str, &str, &str)> = p["entities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["kind"].as_str().unwrap(),
                e["name"].as_str().unwrap(),
                e["ours"].as_str().unwrap(),
                e["theirs"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        ents,
        [
            ("function", "total", "modified", "modified"),
            ("function", "helper", "added", "absent"),
        ]
    );
    // The blocks come from the conflicted file in the work tree.
    let hunks = p["hunks"].as_array().unwrap();
    assert_eq!(hunks.len(), 1, "{p}");
    assert!(hunks[0]["ours"].as_str().unwrap().contains("sum(xs) + 2"));

    let list = r.yonk(&["conflicts"]);
    assert!(list.starts_with("src/app.py  (1 block(s)"), "{list}");
    assert!(
        list.contains("function helper  ours: added, theirs: absent"),
        "{list}"
    );
    let show = r.yonk(&["conflicts", "src"]);
    assert!(show.contains("  theirs: (unknown)\n"), "{show}");
    assert!(show.contains("block 1 at line "), "{show}");

    // Resolving the file removes a core packet too.
    r.write("src/app.py", PY);
    let doc = r.json(&["conflicts", "--json"]);
    assert_eq!(doc["removed"], 1);
    assert!(!r.packet_exists());
}

// ---------------------------------------------------------------------------
// bead yonk-7i4q: `packet_file` in --json is relative to the repository root.

#[test]
fn json_packet_file_is_relative_to_the_repository_root_from_any_directory() {
    let r = Repo::conflicted();
    for dir in ["", "src"] {
        let out = r.yonk_in(dir, &["conflicts", "--json"]);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{dir:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
        let packets = doc["packets"].as_array().unwrap();
        assert_eq!(packets.len(), 1, "{dir:?}: {doc}");
        assert_eq!(packets[0]["path"], "src/app.py", "{dir:?}");
        assert_eq!(packets[0]["packet_file"], PACKET, "from {dir:?}");
    }
}
