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

/// `(status, from, staged, unstaged)` of `path` in `yonk status --json`.
fn json_state(v: &serde_json::Value, path: &str) -> (String, Option<String>, bool, bool) {
    let f = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == path)
        .unwrap_or_else(|| panic!("no {path} in {v}"));
    (
        f["status"].as_str().unwrap().to_string(),
        f["from"].as_str().map(str::to_string),
        f["staged"].as_bool().unwrap(),
        f["unstaged"].as_bool().unwrap(),
    )
}

/// Git reports copies with `status.renames=copies`, when the source changed
/// too.
#[test]
fn status_shows_a_staged_copy_as_copied() {
    let r = Repo::new("copy-staged");
    r.git(&["config", "status.renames", "copies"]);
    r.write("src/c.ts", TS);
    r.write("src/a.ts", &TS.replace("return 1", "return 10"));
    r.git(&["mv", "src/b.py", "src/d.py"]);
    r.git(&["add", "-A"]);

    let out = r.yonk(&["status"]);
    assert!(out.lines().next().unwrap().ends_with(": 3 changed"), "{out}");
    assert_eq!(line_for(&out, "src/c.ts"), "C src/c.ts <- src/a.ts", "{out}");
    assert_eq!(line_for(&out, "src/a.ts"), "M src/a.ts  ~foo", "{out}");
    assert_eq!(line_for(&out, "src/d.py"), "R src/d.py <- src/b.py", "{out}");
    let v = r.json();
    let from = |s: &str| Some(s.to_string());
    assert_eq!(
        json_state(&v, "src/c.ts"),
        ("copied".into(), from("src/a.ts"), true, false)
    );
    assert_eq!(
        json_state(&v, "src/d.py"),
        ("renamed".into(), from("src/b.py"), true, false)
    );

    // Edited again after staging: still a copy, compared with its source.
    r.write("src/c.ts", &TS.replace("return 2", "return 20"));
    let out = r.yonk(&["status"]);
    assert_eq!(
        line_for(&out, "src/c.ts"),
        "C src/c.ts <- src/a.ts  ~bar",
        "{out}"
    );
    assert_eq!(
        json_state(&r.json(), "src/c.ts"),
        ("copied".into(), from("src/a.ts"), true, true)
    );
}

/// After `git add -N` git reports the copy in the worktree column.
#[test]
fn status_shows_a_worktree_copy_as_copied() {
    let r = Repo::new("copy-worktree");
    r.git(&["config", "status.renames", "copies"]);
    r.write("src/c.ts", TS);
    r.write("src/a.ts", &TS.replace("return 1", "return 10"));
    r.git(&["add", "-N", "src/c.ts"]);

    let out = r.yonk(&["status"]);
    assert_eq!(line_for(&out, "src/c.ts"), "C src/c.ts <- src/a.ts", "{out}");
    assert_eq!(line_for(&out, "src/a.ts"), "M src/a.ts  ~foo", "{out}");
    assert_eq!(
        json_state(&r.json(), "src/c.ts"),
        ("copied".into(), Some("src/a.ts".into()), false, true)
    );
}

#[test]
fn status_tells_a_copy_from_a_rename_of_one_source() {
    let r = Repo::new("copy-and-rename");
    r.git(&["config", "status.renames", "copies"]);
    r.write("src/c.ts", TS);
    r.git(&["mv", "src/a.ts", "src/d.ts"]);
    r.git(&["add", "-A"]);

    let out = r.yonk(&["status"]);
    assert_eq!(line_for(&out, "src/c.ts"), "C src/c.ts <- src/a.ts", "{out}");
    assert_eq!(line_for(&out, "src/d.ts"), "R src/d.ts <- src/a.ts", "{out}");
    let v = r.json();
    assert_eq!(json_state(&v, "src/c.ts").0, "copied");
    assert_eq!(json_state(&v, "src/d.ts").0, "renamed");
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

/// The JSON entry for `path`, if it is listed.
#[cfg(unix)]
fn file_for<'a>(v: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    v["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == path)
}

