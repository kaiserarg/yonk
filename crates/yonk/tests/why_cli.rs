//! `yonk why [<path>...]` (bead yonk-dff.23): run the built binary in a temp
//! repo whose merge stopped with conflicts. Local git only.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const PY: &str =
    "def total(xs):\n    return sum(xs)\n\n\ndef greet(name):\n    return 'hi ' + name\n";

/// A temp repo, removed on drop.
struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-why-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir.canonicalize().unwrap());
        r.git(&["init", "-q", "-b", "main"]);
        // Route Python files to the yonk driver (the built binary).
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
        &self.0
    }

    fn git_out(&self, args: &[&str]) -> Output {
        Command::new("git")
            .args(args)
            .current_dir(self.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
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

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    /// `yonk args` from `dir` (relative to the repo root).
    fn yonk_in(&self, dir: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(self.path().join(dir))
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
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

    /// Both branches change `total` and `notes.txt`; `greet` only on one
    /// side. The merge stops with both files conflicted.
    fn conflicted(name: &str) -> Self {
        let r = Repo::new(name);
        r.git(&["checkout", "-q", "-b", "other"]);
        r.write("src/app.py", &PY.replace("sum(xs)", "sum(xs) + 1"));
        r.write("notes.txt", "theirs\n");
        r.commit("theirs");
        r.git(&["checkout", "-q", "main"]);
        r.write(
            "src/app.py",
            &PY.replace("sum(xs)", "sum(xs) + 2")
                .replace("'hi '", "'hello '"),
        );
        r.write("notes.txt", "ours\n");
        r.commit("ours");
        let merge = r.git_out(&["merge", "-q", "other"]);
        assert!(!merge.status.success(), "the merge must conflict");
        r
    }
}

#[test]
fn reports_same_entity_and_unsupported() {
    let r = Repo::conflicted("report");
    let out = r.yonk(&["why"]);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert!(
        lines[0].starts_with("notes.txt  unsupported_file  .txt  next: "),
        "{out}"
    );
    assert!(lines[0].contains("edit by hand"), "{out}");
    assert!(
        lines[1].starts_with("src/app.py  same_entity_both_sides  total  next: "),
        "{out}"
    );
    // Bead yonk-7btj: `yonk merge` wrote a conflict packet, so the step
    // points to `yonk conflicts <path>`, and that command shows it.
    assert!(
        lines[1].contains("`yonk conflicts src/app.py`, then edit by hand"),
        "{out}"
    );
    let packet = r.yonk(&["conflicts", "src/app.py"]);
    assert!(packet.contains("total"), "{packet}");
    assert!(packet.contains("sum(xs) + 2"), "{packet}");

    // Given paths filter; from a subdirectory, paths are relative to it.
    let one = r.yonk(&["why", "notes.txt"]);
    assert_eq!(one.lines().count(), 1, "{one}");
    let sub = r.yonk_in("src", &["why", "."]);
    assert_eq!(sub.status.code(), Some(0));
    let sub = String::from_utf8_lossy(&sub.stdout);
    assert_eq!(sub.lines().count(), 1, "{sub}");
    assert!(
        sub.starts_with("app.py  same_entity_both_sides  total"),
        "{sub}"
    );
    assert!(sub.contains("`yonk conflicts app.py`"), "{sub}");
    let from_sub = r.yonk_in("src", &["conflicts", "app.py"]);
    assert_eq!(from_sub.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&from_sub.stdout).contains("total"));

    // Without a packet (merged by an older yonk, or removed), the step falls
    // back to comparing both sides with `yonk show`, which works too.
    let packet_file = r.path().join(".git/yonk/conflicts/src/app.py.json");
    assert!(packet_file.is_file(), "{}", packet_file.display());
    std::fs::remove_file(&packet_file).unwrap();
    let out = r.yonk(&["why", "src/app.py"]);
    assert!(
        out.contains("`yonk show src/app.py::total --rev :2`"),
        "{out}"
    );
    assert!(!out.contains("yonk conflicts"), "{out}");
    let ours = r.yonk(&["show", "src/app.py::total", "--rev", ":2"]);
    assert!(ours.contains("sum(xs) + 2"), "{ours}");
}

/// Bead yonk-onhw: once the markers are gone from the work tree (resolved
/// by hand but not yet staged), the leftover packet is stale and
/// `yonk conflicts` has nothing to show, so `yonk why` does not suggest it.
#[test]
fn stale_packet_is_not_suggested() {
    let r = Repo::conflicted("stale");
    let packet_file = r.path().join(".git/yonk/conflicts/src/app.py.json");
    assert!(packet_file.is_file(), "{}", packet_file.display());
    let out = r.yonk(&["why", "src/app.py"]);
    assert!(out.contains("`yonk conflicts src/app.py`"), "{out}");

    r.write(
        "src/app.py",
        &PY.replace("sum(xs)", "sum(xs) + 3")
            .replace("'hi '", "'hello '"),
    );
    let out = r.yonk(&["why", "src/app.py"]);
    assert!(out.starts_with("src/app.py  "), "{out}");
    assert!(!out.contains("yonk conflicts"), "{out}");
    // `yonk why` stays read-only: the stale packet is left for
    // `yonk conflicts` to clean up.
    assert!(packet_file.is_file());

    // The markers come back (e.g. `git checkout -m`): the hint returns.
    r.git(&["checkout", "-m", "--", "src/app.py"]);
    let out = r.yonk(&["why", "src/app.py"]);
    assert!(out.contains("`yonk conflicts src/app.py`"), "{out}");
}

#[test]
fn json_envelope_and_schema() {
    let r = Repo::conflicted("json");
    let doc: Value = serde_json::from_str(&r.yonk(&["why", "--json"])).unwrap();
    assert_eq!(doc["schema"], "yonk/why");
    assert_eq!(doc["schema_version"], 1);

    let schema_path = test_support::manifest_dir().join("../../schemas/why.schema.json");
    let schema: Value =
        serde_json::from_str(&std::fs::read_to_string(schema_path).unwrap()).unwrap();
    // Top level: exactly the schema's required keys.
    let keys = |v: &Value| {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    let required = |v: &Value| {
        let mut k: Vec<String> = v["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_string())
            .collect();
        k.sort();
        k
    };
    assert_eq!(keys(&doc), required(&schema));
    let item = &schema["properties"]["files"]["items"];
    let reasons = item["properties"]["reason"]["enum"].as_array().unwrap();
    let files = doc["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    for f in files {
        assert_eq!(keys(f), required(item), "{f}");
        assert!(reasons.contains(&f["reason"]), "{f}");
        assert!(f["next"].as_str().is_some_and(|s| !s.is_empty()), "{f}");
    }
    let app = &files[1];
    assert_eq!(app["path"], "src/app.py");
    assert_eq!(app["reason"], "same_entity_both_sides");
    assert_eq!(app["entity"], "total");
    assert_eq!(app["routed"], true);
    let notes = &files[0];
    assert_eq!(notes["reason"], "unsupported_file");
    assert_eq!(notes["detail"], ".txt");
    assert_eq!(notes["entity"], Value::Null);
    assert_eq!(notes["routed"], false);
}

#[test]
fn no_conflicts_prints_nothing_and_exits_0() {
    let r = Repo::new("clean");
    assert_eq!(r.yonk(&["why"]), "");
    let doc: Value = serde_json::from_str(&r.yonk(&["why", "--json"])).unwrap();
    assert_eq!(doc["schema"], "yonk/why");
    assert_eq!(doc["files"], serde_json::json!([]));
    // A path that is not conflicted is not reported either.
    let r = Repo::conflicted("filtered");
    assert_eq!(r.yonk(&["why", "README.md"]), "");
}

/// Bead yonk-cw70: a file Yonk's lines would route, but whose merge the
/// repo's own kept driver (`merge=<custom>`) decides, is `repo_attribute`
/// with the setting, not "run `yonk setup`" (setup keeps that line).
#[test]
fn kept_repo_driver_is_repo_attribute() {
    let r = Repo::new("kept");
    // A custom driver that always leaves the file conflicted.
    r.git(&["config", "merge.mydriver.driver", "false"]);
    r.write(
        ".gitattributes",
        "*.py merge=yonk\nsrc/legacy.py merge=mydriver\n",
    );
    r.write("src/legacy.py", "x = 1\n");
    r.write("src/plain.py", "y = 1\n");
    r.commit("drivers");
    r.git(&["checkout", "-q", "-b", "other"]);
    r.write("src/legacy.py", "x = 2\n");
    r.write("src/plain.py", "y = 2\n");
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write("src/legacy.py", "x = 3\n");
    r.write("src/plain.py", "y = 3\n");
    // plain.py: not routed anywhere, so `yonk setup` is still the advice.
    r.write(
        ".gitattributes",
        "src/app.py merge=yonk\nsrc/legacy.py merge=mydriver\n",
    );
    r.commit("ours");
    let merge = r.git_out(&["merge", "-q", "other"]);
    assert!(!merge.status.success(), "the merge must conflict");

    let out = r.yonk(&["why"]);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert!(
        lines[0].starts_with("src/legacy.py  repo_attribute  merge=mydriver  next: "),
        "{out}"
    );
    assert!(lines[0].contains("`merge=mydriver`"), "{out}");
    assert!(!lines[0].contains("yonk setup"), "{out}");
    assert!(
        lines[1].starts_with("src/plain.py  unsupported_file  .py  next: "),
        "{out}"
    );
    assert!(lines[1].contains("yonk setup"), "{out}");

    let doc: Value = serde_json::from_str(&r.yonk(&["why", "--json"])).unwrap();
    let legacy = &doc["files"][0];
    assert_eq!(legacy["path"], "src/legacy.py");
    assert_eq!(legacy["reason"], "repo_attribute");
    assert_eq!(legacy["detail"], "merge=mydriver");
    assert_eq!(legacy["routed"], false);
    let schema_path = test_support::manifest_dir().join("../../schemas/why.schema.json");
    let schema: Value =
        serde_json::from_str(&std::fs::read_to_string(schema_path).unwrap()).unwrap();
    let reasons = schema["properties"]["files"]["items"]["properties"]["reason"]["enum"]
        .as_array()
        .unwrap();
    assert!(reasons.contains(&legacy["reason"]), "{legacy}");
}

/// Bead yonk-uczi: git's built-in `-merge` (or `binary`) from a file git
/// reads after the root `.gitattributes` (a deeper `.gitattributes`, or
/// `info/attributes`) beats Yonk's root lines, so `yonk setup` cannot help:
/// `repo_attribute` with the setting, and the next step names the file. The
/// same `-merge` in the root file is `repo_attribute` too since yonk-9m6a
/// (`yonk setup` keeps it: the repo asked for the conflict), with no file
/// named and no "run `yonk setup`".
#[test]
fn deeper_builtin_setting_is_repo_attribute() {
    let r = Repo::new("deeper");
    r.write(
        ".gitattributes",
        "*.py merge=yonk\nsrc/root_unset.py -merge\n",
    );
    r.write("src/vendor/.gitattributes", "*.py -merge\n");
    // A deeper file that sets nothing for these paths changes nothing.
    r.write("src/.gitattributes", "*.js -merge\nplain.py diff\n");
    let files = [
        "src/vendor/lib/deep.py",
        "src/info.py",
        "src/root_unset.py",
        "src/plain.py",
    ];
    for f in files {
        r.write(f, "x = 1\n");
    }
    r.commit("attrs");
    r.git(&["checkout", "-q", "-b", "other"]);
    for f in files {
        r.write(f, "x = 2\n");
    }
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    for f in files {
        r.write(f, "x = 3\n");
    }
    // Ours: root lines no longer route these files, as if setup was never
    // run; the deeper file and info/attributes still set `merge`.
    r.write(".gitattributes", "src/root_unset.py -merge\n");
    r.commit("ours");
    let info = r.path().join(".git/info/attributes");
    std::fs::create_dir_all(info.parent().unwrap()).unwrap();
    std::fs::write(&info, "src/info.py binary\n").unwrap();
    let merge = r.git_out(&["merge", "-q", "other"]);
    assert!(!merge.status.success(), "the merge must conflict");

    let out = r.yonk(&["why"]);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{out}");
    // Sorted by path.
    assert!(
        lines[0].starts_with("src/info.py  repo_attribute  -merge  next: "),
        "{out}"
    );
    assert!(lines[0].contains("`.git/info/attributes`"), "{out}");
    assert!(
        lines[1].starts_with("src/plain.py  unsupported_file  .py  next: "),
        "{out}"
    );
    assert!(lines[1].contains("yonk setup"), "{out}");
    assert!(
        lines[2].starts_with("src/root_unset.py  repo_attribute  -merge  next: "),
        "{out}"
    );
    assert!(lines[2].contains("asks git to always conflict"), "{out}");
    assert!(!lines[2].contains("yonk setup"), "{out}");
    assert!(
        lines[3].starts_with("src/vendor/lib/deep.py  repo_attribute  -merge  next: "),
        "{out}"
    );
    assert!(
        lines[3].contains("`-merge` in `src/vendor/.gitattributes`"),
        "{out}"
    );
    assert!(!lines[3].contains("yonk setup"), "{out}");

    // From a subdirectory, the deciding file is relative to it too.
    let sub = r.yonk_in("src/vendor", &["why"]);
    assert_eq!(sub.status.code(), Some(0));
    let sub = String::from_utf8_lossy(&sub.stdout);
    let deep = sub.lines().find(|l| l.starts_with("lib/deep.py")).unwrap();
    assert!(deep.contains("in `.gitattributes`"), "{sub}");
    let info_line = sub
        .lines()
        .find(|l| l.starts_with("../../src/info.py"))
        .unwrap();
    assert!(info_line.contains("`../../.git/info/attributes`"), "{sub}");

    let doc: Value = serde_json::from_str(&r.yonk(&["why", "--json"])).unwrap();
    let deep = &doc["files"][3];
    assert_eq!(deep["path"], "src/vendor/lib/deep.py");
    assert_eq!(deep["reason"], "repo_attribute");
    assert_eq!(deep["detail"], "-merge");
    assert_eq!(deep["routed"], false);
    assert_eq!(doc["files"][0]["detail"], "-merge");
}

/// Bead yonk-3whs: a routed file yonk merges by lines (`.txt`) and a
/// non-lockfile structured clash (`.json`) also get conflict packets, so
/// their steps point to `yonk conflicts <path>`, which shows the blocks.
#[test]
fn line_merged_and_structured_clashes_point_to_yonk_conflicts() {
    let r = Repo::new("routed");
    r.write(
        ".gitattributes",
        "*.py merge=yonk\n*.txt merge=yonk\n*.json merge=yonk\n",
    );
    r.write(
        "conf/app.json",
        "{\n  \"name\": \"base\",\n  \"port\": 1\n}\n",
    );
    r.commit("route");
    r.git(&["checkout", "-q", "-b", "other"]);
    r.write("notes.txt", "theirs\n");
    r.write(
        "conf/app.json",
        "{\n  \"name\": \"theirs\",\n  \"port\": 1\n}\n",
    );
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write("notes.txt", "ours\n");
    r.write(
        "conf/app.json",
        "{\n  \"name\": \"ours\",\n  \"port\": 1\n}\n",
    );
    r.commit("ours");
    let merge = r.git_out(&["merge", "-q", "other"]);
    assert!(!merge.status.success(), "the merge must conflict");

    let out = r.yonk(&["why"]);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert!(
        lines[0].starts_with("conf/app.json  structured_clash  "),
        "{out}"
    );
    assert!(
        lines[0].contains("read the blocks with `yonk conflicts conf/app.json`, then edit by hand"),
        "{out}"
    );
    assert!(
        lines[1].starts_with("notes.txt  unsupported_file  .txt  next: "),
        "{out}"
    );
    assert!(
        lines[1].contains("so it merged lines: read the blocks with `yonk conflicts notes.txt`"),
        "{out}"
    );
    let doc: Value = serde_json::from_str(&r.yonk(&["why", "--json"])).unwrap();
    assert_eq!(doc["files"][1]["routed"], true, "{doc}");
    // The hinted command works and shows each side.
    let notes = r.yonk(&["conflicts", "notes.txt"]);
    assert!(
        notes.contains("ours") && notes.contains("theirs"),
        "{notes}"
    );
    let conf = r.yonk(&["conflicts", "conf/app.json"]);
    assert!(
        conf.contains("\"ours\"") && conf.contains("\"theirs\""),
        "{conf}"
    );

    // Without a packet the old steps stand.
    for rel in ["notes.txt", "conf/app.json"] {
        let packet = r
            .path()
            .join(".git/yonk/conflicts")
            .join(format!("{rel}.json"));
        assert!(packet.is_file(), "{}", packet.display());
        std::fs::remove_file(&packet).unwrap();
    }
    let out = r.yonk(&["why"]);
    assert!(!out.contains("yonk conflicts"), "{out}");
    assert!(
        out.contains("yonk has no merge for .txt files: edit by hand"),
        "{out}"
    );
}

/// Bead yonk-dwlt: `!merge` (back to unspecified) from a deeper
/// `.gitattributes` or `info/attributes` also beats Yonk's root lines, so
/// `yonk setup` cannot help: `repo_attribute` with `!merge`, and the next
/// step names the file. A path no deeper file sets `merge` for, or one the
/// root file sets `!merge` for (setup's lines come after it), is still
/// "run `yonk setup`".
#[test]
fn deeper_unspecified_merge_is_repo_attribute() {
    let r = Repo::new("deeper-unspec");
    r.write(
        ".gitattributes",
        "*.py merge=yonk\nsrc/root_unspec.py !merge\n",
    );
    r.write("src/vendor/.gitattributes", "*.py !merge\n");
    // Deeper still: a file that names the path but not `merge` leaves the
    // `!merge` above in charge; one that sets `merge` again takes over.
    r.write(
        "src/vendor/lib/.gitattributes",
        "*.py diff\nown.py -merge\n",
    );
    // Sets nothing for these paths.
    r.write("src/.gitattributes", "*.js !merge\nplain.py diff\n");
    let files = [
        "src/vendor/lib/deep.py",
        "src/vendor/lib/own.py",
        "src/info.py",
        "src/root_unspec.py",
        "src/plain.py",
    ];
    for f in files {
        r.write(f, "x = 1\n");
    }
    r.commit("attrs");
    r.git(&["checkout", "-q", "-b", "other"]);
    for f in files {
        r.write(f, "x = 2\n");
    }
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    for f in files {
        r.write(f, "x = 3\n");
    }
    // Ours: the root no longer routes these files, as if setup was never run.
    r.write(".gitattributes", "src/root_unspec.py !merge\n");
    r.commit("ours");
    let info = r.path().join(".git/info/attributes");
    std::fs::create_dir_all(info.parent().unwrap()).unwrap();
    std::fs::write(&info, "src/info.py !merge\n").unwrap();
    let merge = r.git_out(&["merge", "-q", "other"]);
    assert!(!merge.status.success(), "the merge must conflict");

    let out = r.yonk(&["why"]);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 5, "{out}");
    // Sorted by path.
    assert!(
        lines[0].starts_with("src/info.py  repo_attribute  !merge  next: "),
        "{out}"
    );
    assert!(
        lines[0].contains("`!merge` in `.git/info/attributes`"),
        "{out}"
    );
    assert!(!lines[0].contains("yonk setup"), "{out}");
    assert!(
        lines[1].starts_with("src/plain.py  unsupported_file  .py  next: "),
        "{out}"
    );
    assert!(lines[1].contains("yonk setup"), "{out}");
    assert!(
        lines[2].starts_with("src/root_unspec.py  unsupported_file  .py  next: "),
        "{out}"
    );
    assert!(lines[2].contains("yonk setup"), "{out}");
    assert!(
        lines[3].starts_with("src/vendor/lib/deep.py  repo_attribute  !merge  next: "),
        "{out}"
    );
    assert!(
        lines[3].contains("`!merge` in `src/vendor/.gitattributes`"),
        "{out}"
    );
    assert!(!lines[3].contains("yonk setup"), "{out}");
    assert!(
        lines[4].starts_with("src/vendor/lib/own.py  repo_attribute  -merge  next: "),
        "{out}"
    );
    assert!(
        lines[4].contains("`-merge` in `src/vendor/lib/.gitattributes`"),
        "{out}"
    );

    let doc: Value = serde_json::from_str(&r.yonk(&["why", "--json"])).unwrap();
    let deep = &doc["files"][3];
    assert_eq!(deep["path"], "src/vendor/lib/deep.py");
    assert_eq!(deep["reason"], "repo_attribute");
    assert_eq!(deep["detail"], "!merge");
    assert_eq!(deep["routed"], false);
    assert_eq!(doc["files"][0]["detail"], "!merge");
    assert_eq!(doc["files"][1]["reason"], "unsupported_file");
}

const BODY: &str = "def f(x):\n    a = 1\n    b = 2\n    c = 3\n    return x\n";

/// `a` (two commits) and `b` stacked on it; `main` squash-merges `a`.
/// `b` inserts X then Y where `a` inserted X.
fn stacked(name: &str, squash: bool) -> Repo {
    let r = Repo::new(name);
    r.write("f.py", BODY);
    r.commit("body");
    r.git(&["checkout", "-q", "-b", "a"]);
    let x = "    x1 = 10\n    x2 = 11\n";
    let with_x = BODY.replace("    b = 2\n", &format!("    b = 2\n{x}"));
    r.write("f.py", &with_x);
    r.commit("a1");
    r.write("g.py", "def g():\n    return 1\n");
    r.commit("a2");
    r.git(&["checkout", "-q", "-b", "b"]);
    let with_y = BODY.replace(
        "    b = 2\n",
        &format!("    b = 2\n{x}    y1 = 20\n    y2 = 21\n"),
    );
    r.write("f.py", &with_y);
    r.commit("b1");
    r.git(&["checkout", "-q", "main"]);
    if squash {
        r.git(&["merge", "--squash", "a"]);
        r.git(&["commit", "-q", "-m", "squash a"]);
    } else {
        r.write("f.py", &with_x);
        r.commit("main inserts x");
    }
    r
}

fn why_next(r: &Repo) -> (Value, String) {
    let v: Value = serde_json::from_str(&r.yonk(&["why", "--json"])).unwrap();
    let f = &v["files"][0];
    (f.clone(), f["next"].as_str().unwrap().to_string())
}

#[test]
fn nested_insert_over_squashed_parent_points_to_restack() {
    let r = stacked("nest-restack", true);
    assert!(!r.git_out(&["merge", "b"]).status.success());
    let (f, next) = why_next(&r);
    assert_eq!(f["detail"], "nested_insert", "{f}");
    assert!(next.contains("yonk restack b --onto main"), "{next}");
    assert!(!next.contains("longer side"), "{next}");
}

/// For an annotated tag `MERGE_HEAD` holds the id of the tag, not of the commit.
#[test]
fn nested_insert_merging_an_annotated_tag_points_to_restack() {
    for (name, on, tagged) in [
        ("nest-tag-stack", "main", "b"),
        ("nest-tag-base", "b", "main"),
    ] {
        let r = stacked(name, true);
        r.git(&["checkout", "-q", on]);
        r.git(&["tag", "-a", "-m", "v1", "v1", tagged]);
        assert!(!r.git_out(&["merge", "v1"]).status.success(), "{name}");
        let (f, next) = why_next(&r);
        assert_eq!(f["detail"], "nested_insert", "{name}: {f}");
        assert!(
            next.contains("yonk restack b --onto main"),
            "{name}: {next}"
        );
    }
}

#[test]
fn nested_insert_without_stack_leaves_it_to_a_person() {
    let r = stacked("nest-plain", false);
    assert!(!r.git_out(&["merge", "b"]).status.success());
    let (f, next) = why_next(&r);
    assert_eq!(f["detail"], "nested_insert", "{f}");
    assert!(!next.contains("restack"), "{next}");
    assert!(!next.contains("longer side"), "{next}");
    assert!(next.contains("deleted lines on purpose"), "{next}");
}

#[test]
fn nested_insert_merging_the_base_into_the_stack_points_to_restack() {
    let r = stacked("nest-dir2", true);
    r.git(&["checkout", "-q", "b"]);
    assert!(!r.git_out(&["merge", "main"]).status.success());
    let (f, next) = why_next(&r);
    assert_eq!(f["detail"], "nested_insert", "{f}");
    assert!(next.contains("yonk restack b --onto main"), "{next}");
}
