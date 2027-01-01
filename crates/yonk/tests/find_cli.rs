//! `yonk find <pattern>`: run the built binary on a small git repo with TS,
//! Python and Go files (plus an ignored one). Local git only, no network.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const TS: &str = "export function add(a: number, b: number): number {\n  return a + b;\n}\n\nexport class Counter {\n  count = 0;\n\n  inc(): void {\n    this.count = add(this.count, 1);\n  }\n}\n";

const PY: &str = "import os\n\n\ndef add_all(xs):\n    return sum(xs)\n\n\nclass Counter:\n    def inc(self):\n        pass\n";

const GO: &str = "package main\n\nfunc add(a, b int) int {\n\treturn a + b\n}\n\ntype Counter struct {\n\tcount int\n}\n\nfunc (c *Counter) Inc() {\n\tc.count = add(c.count, 1)\n}\n";

fn yonk(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("yonk runs")
}

fn stdout_ok(out: &Output) -> String {
    assert!(
        out.status.success(),
        "yonk failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout.clone()).unwrap()
}

fn repo(name: &str) -> Temp {
    let dir = Temp::new(name);
    dir.write("web/a.ts", TS);
    dir.write("py/b.py", PY);
    dir.write("c.go", GO);
    dir.write("notes.txt", "add add add\n");
    // Ignored: never searched.
    dir.write(".gitignore", "build/\n");
    dir.write("build/gen.ts", "export function addGenerated() {}\n");
    let git = |args: &[&str]| {
        let st = Command::new("git")
            .args(args)
            .current_dir(&dir.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .expect("git runs");
        assert!(st.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "web", "c.go", ".gitignore"]);
    // py/b.py stays untracked: found too, since it is not ignored.
    dir
}

/// `(pattern, expected stdout)` across the three languages.
#[test]
fn find_returns_entities_and_line_ranges() {
    let dir = repo("patterns");
    let cases: &[(&[&str], &str)] = &[
        (
            &["add"],
            "c.go::add  fn 3-5\npy/b.py::add_all  fn 4-5\nweb/a.ts::add  fn 1-3\n",
        ),
        (
            &["inc"],
            "c.go::Counter.Inc  method 11-13\npy/b.py::Counter.inc  method 9-10\nweb/a.ts::Counter.inc  method 8-10\n",
        ),
        (
            &["Counter"],
            "c.go::Counter  type 7-9\nc.go::Counter.count  type 8-8\nc.go::Counter.Inc  method 11-13\npy/b.py::Counter  class 8-10\npy/b.py::Counter.inc  method 9-10\nweb/a.ts::Counter  class 5-11\nweb/a.ts::Counter.count  method 6-6\nweb/a.ts::Counter.inc  method 8-10\n",
        ),
        (&["add_*"], "py/b.py::add_all  fn 4-5\n"),
        (&["web/*::*"], "web/a.ts::add  fn 1-3\nweb/a.ts::Counter  class 5-11\nweb/a.ts::Counter.count  method 6-6\nweb/a.ts::Counter.inc  method 8-10\n"),
        (&["add", "py"], "py/b.py::add_all  fn 4-5\n"),
    ];
    for (args, want) in cases {
        let out = yonk(&dir.0, &[&["find"], *args].concat());
        assert_eq!(stdout_ok(&out), *want, "yonk find {args:?}");
    }
    // A subdirectory lists paths relative to it.
    let out = yonk(&dir.0.join("web"), &["find", "inc"]);
    assert_eq!(stdout_ok(&out), "a.ts::Counter.inc  method 8-10\n");
}

#[test]
fn find_no_match_exits_1() {
    let dir = repo("none");
    let out = yonk(&dir.0, &["find", "addGenerated"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no entity matches"));
}

#[test]
fn find_json_has_path_entity_kind_start_end() {
    let dir = repo("json");
    let out = yonk(&dir.0, &["find", "Counter.inc", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout_ok(&out)).unwrap();
    // Matching ignores case: Go's `Counter.Inc` is found too.
    assert_eq!(v["total"], 3);
    assert_eq!(v["omitted"], 0);
    let m = v["matches"].as_array().unwrap();
    let rows: Vec<(String, String, String, u64, u64)> = m
        .iter()
        .map(|r| {
            (
                r["path"].as_str().unwrap().to_string(),
                r["entity"].as_str().unwrap().to_string(),
                r["kind"].as_str().unwrap().to_string(),
                r["start"].as_u64().unwrap(),
                r["end"].as_u64().unwrap(),
            )
        })
        .collect();
    let want = [
        ("c.go", "Counter.Inc", "method", 11, 13),
        ("py/b.py", "Counter.inc", "method", 9, 10),
        ("web/a.ts", "Counter.inc", "method", 8, 10),
    ];
    let want: Vec<_> = want
        .iter()
        .map(|(p, e, k, s, n)| (p.to_string(), e.to_string(), k.to_string(), *s, *n))
        .collect();
    assert_eq!(rows, want);
    // Exactly these five keys per match.
    let keys: Vec<&str> = m[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["path", "entity", "kind", "start", "end"]);
}

#[test]
fn find_limit_prints_rows_and_more_line() {
    let dir = repo("limit");
    let out = stdout_ok(&yonk(&dir.0, &["find", "Counter", "--limit", "2"]));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert_eq!(lines[0], "c.go::Counter  type 7-9");
    // A Go struct field is listed like a TS class field.
    assert_eq!(lines[1], "c.go::Counter.count  type 8-8");
    assert!(lines[2].starts_with("+6 more"), "{out}");

    let out = yonk(&dir.0, &["find", "Counter", "--limit", "2", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout_ok(&out)).unwrap();
    assert_eq!(v["matches"].as_array().unwrap().len(), 2);
    assert_eq!(v["omitted"], 6);
    assert_eq!(v["total"], 8);
}

/// Outside a git repository the directory is walked instead.
#[test]
fn find_without_git_walks_the_directory() {
    let dir = Temp::new("nogit");
    dir.write("a.py", PY);
    dir.write(".hidden/x.py", "def add_hidden():\n    pass\n");
    // Stop git from finding an enclosing repository above the temp dir.
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["find", "add"])
        .current_dir(&dir.0)
        .env("GIT_CEILING_DIRECTORIES", dir.0.parent().unwrap())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .unwrap();
    assert_eq!(stdout_ok(&out), "a.py::add_all  fn 4-5\n");
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-find-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An interface's member with a dot in its name is found as it is shown and as
/// the source spells it.
#[test]
fn find_a_member_with_a_dot_in_its_name() {
    let dir = repo("dotted-members");
    let src = "interface A {\n  [Symbol.iterator](): number;\n  [A.b]: number;\n}\n\ninterface D {\n  'x.y': number;\n  z: string;\n}\n";
    dir.write("web/d.ts", src);
    let (iterator, ab, xy) = (
        "web/d.ts::A.[Symbol.iterator]  method 2-2\n",
        "web/d.ts::A.[A.b]  field 3-3\n",
        "web/d.ts::D.x.y  field 7-7\n",
    );
    for (pattern, want) in [
        ("A.[Symbol.iterator]", iterator),
        ("*[Symbol.*", iterator),
        ("A.[A.b]", ab),
        ("A.[ A.b ]", ab),
        ("D.'x.y'", xy),
        ("D[\"x.y\"]", xy),
        ("'x.y'", xy),
        ("D.x.y", xy),
    ] {
        assert_eq!(
            stdout_ok(&yonk(&dir.0, &["find", pattern])),
            want,
            "{pattern}"
        );
    }
}
