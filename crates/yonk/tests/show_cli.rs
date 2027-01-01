//! `yonk show <path>::<entity>`: run the built binary on small TS, Python and
//! Go files, at a git revision, and on missing or ambiguous names. Local git
//! only, no network.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const TS: &str = "export function add(a: number, b: number): number {\n  return a + b;\n}\n\nexport class Counter {\n  count = 0;\n\n  inc(): void {\n    this.count = add(this.count, 1);\n  }\n}\n";

const PY: &str = "def add(a, b):\n    return a + b\n\n\nclass Counter:\n    count = 0\n\n    def inc(self):\n        self.count = add(self.count, 1)\n";

const GO: &str = "package main\n\nfunc add(a, b int) int {\n\treturn a + b\n}\n\ntype Counter struct {\n\tcount int\n}\n\nfunc (c *Counter) Inc() {\n\tc.count = add(c.count, 1)\n}\n";

/// Human output mode, whatever agent harness runs the tests.
fn yonk(dir: &Path, args: &[&str]) -> Output {
    yonk_as(dir, args, "0")
}

/// `agent` is `YONK_AGENT`: `0` forces human output mode, `1` agent mode.
fn yonk_as(dir: &Path, args: &[&str], agent: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("YONK_AGENT", agent)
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

/// `(target, expected stdout)`: a function, a method (full and short name)
/// and a member or type, in each language.
#[test]
fn show_function_method_and_member() {
    let dir = Temp::new("kinds");
    dir.write("a.ts", TS);
    dir.write("a.py", PY);
    dir.write("a.go", GO);
    let cases: &[(&str, &str)] = &[
        (
            "a.ts::add",
            "# a.ts:1-3 fn add\nexport function add(a: number, b: number): number {\n  return a + b;\n}\n",
        ),
        (
            "a.ts::Counter.inc",
            "# a.ts:8-10 method Counter.inc\n  inc(): void {\n    this.count = add(this.count, 1);\n  }\n",
        ),
        (
            "a.ts::inc",
            "# a.ts:8-10 method Counter.inc\n  inc(): void {\n    this.count = add(this.count, 1);\n  }\n",
        ),
        ("a.ts::Counter.count", "# a.ts:6-6 method Counter.count\n  count = 0;\n"),
        (
            "a.ts::Counter",
            "# a.ts:5-11 class Counter\nexport class Counter {\n  count = 0;\n\n  inc(): void {\n    this.count = add(this.count, 1);\n  }\n}\n",
        ),
        ("a.py::add", "# a.py:1-2 fn add\ndef add(a, b):\n    return a + b\n"),
        (
            "a.py::Counter.inc",
            "# a.py:8-9 method Counter.inc\n    def inc(self):\n        self.count = add(self.count, 1)\n",
        ),
        ("a.py::Counter.count", "# a.py:6-6 method Counter.count\n    count = 0\n"),
        ("a.go::add", "# a.go:3-5 fn add\nfunc add(a, b int) int {\n\treturn a + b\n}\n"),
        (
            "a.go::Counter.Inc",
            "# a.go:11-13 method Counter.Inc\nfunc (c *Counter) Inc() {\n\tc.count = add(c.count, 1)\n}\n",
        ),
        (
            "a.go::Inc",
            "# a.go:11-13 method Counter.Inc\nfunc (c *Counter) Inc() {\n\tc.count = add(c.count, 1)\n}\n",
        ),
        (
            "a.go::Counter",
            "# a.go:7-9 type Counter\ntype Counter struct {\n\tcount int\n}\n",
        ),
    ];
    for (target, want) in cases {
        let got = stdout_ok(&yonk(&dir.0, &["show", target]));
        assert_eq!(&got, want, "yonk show {target}");
    }

    // --with-callers names the same-file entities that call it.
    for (target, caller) in [
        ("a.ts::add", "Counter.inc"),
        ("a.py::add", "Counter.inc"),
        ("a.go::add", "Counter.Inc"),
    ] {
        let got = stdout_ok(&yonk(&dir.0, &["show", "--with-callers", target]));
        assert!(
            got.ends_with(&format!("# callers: {caller}\n")),
            "{target}: {got}"
        );
    }
    let got = stdout_ok(&yonk(&dir.0, &["show", "--with-callers", "a.ts::inc"]));
    assert!(got.ends_with("# callers: none\n"), "{got}");

    // JSON carries the range, text and callers.
    let got = stdout_ok(&yonk(
        &dir.0,
        &["show", "--json", "--with-callers", "a.py::add"],
    ));
    let v: serde_json::Value = serde_json::from_str(&got).unwrap();
    assert_eq!(v["name"], "add");
    assert_eq!(v["kind"], "fn");
    assert_eq!(v["start"], 1);
    assert_eq!(v["end"], 2);
    assert_eq!(v["text"], "def add(a, b):\n    return a + b\n");
    assert_eq!(v["callers"], serde_json::json!(["Counter.inc"]));
}

/// A split TS/JS test suite and case: labelled `suite` and `case`, printed
/// with their names unescaped, and found by the printed name or the key.
#[test]
fn show_test_suites_and_cases() {
    let dir = Temp::new("suites");
    let src = "describe('res', function(){\n  describe('.send(body)', function(){\n    it('a/b', function(){\n      x();\n    })\n  })\n\n  it('ok', function(){})\n})\n";
    dir.write("a.test.js", src);
    let case = "# a.test.js:3-5 case describe('res').describe('.send(body)').it('a/b')\n    it('a/b', function(){\n      x();\n    })\n";
    for target in [
        "a.test.js::describe('res').describe('.send(body)').it('a/b')",
        "a.test.js::describe('res').describe('%2Esend(body)').it('a%2Fb')",
        "a.test.js::it('a%2Fb')",
    ] {
        assert_eq!(
            stdout_ok(&yonk(&dir.0, &["show", target])),
            case,
            "{target}"
        );
    }
    let suite = stdout_ok(&yonk(&dir.0, &["show", "a.test.js::describe('res')"]));
    assert!(
        suite.starts_with("# a.test.js:1-9 suite describe('res')\n"),
        "{suite}"
    );
    let nested = stdout_ok(&yonk(
        &dir.0,
        &["show", "a.test.js::describe('res').describe('.send(body)')"],
    ));
    assert!(
        nested.starts_with("# a.test.js:2-6 suite describe('res').describe('.send(body)')\n"),
        "{nested}"
    );
    let json = stdout_ok(&yonk(
        &dir.0,
        &[
            "show",
            "a.test.js::describe('res').describe('.send(body)').it('a/b')",
            "--json",
        ],
    ));
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["kind"], "case");
    assert_eq!(
        v["name"],
        "describe('res').describe('%2Esend(body)').it('a%2Fb')"
    );
    assert_eq!(
        v["display"],
        "describe('res').describe('.send(body)').it('a/b')"
    );
}