/// `git cat-file --batch` takes one name per line, so these paths need
/// another way to `HEAD`.
#[cfg(unix)]
#[test]
fn status_shows_a_deleted_file_with_a_newline_in_its_path() {
    let r = Repo::new("newline-deleted");
    r.write("src/x\ny.ts", TS);
    r.write("d\ne/f.py", PY);
    r.write("src/cr.ts\r", "carriage\n");
    r.commit("odd names");
    std::fs::remove_file(r.path().join("src/x\ny.ts")).unwrap();
    r.git(&["rm", "-q", "d\ne/f.py"]);
    std::fs::remove_file(r.path().join("src/cr.ts\r")).unwrap();
    // Plain paths beside them keep their own replies.
    r.write("src/a.ts", &TS.replace("return 1", "return 10"));
    std::fs::remove_file(r.path().join("notes.txt")).unwrap();

    let v = r.json();
    assert_eq!(v["files"].as_array().unwrap().len(), 5, "{v}");
    for (path, staged) in [
        ("src/x\ny.ts", false),
        ("d\ne/f.py", true),
        ("src/cr.ts\r", false),
        ("notes.txt", false),
    ] {
        let f = file_for(&v, path).unwrap_or_else(|| panic!("no {path:?} in {v}"));
        assert_eq!(f["status"], "deleted", "{path:?}");
        assert_eq!(f["staged"], staged, "{path:?}");
        assert_eq!(f["unstaged"], !staged, "{path:?}");
    }
    let a = file_for(&v, "src/a.ts").unwrap();
    assert_eq!(a["status"], "modified");
    assert_eq!(a["entities"].as_array().unwrap().len(), 1, "{a}");
    assert_eq!(a["entities"][0]["name"], "foo");
    assert_eq!(a["entities"][0]["change"], "modified");

    let out = r.yonk(&["status"]);
    assert!(out.contains(r#"D "src/x\ny.ts""#), "{out}");
}

#[cfg(unix)]
#[test]
fn status_prints_a_path_with_control_characters_on_one_line() {
    let r = Repo::new("control-chars");
    r.write("src/x\ny.ts", TS);
    r.write("src/old\nname.ts", &TS.replace("foo", "moved"));
    r.commit("odd names");
    let edited = TS.replace("return 1", "return 10");
    r.write("src/a.ts", &edited);
    r.write("src/x\ny.ts", &edited);
    r.git(&["mv", "src/old\nname.ts", "src/new\tname.ts"]);
    r.git(&["mv", "notes.txt", "memo.txt"]);
    r.write("u\nM fake.ts", "tmp\n");
    r.write("w\x1b[31m.txt", "tmp\n");

    let out = r.yonk(&["status"]);
    let lines: Vec<&str> = out.lines().skip(1).collect();
    assert_eq!(
        lines,
        [
            "R memo.txt <- notes.txt",
            "M src/a.ts  ~foo",
            r#"R "src/new\tname.ts" <- "src/old\nname.ts""#,
            r#"M "src/x\ny.ts"  ~foo"#,
            r#"? "u\nM fake.ts""#,
            r#"? "w\033[31m.txt""#,
        ],
        "{out}"
    );

    let v = r.json();
    for path in ["src/x\ny.ts", "u\nM fake.ts", "w\x1b[31m.txt"] {
        assert!(file_for(&v, path).is_some(), "no {path:?} in {v}");
    }
    let f = file_for(&v, "src/new\tname.ts").unwrap();
    assert_eq!(f["from"], "src/old\nname.ts");
}

#[cfg(unix)]
#[test]
fn status_and_diff_quote_paths_the_same() {
    let r = Repo::new("quote-same");
    r.write("src/x\ny.ts", TS);
    r.write("src/old\nname.ts", &TS.replace("foo", "moved"));
    r.commit("odd names");
    let edited = TS.replace("return 1", "return 10");
    r.write("src/a.ts", &edited);
    r.write("src/x\ny.ts", &edited);
    r.git(&["mv", "src/old\nname.ts", "src/new\tname.ts"]);
    r.write("q\"\\\x1b.txt", "tmp\n");
    r.git(&["add", "-A"]);

    for args in [&["status"][..], &["diff", "--staged"]] {
        let out = r.yonk(args);
        for prefix in [
            "M src/a.ts",
            r#"M "src/x\ny.ts""#,
            r#"R "src/new\tname.ts" <- "src/old\nname.ts""#,
            r#"A "q\"\\\033.txt""#,
        ] {
            let n = out.lines().filter(|l| l.starts_with(prefix)).count();
            assert_eq!(n, 1, "yonk {args:?}: {prefix}\n{out}");
        }
    }
}

#[cfg(unix)]
#[test]
fn status_compares_a_newline_path_with_head() {
    let r = Repo::new("newline-modified");
    r.write("src/x\ny.ts", TS);
    r.write("src/old\nname.ts", &TS.replace("foo", "moved"));
    r.commit("odd names");
    r.write("src/x\ny.ts", &TS.replace("return 1", "return 10"));
    r.git(&["mv", "src/old\nname.ts", "src/plain.ts"]);

    let v = r.json();
    assert_eq!(v["files"].as_array().unwrap().len(), 2, "{v}");
    let f = file_for(&v, "src/x\ny.ts").unwrap();
    assert_eq!(f["status"], "modified", "{f}");
    assert_eq!(f["entities"].as_array().unwrap().len(), 1, "{f}");
    assert_eq!(f["entities"][0]["name"], "foo");
    assert_eq!(f["entities"][0]["change"], "modified");
    let f = file_for(&v, "src/plain.ts").unwrap();
    assert_eq!(f["status"], "renamed", "{f}");
    assert_eq!(f["from"], "src/old\nname.ts");
}

#[cfg(unix)]
#[test]
fn status_hides_a_newline_path_added_then_removed() {
    let r = Repo::new("newline-gone");
    r.write("src/n\new.ts", TS);
    r.git(&["add", "-A"]);
    std::fs::remove_file(r.path().join("src/n\new.ts")).unwrap();
    let v = r.json();
    assert_eq!(v["clean"], true, "{v}");
    assert_eq!(v["files"].as_array().unwrap().len(), 0, "{v}");
}

/// Paths that are not UTF-8. Linux only: macOS refuses to create them.
#[cfg(target_os = "linux")]
mod non_utf8 {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    impl Repo {
        fn at(&self, rel: &[u8]) -> PathBuf {
            self.path().join(OsStr::from_bytes(rel))
        }

        fn write_bytes(&self, rel: &[u8], text: &str) {
            let p = self.at(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
    }

    /// `path`, `status` and the entity names of every file in the JSON.
    fn files(v: &serde_json::Value) -> Vec<(&str, &str, Vec<&str>)> {
        v["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                let names = f["entities"].as_array().unwrap().iter();
                (
                    f["path"].as_str().unwrap(),
                    f["status"].as_str().unwrap(),
                    names.map(|e| e["name"].as_str().unwrap()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn status_lists_a_modified_file() {
        let r = Repo::new("bytes-modified");
        r.write_bytes(b"caf\xe9.ts", TS);
        r.write_bytes(b"d\xff/in.ts", TS);
        r.commit("bytes");
        r.write_bytes(b"caf\xe9.ts", &TS.replace("return 1", "return 10"));
        r.write_bytes(b"d\xff/in.ts", &TS.replace("return 2", "return 20"));
        let out = r.yonk(&["status"]);
        assert!(
            out.lines().next().unwrap().ends_with(": 2 changed"),
            "{out}"
        );
        assert_eq!(
            line_for(&out, "caf\u{fffd}.ts"),
            "M caf\u{fffd}.ts  ~foo",
            "{out}"
        );
        assert_eq!(
            line_for(&out, "d\u{fffd}/in.ts"),
            "M d\u{fffd}/in.ts  ~bar",
            "{out}"
        );
    }

    /// Also when a file is really named as the deleted one prints.
    #[test]
    fn status_lists_a_deleted_file() {
        let r = Repo::new("bytes-deleted");
        r.write_bytes(b"caf\xe9.ts", TS);
        r.commit("bytes");
        std::fs::remove_file(r.at(b"caf\xe9.ts")).unwrap();
        let out = r.yonk(&["status"]);
        assert_eq!(
            line_for(&out, "caf\u{fffd}.ts"),
            "D caf\u{fffd}.ts",
            "{out}"
        );

        r.git(&["checkout", "-q", "--", "."]);
        r.write("caf\u{fffd}.ts", TS);
        r.commit("the look-alike");
        std::fs::remove_file(r.at(b"caf\xe9.ts")).unwrap();
        let v = r.json();
        assert_eq!(files(&v), [("caf\u{fffd}.ts", "deleted", vec![])], "{v}");
    }

    /// Two of them print the same, and each still gets its own line.
    #[test]
    fn status_lists_every_deleted_file_staged_or_not() {
        let r = Repo::new("bytes-deleted-all");
        r.write_bytes(b"caf\xe9.ts", TS);
        r.write_bytes(b"caf\xea.ts", PY);
        r.write_bytes(b"d\xff/in.ts", GO);
        r.write_bytes(b"gone\xe9.txt", "bye\n");
        r.commit("bytes");
        for staged in [&b"caf\xea.ts"[..], b"d\xff/in.ts"] {
            std::fs::remove_file(r.at(staged)).unwrap();
        }
        r.git(&["add", "-A"]);
        for unstaged in [&b"caf\xe9.ts"[..], b"gone\xe9.txt"] {
            std::fs::remove_file(r.at(unstaged)).unwrap();
        }

        let v = r.json();
        let mut got: Vec<_> = v["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["path"].as_str().unwrap(),
                    f["status"].as_str().unwrap(),
                    f["staged"].as_bool().unwrap(),
                    f["unstaged"].as_bool().unwrap(),
                )
            })
            .collect();
        got.sort();
        assert_eq!(
            got,
            [
                ("caf\u{fffd}.ts", "deleted", false, true),
                ("caf\u{fffd}.ts", "deleted", true, false),
                ("d\u{fffd}/in.ts", "deleted", true, false),
                ("gone\u{fffd}.txt", "deleted", false, true),
            ],
            "{v}"
        );

        let out = r.yonk(&["status"]);
        let mut lines = out.lines();
        assert!(lines.next().unwrap().ends_with(": 4 changed"), "{out}");
        assert_eq!(
            lines.collect::<Vec<_>>(),
            [
                "D caf\u{fffd}.ts",
                "D caf\u{fffd}.ts",
                "D d\u{fffd}/in.ts",
                "D gone\u{fffd}.txt",
            ],
            "{out}"
        );
    }

    #[test]
    fn status_keeps_files_that_print_the_same_apart() {
        let r = Repo::new("bytes-same");
        r.write_bytes(b"caf\xe9.ts", TS);
        r.write_bytes(b"caf\xea.ts", &TS.replace("foo", "baz"));
        r.commit("bytes");
        r.write_bytes(b"caf\xe9.ts", &TS.replace("return 1", "return 10"));
        r.write_bytes(
            b"caf\xea.ts",
            &TS.replace("foo", "baz").replace("return 2", "return 20"),
        );
        let v = r.json();
        let mut got = files(&v);
        got.sort();
        assert_eq!(
            got,
            [
                ("caf\u{fffd}.ts", "modified", vec!["bar"]),
                ("caf\u{fffd}.ts", "modified", vec!["foo"]),
            ],
            "{v}"
        );
    }

    #[test]
    fn status_compares_a_rename_with_its_source() {
        let r = Repo::new("bytes-rename");
        // Long enough for git to see a rename despite the edit.
        let mut text = TS.to_string();
        for i in 0..10 {
            text.push_str(&format!(
                "\nexport function f{i}() {{\n  return 5{i};\n}}\n"
            ));
        }
        r.write_bytes(b"old\xe9.ts", &text);
        r.commit("bytes");
        std::fs::rename(r.at(b"old\xe9.ts"), r.at(b"new\xea.ts")).unwrap();
        r.write_bytes(b"new\xea.ts", &text.replace("return 1;", "return 10;"));
        r.git(&["add", "-A"]);
        let v = r.json();
        assert_eq!(
            files(&v),
            [("new\u{fffd}.ts", "renamed", vec!["foo"])],
            "{v}"
        );
        assert_eq!(v["files"][0]["from"], "old\u{fffd}.ts");
    }

    #[test]
    fn status_reads_the_conflicts_of_a_file() {
        let r = Repo::new("bytes-conflict");
        r.write_bytes(b"caf\xe9.ts", TS);
        r.commit("bytes");
        r.git(&["checkout", "-q", "-b", "other"]);
        r.write_bytes(b"caf\xe9.ts", &TS.replace("return 1", "return 'theirs'"));
        r.commit("theirs");
        r.git(&["checkout", "-q", "main"]);
        r.write_bytes(b"caf\xe9.ts", &TS.replace("return 1", "return 'ours'"));
        r.commit("ours");
        let merge = r.git_out(&["merge", "-q", "other"]);
        assert!(!merge.status.success(), "the merge must conflict");
        let v = r.json();
        assert_eq!(
            files(&v),
            [("caf\u{fffd}.ts", "conflicted", vec!["foo"])],
            "{v}"
        );
        assert_eq!(v["files"][0]["conflicts"], 1);
    }

    /// The staged retarget is undone in the worktree, so nothing changed.
    #[test]
    fn status_compares_a_symlink_target_by_its_bytes() {
        let r = Repo::new("bytes-symlink");
        let link = r.path().join("link");
        let point_at = |target: &[u8]| {
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(OsStr::from_bytes(target), &link).unwrap();
        };
        point_at(b"caf\xe9.ts");
        r.commit("link");
        point_at(b"caf\xea.ts");
        r.git(&["add", "link"]);
        let v = r.json();
        assert_eq!(files(&v), [("link", "modified", vec![])], "{v}");
        point_at(b"caf\xe9.ts");
        let v = r.json();
        assert_eq!(v["clean"], true, "{v}");
    }

    #[test]
    fn status_works_in_a_repo_directory_with_such_a_name() {
        let mut r = Repo::new("bytes-top");
        let mut name = r.0.clone().into_os_string();
        name.push(OsStr::from_bytes(b"-\xe9"));
        let _ = std::fs::remove_dir_all(&name);
        std::fs::rename(&r.0, &name).unwrap();
        r.0 = name.into();
        r.write("src/a.ts", &TS.replace("return 1", "return 10"));
        let out = r.yonk(&["status"]);
        assert_eq!(line_for(&out, "src/a.ts"), "M src/a.ts  ~foo", "{out}");
    }

    /// Such a path may also have a newline (or end in a carriage return), so
    /// it is looked up by object id: by its bytes there too.
    #[test]
    fn status_finds_a_path_with_a_newline_too() {
        let r = Repo::new("bytes-newline");
        let named = |name: &str| TS.replace("bar", name);
        r.write_bytes(b"x\xe9\ny.ts", &named("gone"));
        r.write("x\u{fffd}\ny.ts", &named("alike"));
        r.write_bytes(b"m\xe9\nz.ts", &named("kept"));
        r.write_bytes(b"cr\xe9.ts\r", "carriage\n");
        r.write_bytes(b"old\xe9\nn.ts", &PY.repeat(3));
        r.commit("bytes");
        std::fs::remove_file(r.at(b"x\xe9\ny.ts")).unwrap();
        std::fs::remove_file(r.at(b"cr\xe9.ts\r")).unwrap();
        r.write_bytes(
            b"m\xe9\nz.ts",
            &named("kept").replace("return 1", "return 10"),
        );
        std::fs::rename(r.at(b"old\xe9\nn.ts"), r.at(b"plain.ts")).unwrap();
        r.git(&["add", "-A"]);
        let v = r.json();
        let mut got = files(&v);
        got.sort();
        assert_eq!(
            got,
            [
                ("cr\u{fffd}.ts\r", "deleted", vec![]),
                ("m\u{fffd}\nz.ts", "modified", vec!["foo"]),
                ("plain.ts", "renamed", vec![]),
                ("x\u{fffd}\ny.ts", "deleted", vec![]),
            ],
            "{v}"
        );
        let plain = file_for(&v, "plain.ts").unwrap();
        assert_eq!(plain["from"], "old\u{fffd}\nn.ts");
    }
}
