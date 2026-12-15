//! `yonk status`: run the built binary in temp repos. Local git only.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const TS: &str =
    "export function foo() {\n  return 1;\n}\n\nexport function bar() {\n  return 2;\n}\n";
const PY: &str = "def hello():\n    return 1\n\n\ndef world():\n    return 2\n";
const GO: &str = "package calc\n\nfunc Add(a, b int) int {\n\treturn a + b\n}\n\nfunc Sub(a, b int) int {\n\treturn a - b\n}\n";

/// A temp repo, removed on drop.
struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-status-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        r.write("src/a.ts", TS);
        r.write("src/b.py", PY);
        r.write("calc/c.go", GO);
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

    fn yonk(&self, args: &[&str]) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(self.path().join("src").canonicalize().unwrap())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("NO_COLOR")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "yonk {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.yonk(&["status", "--json"])).unwrap()
    }
}

/// The line for `path` (after the state letter).
fn line_for<'a>(out: &'a str, path: &str) -> &'a str {
    out.lines()
        .find(|l| l.split_whitespace().nth(1) == Some(path))
        .unwrap_or_else(|| panic!("no line for {path} in:\n{out}"))
}

#[test]
fn status_lists_changed_entities() {
    let r = Repo::new("changed");
    // TS: modify foo, add baz (unstaged).
    r.write(
        "src/a.ts",
        &format!(
            "{}\nexport function baz() {{\n  return 3;\n}}\n",
            TS.replace("return 1", "return 10")
        ),
    );
    // Python: delete world (staged).
    r.write("src/b.py", "def hello():\n    return 1\n");
    r.git(&["add", "src/b.py"]);
    // Go: modify Sub, staged, then also Add unstaged.
    r.write("calc/c.go", &GO.replace("a - b", "b - a"));
    r.git(&["add", "calc/c.go"]);
    r.write(
        "calc/c.go",
        &GO.replace("a - b", "b - a").replace("a + b", "b + a"),
    );
    // A new file staged, an untracked file, and a non-code change.
    r.write("src/new.py", "def fresh():\n    pass\n");
    r.git(&["add", "src/new.py"]);
    r.write("scratch.txt", "tmp\n");
    r.write("notes.txt", "hello again\n");

    let out = r.yonk(&["status"]);
    let lines: Vec<&str> = out.lines().collect();
    assert!(
        lines[0].starts_with("main ") && lines[0].ends_with(": 5 changed, 1 untracked"),
        "{out}"
    );
    assert_eq!(line_for(&out, "src/a.ts"), "M src/a.ts  ~foo +baz", "{out}");
    assert_eq!(line_for(&out, "src/b.py"), "M src/b.py  -world", "{out}");
    let go = line_for(&out, "calc/c.go");
    assert!(go.starts_with("M calc/c.go  "), "{out}");
    assert!(go.contains("~Add") && go.contains("~Sub"), "{out}");
    assert_eq!(
        line_for(&out, "src/new.py"),
        "A src/new.py  +fresh",
        "{out}"
    );
    assert_eq!(line_for(&out, "notes.txt"), "M notes.txt", "{out}");
    assert_eq!(line_for(&out, "scratch.txt"), "? scratch.txt", "{out}");
    assert!(!out.contains("bar"), "bar is unchanged:\n{out}");
    assert!(!out.contains("hello"), "hello is unchanged:\n{out}");
    assert!(
        !out.contains('\x1b'),
        "no color when stdout is a pipe:\n{out}"
    );

    let v = r.json();
    assert_eq!(v["clean"], false);
    let files = v["files"].as_array().unwrap();
    let go = files.iter().find(|f| f["path"] == "calc/c.go").unwrap();
    assert_eq!(go["staged"], true);
    assert_eq!(go["unstaged"], true);
    let py = files.iter().find(|f| f["path"] == "src/b.py").unwrap();
    assert_eq!(py["status"], "modified");
    assert_eq!(py["entities"][0]["name"], "world");
    assert_eq!(py["entities"][0]["kind"], "function");
    assert_eq!(py["entities"][0]["change"], "deleted");
    let un = files.iter().find(|f| f["path"] == "scratch.txt").unwrap();
    assert_eq!(un["status"], "untracked");
}