/// A `#` in a statement title prints as `#`, not `%23`, and `show` finds it by
/// either spelling; a literal `%23` stays distinct.
#[test]
fn show_hash_in_test_title() {
    let dir = Temp::new("hash");
    dir.write(
        "a.test.js",
        "it('issue #12', () => {});\nit('issue %2312', () => {});\n",
    );
    let out = stdout_ok(&yonk(&dir.0, &["outline", "a.test.js"]));
    assert!(out.contains("it('issue #12')"), "{out}");
    assert!(out.contains("it('issue %2312')"), "{out}");
    for (target, line) in [
        ("it('issue #12')", "it('issue #12', () => {});"),
        ("it('issue %252312')", "it('issue %2312', () => {});"),
    ] {
        let shown = stdout_ok(&yonk(&dir.0, &["show", &format!("a.test.js::{target}")]));
        assert!(shown.contains(line), "{target}: {shown}");
    }
    // The second title's display name equals the first's key: ambiguous, and says so.
    let amb = yonk(&dir.0, &["show", "a.test.js::it('issue %2312')"]);
    assert!(!amb.status.success());
}

#[test]
fn show_missing_suggests_names() {
    let dir = Temp::new("missing");
    dir.write("a.ts", TS);
    let out = yonk(&dir.0, &["show", "a.ts::Countr.inc"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("no entity `Countr.inc` in a.ts"), "{err}");
    assert!(err.contains("closest: Counter.inc"), "{err}");
    assert!(err.contains("yonk outline a.ts"), "{err}");

    let err = String::from_utf8_lossy(&yonk(&dir.0, &["show", "a.ts::ad"]).stderr).to_string();
    assert!(err.contains("closest: add"), "{err}");

    // Ambiguous: candidates listed, non-zero exit.
    dir.write(
        "b.py",
        "class A:\n    def run(self):\n        pass\n\n\nclass B:\n    def run(self):\n        pass\n",
    );
    let out = yonk(&dir.0, &["show", "b.py::run"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("ambiguous"), "{err}");
    assert!(
        err.contains("b.py::A.run") && err.contains("b.py::B.run"),
        "{err}"
    );
    let got = stdout_ok(&yonk(&dir.0, &["show", "b.py::B.run"]));
    assert!(got.starts_with("# b.py:7-8 method B.run\n"), "{got}");

    // Errors exit 1 without a panic: bad target, missing file, unsupported.
    dir.write("notes.txt", "hi\n");
    for target in ["a.ts", "nope.ts::x", "notes.txt::x", "::x"] {
        let out = yonk(&dir.0, &["show", target]);
        assert_eq!(out.status.code(), Some(1), "{target}");
        assert!(!out.stderr.is_empty(), "{target}");
    }
}

/// With `--json`, a name that is not in the file is a `yonk/error`
/// document on stdout, in human and in agent mode. The text on stderr and the
/// exit code are those of the text form without hints (`--json` prints none),
/// which prints nothing on stdout.
#[test]
fn show_json_reports_a_missing_name() {
    let dir = Temp::new("json-errors");
    dir.write("a.ts", TS);
    dir.write("empty.ts", "");
    let cases: &[(&str, &[&str])] = &[
        ("a.ts::ad", &["no entity `ad` in a.ts", "closest: add"]),
        ("empty.ts::f", &["no entity `f` in empty.ts (it has none)"]),
    ];
    for (target, parts) in cases {
        let text = yonk_as(&dir.0, &["show", target], "1");
        assert!(text.stdout.is_empty(), "{target}");
        for agent in ["0", "1"] {
            let out = yonk_as(&dir.0, &["show", target, "--json"], agent);
            assert_eq!(out.status.code(), Some(1), "{target}");
            assert_eq!(out.status.code(), text.status.code(), "{target}");
            assert_eq!(out.stderr, text.stderr, "{target}");
            let v: serde_json::Value = serde_json::from_slice(&out.stdout)
                .unwrap_or_else(|e| panic!("{target}: stdout is not one JSON document: {e}"));
            assert_eq!(v["schema"], "yonk/error", "{target}");
            assert_eq!(v["code"], "not-found", "{target}");
            assert_eq!(v["exit_code"], 1, "{target}");
            let message = v["message"].as_str().unwrap();
            assert!(!message.starts_with("yonk show"), "{message}");
            for part in *parts {
                assert!(message.contains(part), "{target}: {message}");
            }
        }
    }
}

/// A bare member name finds a Rust struct field (`S.field x`) and a JS
/// accessor (`C.get x`) when no entity has that exact name; a getter and
/// setter pair stays ambiguous; an exact name still wins (bead yonk-d1r9).
#[test]
fn show_bare_member_name_finds_field_and_accessor() {
    let dir = Temp::new("bare");
    dir.write(
        "a.rs",
        "pub struct S {\n    pub x: u32,\n    len: usize,\n}\n\nimpl S {\n    pub fn len(&self) -> usize {\n        self.len\n    }\n}\n",
    );
    dir.write(
        "a.ts",
        "export class C {\n  get x(): number {\n    return 1;\n  }\n  get y(): number {\n    return 2;\n  }\n  set y(v: number) {}\n}\n",
    );
    let cases: &[(&str, &str)] = &[
        (
            "a.rs::S.x",
            "# a.rs:2-2 method S.field x
",
        ),
        (
            "a.rs::x",
            "# a.rs:2-2 method S.field x
",
        ),
        (
            "a.rs::S.field x",
            "# a.rs:2-2 method S.field x
",
        ),
        // The method `len` is an exact match, so it wins over the field.
        (
            "a.rs::S.len",
            "# a.rs:7-9 method S.len
",
        ),
        (
            "a.rs::len",
            "# a.rs:7-9 method S.len
",
        ),
        (
            "a.rs::S.field len",
            "# a.rs:3-3 method S.field len
",
        ),
        (
            "a.ts::C.x",
            "# a.ts:2-4 method C.get x
",
        ),
        (
            "a.ts::x",
            "# a.ts:2-4 method C.get x
",
        ),
    ];
    for (target, head) in cases {
        let got = stdout_ok(&yonk(&dir.0, &["show", target]));
        assert!(got.starts_with(head), "yonk show {target}: {got}");
    }
    // Getter and setter of `y`: both listed, exit 2.
    let out = yonk(&dir.0, &["show", "a.ts::C.y"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("a.ts::C.get y") && err.contains("a.ts::C.set y"),
        "{err}"
    );
    // Still missing: no member `z`.
    assert_eq!(yonk(&dir.0, &["show", "a.rs::S.z"]).status.code(), Some(1));
}

/// The last part of an overload set's name is refused with every overload
/// listed, and each listed target shows its own (bead yonk-0qlup).
#[test]
fn show_bare_name_of_overloads_is_refused() {
    let dir = Temp::new("overloads");
    dir.write(
        "a.ts",
        "class C {\n  f(a: string): void;\n  f(a: any) {}\n}\n",
    );
    for args in [&["show", "a.ts::f"][..], &["show", "a.ts::f", "--json"]] {
        let out = yonk(&dir.0, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        for line in ["a.ts::C.f  (method 2-2)", "a.ts::C.f#2  (method 3-3)"] {
            assert!(err.contains(line), "{args:?}: {err}");
        }
    }
    for (target, want) in [
        (
            "a.ts::C.f",
            "# a.ts:2-2 method C.f\n  f(a: string): void;\n",
        ),
        ("a.ts::C.f#2", "# a.ts:3-3 method C.f#2\n  f(a: any) {}\n"),
    ] {
        assert_eq!(stdout_ok(&yonk(&dir.0, &["show", target])), want);
    }
}

/// Agent output mode drops the `hint:` line but keeps the error and the
/// closest names; `--output-mode human` brings the hint back.
#[test]
fn show_missing_hint_only_for_humans() {
    let dir = Temp::new("hint");
    dir.write("a.ts", TS);
    let target = ["show", "a.ts::Countr.inc"];
    let cases: [(&[&str], &str, bool); 4] = [
        (&[], "0", true),
        (&[], "1", false),
        (&["--output-mode", "agent"], "0", false),
        (&["--output-mode", "human"], "1", true),
    ];
    for (flags, agent, hint) in cases {
        let args: Vec<&str> = target.iter().chain(flags).copied().collect();
        let out = yonk_as(&dir.0, &args, agent);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("no entity `Countr.inc` in a.ts"), "{err}");
        assert!(err.contains("closest: Counter.inc"), "{err}");
        assert_eq!(
            err.contains("hint:"),
            hint,
            "{args:?} YONK_AGENT={agent}: {err}"
        );
        assert_eq!(err.contains("yonk outline a.ts"), hint, "{err}");
    }
    // A found entity prints the same in both modes.
    let human = stdout_ok(&yonk_as(&dir.0, &["show", "a.ts::add"], "0"));
    let agent = stdout_ok(&yonk_as(&dir.0, &["show", "a.ts::add"], "1"));
    assert_eq!(human, agent);
}

#[test]
fn show_at_rev() {
    let repo = Temp::new("rev");
    repo.git(&["init", "-q", "-b", "main"]);
    repo.write("src/a.go", GO);
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "v1"]);
    repo.write("src/a.go", &GO.replace("a + b", "a + b + 0"));

    let now = stdout_ok(&yonk(&repo.0, &["show", "src/a.go::add"]));
    assert!(now.contains("a + b + 0"), "{now}");
    let then = stdout_ok(&yonk(&repo.0, &["show", "--rev", "HEAD", "src/a.go::add"]));
    assert_eq!(
        then,
        "# src/a.go:3-5 fn add\nfunc add(a, b int) int {\n\treturn a + b\n}\n"
    );
    // Relative to the current directory at a revision too.
    let sub = stdout_ok(&yonk(
        &repo.0.join("src"),
        &["show", "--rev", "HEAD", "a.go::Inc"],
    ));
    assert!(
        sub.starts_with("# a.go:11-13 method Counter.Inc\n"),
        "{sub}"
    );
    // An entity added after the revision is missing there.
    repo.write(
        "src/a.go",
        &format!("{GO}\nfunc sub(a, b int) int {{\n\treturn a - b\n}}\n"),
    );
    assert!(yonk(&repo.0, &["show", "src/a.go::sub"]).status.success());
    let out = yonk(&repo.0, &["show", "--rev", "HEAD", "src/a.go::sub"]);
    assert_eq!(out.status.code(), Some(1));
}

/// A temp dir removed on drop.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-show-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .expect("git is installed");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `--with-callers` counts identifier nodes, not text: a call in a comment or
/// a string is not a caller, in each language.
#[test]
fn show_callers_ignore_comments_and_strings() {
    let dir = Temp::new("callers-syntax");
    dir.write(
        "c.ts",
        "export function add(a: number, b: number): number {\n  return a + b;\n}\n\nexport function noted(): string {\n  // add(1, 2) is not called here\n  return \"add(3, 4)\";\n}\n\nexport function real(): number {\n  return add(1, 2);\n}\n",
    );
    dir.write(
        "c.py",
        "def add(a, b):\n    return a + b\n\n\ndef noted():\n    # add(1, 2) is not called here\n    return \"add(3, 4)\"\n\n\ndef real():\n    return add(1, 2)\n",
    );
    dir.write(
        "c.go",
        "package main\n\nfunc add(a, b int) int {\n\treturn a + b\n}\n\nfunc noted() string {\n\t// add(1, 2) is not called here\n\treturn \"add(3, 4)\"\n}\n\nfunc real() int {\n\treturn add(1, 2)\n}\n",
    );
    for target in ["c.ts::add", "c.py::add", "c.go::add"] {
        let got = stdout_ok(&yonk(&dir.0, &["show", "--with-callers", target]));
        assert!(got.ends_with("# callers: real\n"), "{target}: {got}");
    }
}

/// A member of an interface with a dot in its name is asked for as it is shown
/// or as the source spells it, and no text shows the key's `%2E`.
#[test]
fn a_member_with_a_dot_in_its_name() {
    let dir = Temp::new("dotted-members");
    let src = "interface A {\n  [Symbol.iterator](): number;\n  [A.b]: number;\n}\n\ninterface D {\n  'x.y': number;\n  z: string;\n}\n\nclass C {\n  [A.b]() {}\n  'x.y'() {}\n}\n";
    dir.write("a.ts", src);
    for (asked, shown, line) in [
        ("A.[Symbol.iterator]", "A.[Symbol.iterator]", 2),
        ("[Symbol.iterator]", "A.[Symbol.iterator]", 2),
        ("A.[A.b]", "A.[A.b]", 3),
        ("A.[(A.b)]", "A.[A.b]", 3),
        ("D.'x.y'", "D.x.y", 7),
        ("D.\"x.y\"", "D.x.y", 7),
        ("D['x.y']", "D.x.y", 7),
        ("D.x.y", "D.x.y", 7),
        ("C.[A.b]", "C.[A.b]", 12),
        ("C.'x.y'", "C.'x.y'", 13),
    ] {
        let target = format!("a.ts::{asked}");
        for command in ["show", "context"] {
            let out = stdout_ok(&yonk(&dir.0, &[command, &target]));
            let head = out.lines().next().unwrap_or_default();
            assert!(head.starts_with(&format!("# a.ts:{line}-{line} ")), "{out}");
            assert!(head.ends_with(&format!(" {shown}")), "{asked}: {out}");
        }
        let json = stdout_ok(&yonk(&dir.0, &["show", &target, "--json"]));
        let json: serde_json::Value = serde_json::from_str(&json).unwrap();
        let name = json.get("display").unwrap_or(&json["name"]);
        assert_eq!(name, shown, "{asked}");
    }
    for missing in ["A.[Symbol.other]", "D.'x.z'", "A.'x.y'"] {
        let out = yonk(&dir.0, &["show", &format!("a.ts::{missing}")]);
        assert!(!out.status.success(), "{missing}");
        assert!(!String::from_utf8_lossy(&out.stderr).contains("%2E"));
    }
}

/// A member with a dot in its computed name is found without its owner too, as
/// one without a dot is.
#[test]
fn a_member_with_a_dot_in_its_name_without_its_owner() {
    let dir = Temp::new("dotted-members-alone");
    let src = "class C {\n  [A.b]() {}\n  get [A.g]() {\n    return 1;\n  }\n  [KEY]() {}\n}\n\ninterface I {\n  [A.c]: number;\n}\n\nclass D {\n  [A.two]() {}\n}\n\nclass E {\n  [A.two]() {}\n}\n";
    dir.write("a.ts", src);
    for (asked, shown, lines) in [
        ("[A.b]", "C.[A.b]", "2-2"),
        ("[A['b']]", "C.[A.b]", "2-2"),
        ("[ A.b ]", "C.[A.b]", "2-2"),
        ("[A.g]", "C.get [A.g]", "3-5"),
        ("get [A.g]", "C.get [A.g]", "3-5"),
        ("[KEY]", "C.[KEY]", "6-6"),
        ("[A.c]", "I.[A.c]", "10-10"),
        ("[A['c']]", "I.[A.c]", "10-10"),
    ] {
        for command in ["show", "context"] {
            let out = stdout_ok(&yonk(&dir.0, &[command, &format!("a.ts::{asked}")]));
            let head = out.lines().next().unwrap_or_default();
            assert!(head.starts_with(&format!("# a.ts:{lines} ")), "{out}");
            assert!(head.ends_with(&format!(" {shown}")), "{asked}: {out}");
        }
    }
    // No part of the name alone, and no guess between two.
    for (asked, said) in [("b]", "no entity"), ("[A.two]", "D.[A.two]")] {
        let out = yonk(&dir.0, &["show", &format!("a.ts::{asked}")]);
        assert!(!out.status.success(), "{asked}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(said), "{asked}: {err}");
    }
}

/// `['constructor']` is a member like any other in an interface, an object type
/// and an enum. In a class it is a method, and never means the constructor.
#[test]
fn a_member_named_constructor_in_brackets() {
    let dir = Temp::new("constructor-members");
    let src = "interface I {\n  [\"constructor\"]: 1;\n}\n\nenum F {\n  [\"constructor\"] = 1,\n}\n\ntype T = {\n  [\"constructor\"]: 1;\n  b: 2;\n};\n\nclass C {\n  constructor() {}\n  [\"constructor\"]() {}\n}\n\nclass D {\n  constructor() {}\n}\n\nclass M {\n  constructor() {}\n}\n\ninterface M {\n  [\"constructor\"]: 1;\n}\n";
    dir.write("a.ts", src);
    for (owner, line) in [("I", 2), ("F", 6), ("T", 10), ("C", 16), ("M", 28)] {
        for spelling in ["['constructor']", "[\"constructor\"]", ".['constructor']"] {
            let target = format!("a.ts::{owner}{spelling}");
            for command in ["show", "context"] {
                let out = stdout_ok(&yonk(&dir.0, &[command, &target]));
                let head = format!("# a.ts:{line}-{line} ");
                assert!(out.starts_with(&head), "{command} {target}: {out}");
            }
        }
    }
    // The constructor has one name only.
    let out = stdout_ok(&yonk(&dir.0, &["show", "a.ts::D.constructor"]));
    assert!(out.starts_with("# a.ts:20-20 "), "{out}");
    for spelling in ["['constructor']", ".[\"constructor\"]"] {
        let out = yonk(&dir.0, &["show", &format!("a.ts::D{spelling}")]);
        assert!(!out.status.success(), "D{spelling}");
    }
}
