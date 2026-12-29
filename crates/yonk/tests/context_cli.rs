//! `yonk context <path>::<entity>`: run the built binary on a small TS repo
//! where `add` has a caller in its own file, one in another file, and a test
//! that reaches it through that caller. Local git only, no network.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const MATH: &str = "export function add(a: number, b: number): number {\n  return a + b;\n}\n\nexport function twice(a: number): number {\n  return add(a, a);\n}\n\nexport function other(): number {\n  return 1;\n}\n";

const CALC: &str = "import { add } from \"./math\";\n\nexport function sum(xs: number[]): number {\n  let s = 0;\n  for (const x of xs) {\n    s = add(s, x);\n  }\n  return s;\n}\n\nexport function unrelated(): number {\n  return 2;\n}\n";

const TEST: &str = "import { sum } from \"./calc\";\n\ntest(\"sum\", () => {\n  expect(sum([1, 2])).toBe(3);\n});\n";

const OTHER_TEST: &str = "import { other } from \"./math\";\n\ntest(\"other\", () => {\n  expect(other()).toBe(1);\n});\n";

fn repo(name: &str) -> Temp {
    let dir = Temp::new(name);
    dir.write("src/math.ts", MATH);
    dir.write("src/calc.ts", CALC);
    dir.write("src/calc.test.ts", TEST);
    dir.write("src/other.test.ts", OTHER_TEST);
    let st = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir.0)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .expect("git runs");
    assert!(st.success());
    dir
}

fn yonk(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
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

#[test]
fn context_shows_entity_callers_and_test() {
    let dir = repo("full");
    let out = stdout_ok(&yonk(&dir.0, &["context", "src/math.ts::add"]));
    assert_eq!(
        out,
        "# src/math.ts:1-3 fn add\n\
         export function add(a: number, b: number): number {\n\
         \x20 return a + b;\n\
         }\n\
         # callers (2)\n\
         src/math.ts::twice  6: return add(a, a);\n\
         src/calc.ts::sum  6: s = add(s, x);\n\
         # tests (1)\n\
         src/calc.test.ts  vitest\n"
            .replace("vitest", &framework(&out))
    );
}

/// The test runner name the map reported (vitest or jest, depending on
/// discovery defaults), so the test does not pin it.
fn framework(out: &str) -> String {
    out.lines()
        .find_map(|l| l.strip_prefix("src/calc.test.ts  "))
        .unwrap_or("?")
        .to_string()
}

#[test]
fn context_budget_truncates_and_cursor_resumes() {
    // The global `--budget`/`--cursor` paging (agent_out) cuts context's
    // one-record-per-line output; the cursor resumes where it stopped.
    let dir = repo("budget");
    let full = stdout_ok(&yonk(&dir.0, &["context", "src/math.ts::add"]));
    assert!(!full.contains("truncated"), "{full}");

    let first = stdout_ok(&yonk(
        &dir.0,
        &["context", "src/math.ts::add", "--budget", "20"],
    ));
    let (shown, more) = first
        .rsplit_once("... truncated, ")
        .expect("a continuation line");
    assert!(shown.len() <= 20 * 4, "{first}");
    assert!(shown.len() < full.len());
    let cursor = more
        .trim()
        .rsplit_once("--cursor ")
        .map(|(_, c)| c.to_string())
        .expect("a cursor");

    let rest = stdout_ok(&yonk(
        &dir.0,
        &["context", "src/math.ts::add", "--cursor", &cursor],
    ));
    assert_eq!(format!("{shown}{rest}"), full);

    // A malformed cursor is an error, not a panic.
    let out = yonk(&dir.0, &["context", "src/math.ts::add", "--cursor", "x"]);
    assert!(!out.status.success());
}

/// The last part of an overload set's name is refused, as in `yonk show`.
#[test]
fn context_bare_name_of_overloads_is_refused() {
    let dir = repo("overloads");
    dir.write(
        "src/c.ts",
        "class C {\n  f(a: string): void;\n  f(a: any) {}\n}\n",
    );
    let out = yonk(&dir.0, &["context", "src/c.ts::f"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    for line in ["src/c.ts::C.f  (method)", "src/c.ts::C.f#2  (method)"] {
        assert!(err.contains(line), "{err}");
    }
}

#[test]
fn context_json_shape() {
    let dir = repo("json");
    let out = stdout_ok(&yonk(&dir.0, &["context", "src/math.ts::add", "--json"]));
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["path"], "src/math.ts");
    assert_eq!(v["name"], "add");
    assert_eq!(v["kind"], "fn");
    assert_eq!(v["start"], 1);
    assert_eq!(v["end"], 3);
    assert_eq!(
        v["source"],
        "export function add(a: number, b: number): number {\n  return a + b;\n}\n"
    );
    let callers = v["callers"].as_array().unwrap();
    assert_eq!(callers.len(), 2);
    assert_eq!(callers[1]["path"], "src/calc.ts");
    assert_eq!(callers[1]["entity"], "sum");
    assert_eq!(callers[1]["line"], 6);
    assert_eq!(callers[1]["text"], "s = add(s, x);");
    let tests = v["tests"].as_array().unwrap();
    assert_eq!(tests.len(), 1);
    assert_eq!(tests[0]["path"], "src/calc.test.ts");
    assert!(tests[0]["framework"].is_string());
    assert_eq!(out.lines().count(), 1, "one JSON document: {out}");
}

#[test]
fn context_missing_entity_exits_1() {
    let dir = repo("missing");
    let out = yonk(&dir.0, &["context", "src/math.ts::nope"]);
    assert_eq!(out.status.code(), Some(1));
    let out = yonk(&dir.0, &["context", "no-separator"]);
    assert_eq!(out.status.code(), Some(1));
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-context-{name}-{}", std::process::id()));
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