#[test]
fn status_shows_conflicted_entities() {
    let r = Repo::new("conflict");
    r.git(&["checkout", "-q", "-b", "other"]);
    r.write("src/a.ts", &TS.replace("return 1", "return 'theirs'"));
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write("src/a.ts", &TS.replace("return 1", "return 'ours'"));
    r.write("src/b.py", &PY.replace("return 2", "return 20"));
    r.commit("ours");
    let merge = r.git_out(&["merge", "-q", "other"]);
    assert!(!merge.status.success(), "the merge must conflict");

    let out = r.yonk(&["status"]);
    assert!(
        out.lines().next().unwrap().ends_with(": 1 conflicted"),
        "{out}"
    );
    assert_eq!(line_for(&out, "src/a.ts"), "U src/a.ts  !foo", "{out}");
    assert!(!out.contains("bar"), "{out}");

    let v = r.json();
    let f = &v["files"][0];
    assert_eq!(f["status"], "conflicted");
    assert_eq!(f["conflicts"], 1);
    assert_eq!(f["entities"][0]["name"], "foo");
    assert_eq!(f["entities"][0]["change"], "conflicted");
}

/// TypeScript interfaces and enums are labelled by their keyword in the
/// JSON `kind`, like `yonk radar` and `yonk edit`, and their members
/// `field`/`method`/`member`; functions keep `function`.
#[test]
fn status_json_labels_ts_interfaces_and_enums() {
    let r = Repo::new("labels");
    let base = "interface Tag {\n  id: string;\n}\n\nenum Color {\n  Red = 1,\n}\n\nexport function f() {\n  return 1;\n}\n";
    r.write("src/t.ts", base);
    r.commit("labels base");
    // Modify Tag, delete Color, modify f, add an enum.
    r.write(
        "src/t.ts",
        "interface Tag {\n  id: number;\n  greet(): string;\n}\n\nexport function f() {\n  return 2;\n}\n\nenum Size {\n  Big,\n}\n",
    );
    let v = r.json();
    let file = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "src/t.ts")
        .unwrap();
    let got: Vec<(String, String, String)> = file["entities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap().to_string(),
                e["kind"].as_str().unwrap_or("null").to_string(),
                e["change"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    for (name, kind, change) in [
        ("Tag.id", "field", "modified"),
        ("Tag.greet", "method", "added"),
        ("Color", "enum", "deleted"),
        ("Color.Red", "member", "deleted"),
        ("Size", "enum", "added"),
        ("f", "function", "modified"),
    ] {
        let want = (name.to_string(), kind.to_string(), change.to_string());
        assert!(got.contains(&want), "{want:?} in {got:?}");
    }
}

#[test]
fn status_clean_repo_is_one_line() {
    let r = Repo::new("clean");
    let out = r.yonk(&["status"]);
    assert_eq!(out.lines().count(), 1, "{out}");
    let line = out.trim_end();
    assert!(
        line.starts_with("main ") && line.ends_with(": clean"),
        "{out}"
    );
    let v = r.json();
    assert_eq!(v["clean"], true);
    assert_eq!(v["files"].as_array().unwrap().len(), 0);
}

#[test]
fn status_caps_a_files_entity_list_but_json_keeps_all() {
    let r = Repo::new("cap");
    // 20 new functions in one file: the text line lists a few and counts
    // the rest; the JSON lists all 20.
    let mut text = TS.to_string();
    for i in 0..20 {
        text.push_str(&format!(
            "\nexport function added{i:02}() {{\n  return {i};\n}}\n"
        ));
    }
    r.write("src/a.ts", &text);

    let out = r.yonk(&["status"]);
    let line = line_for(&out, "src/a.ts");
    assert!(line.starts_with("M src/a.ts  +added00 "), "{out}");
    let listed = line
        .split_whitespace()
        .filter(|w| w.starts_with("+added"))
        .count();
    assert_eq!(listed, 8, "at most 8 entities per line:\n{out}");
    assert!(line.ends_with("  (+12 more)"), "{out}");
    assert!(line.chars().count() <= 140, "{out}");

    let v = r.json();
    let f = &v["files"][0];
    assert_eq!(f["entities"].as_array().unwrap().len(), 20);
}

#[test]
fn status_long_entity_names_stop_at_the_line_width() {
    let r = Repo::new("cap-long");
    // Names of ~60 characters, like mocha `describe(...).it(...)` chains:
    // the first is always listed, then the line stops near 120 columns.
    let mut text = TS.to_string();
    for i in 0..6 {
        text.push_str(&format!(
            "\nexport function a_rather_long_generated_test_name_like_mocha_chains_{i}() {{\n  return {i};\n}}\n"
        ));
    }
    r.write("src/a.ts", &text);
    let out = r.yonk(&["status"]);
    let line = line_for(&out, "src/a.ts");
    let listed = line
        .split_whitespace()
        .filter(|w| w.starts_with("+a_rather"))
        .count();
    assert!((1..6).contains(&listed), "{out}");
    assert!(
        line.ends_with(&format!("  (+{} more)", 6 - listed)),
        "{out}"
    );
    let before_more = line.rsplit_once("  (+").unwrap().0;
    assert!(before_more.chars().count() <= 120, "{out}");
}

/// A mocha test file: `suites` suites under `describe('res')`, each with
/// `cases` cases whose titles are long sentences, like express's tests.
fn mocha(suites: usize, cases: usize) -> String {
    let mut s = String::from("var assert = require('assert')\n\ndescribe('res', function () {\n");
    for i in 0..suites {
        s.push_str(&format!(
            "  describe('.method{i}(field, val)', function () {{\n"
        ));
        for j in 0..cases {
            s.push_str(&format!(
                "    it('should do the thing number {j} when given an existing single value', function () {{\n      assert.ok({j})\n    }})\n"
            ));
        }
        s.push_str("  })\n");
    }
    s.push_str("})\n");
    s
}

#[test]
fn status_groups_mocha_chains_and_beats_git_status() {
    let r = Repo::new("mocha");
    r.write("test/res.append.js", &mocha(1, 1));
    r.write("test/res.send.js", &mocha(3, 4));
    r.write("test/req.is.js", &mocha(1, 2));
    r.commit("tests");
    // One case added to one suite; a whole suite of cases added to another;
    // one case changed and one deleted in a third.
    r.write("test/res.append.js", &mocha(1, 2));
    r.write("test/res.send.js", &mocha(4, 4));
    r.write(
        "test/req.is.js",
        &mocha(1, 1).replace("assert.ok(0)", "assert.ok(10)"),
    );

    let out = r.yonk(&["status"]);
    assert_eq!(
        line_for(&out, "test/res.append.js"),
        "M test/res.append.js  describe('res').describe('%2Emethod0(field, val)')[+1]",
        "{out}"
    );
    assert_eq!(
        line_for(&out, "test/res.send.js"),
        "M test/res.send.js  describe('res').describe('%2Emethod3(field, val)')[+5]",
        "{out}"
    );
    assert_eq!(
        line_for(&out, "test/req.is.js"),
        "M test/req.is.js  describe('res').describe('%2Emethod0(field, val)')[~1 -1]",
        "{out}"
    );

    // Smaller than git's own status of the same tree.
    let git = String::from_utf8(r.git_out(&["status"]).stdout).unwrap();
    assert!(
        out.len() < git.len(),
        "yonk status ({} bytes) is larger than git status ({} bytes):\n{out}\n{git}",
        out.len(),
        git.len()
    );

    // JSON keeps every entity by its full name.
    let v = r.json();
    let send = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "test/res.send.js")
        .unwrap();
    let names: Vec<&str> = send["entities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 5, "{names:?}");
    assert!(names.contains(
        &"describe('res').describe('%2Emethod3(field, val)').it('should do the thing number 0 when given an existing single value')"
    ));
}
