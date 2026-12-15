//! `yonk outline`: run the built binary on the fixture corpus, at a git
//! revision, and check the outline stays small. Local git only, no network.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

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

/// Snapshots of one TS, Python and Go fixture, plus a pass over every
/// fixture's `base.*` file: each supported one outlines, with ranges inside
/// the file and in source order.
#[test]
fn outline_ts_py_go() {
    let root = repo_root();
    let cases: &[(&str, &str)] = &[
        (
            "tests/fixtures/ts_class_methods/expected.ts",
            "class Counter 1-15\n  method count 2-2\n  method inc 4-6\n  method dec 8-10\n  method reset 12-14\n",
        ),
        (
            "tests/fixtures/ts_import_additions/expected.ts",
            "imports 1-4\nfn add 7-9\nfn sub 11-13\n",
        ),
        (
            "tests/fixtures/py_class_methods/expected.py",
            "class Counter 1-12\n  method __init__ 2-3\n  method inc 5-6\n  method dec 8-9\n  method reset 11-12\n",
        ),
        (
            "tests/fixtures/py_decorators/expected.py",
            "imports 1-1\nfn add 4-5\nfn mul 8-9\nfn sub 12-14\n",
        ),
        (
            "tests/fixtures/go_struct_methods/expected.go",
            "type Counter 3-5\n  type n 4-4\nmethod Counter.Inc 7-9\nmethod Counter.Dec 11-13\nmethod Counter.Reset 15-17\n",
        ),
    ];
    for (path, want) in cases {
        let got = stdout_ok(&yonk(&root, &["outline", path]));
        assert_eq!(&got, want, "outline of {path}");
    }

    // Several files at once get a header each.
    let got = stdout_ok(&yonk(
        &root,
        &[
            "outline",
            cases[1].0,
            "tests/fixtures/go_struct_methods/expected.go",
        ],
    ));
    assert_eq!(
        got,
        format!(
            "# {}\n{}# tests/fixtures/go_struct_methods/expected.go\n{}",
            cases[1].0, cases[1].1, cases[4].1
        )
    );

    // JSON: members nested under their class with full names.
    let got = stdout_ok(&yonk(&root, &["outline", "--json", cases[0].0]));
    let v: serde_json::Value = serde_json::from_str(&got).unwrap();
    let file = &v["files"][0];
    assert_eq!(file["language"], "typescript");
    assert_eq!(file["lines"], 15);
    let class = &file["entities"][0];
    assert_eq!(class["kind"], "class");
    assert_eq!(class["start"], 1);
    assert_eq!(class["end"], 15);
    assert_eq!(class["members"][1]["name"], "Counter.inc");
    assert_eq!(class["members"][1]["start"], 4);

    // The whole corpus: every base file in a supported language outlines.
    let mut seen = 0;
    for dir in std::fs::read_dir(root.join("tests/fixtures")).unwrap() {
        let dir = dir.unwrap().path();
        let Ok(files) = std::fs::read_dir(&dir) else {
            continue;
        };
        for f in files {
            let f = f.unwrap().path();
            let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("");
            let is_base = f.file_stem().and_then(|s| s.to_str()) == Some("base");
            if !is_base || !matches!(ext, "ts" | "tsx" | "js" | "jsx" | "py" | "go") {
                continue;
            }
            let path = f.to_str().unwrap();
            let lines = std::fs::read_to_string(&f).unwrap().lines().count();
            let out = stdout_ok(&yonk(&root, &["outline", "--json", path]));
            let v: serde_json::Value = serde_json::from_str(&out).unwrap();
            let file = &v["files"][0];
            assert!(file.get("error").is_none(), "{path}: {out}");
            let mut last = 0;
            for e in file["entities"].as_array().unwrap() {
                let (s, end) = (e["start"].as_u64().unwrap(), e["end"].as_u64().unwrap());
                assert!(s > last && s <= end && end as usize <= lines, "{path}: {e}");
                last = end;
            }
            seen += 1;
        }
    }
    assert!(seen > 50, "only {seen} fixtures outlined");
}

/// Unsupported files get one line with their line count; exit 0.
#[test]
fn outline_unsupported_file() {
    let dir = TempRepo::new("unsupported");
    dir.write("notes.txt", "one\ntwo\nthree\n");
    let got = stdout_ok(&yonk(&dir.0, &["outline", "notes.txt"]));
    assert_eq!(
        got,
        "notes.txt: unsupported language, 3 lines (no outline)\n"
    );
    // A missing file is an error, not a panic.
    let out = yonk(&dir.0, &["outline", "missing.ts"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("missing.ts"));
}

#[test]
fn outline_rev_reads_from_git() {
    let repo = TempRepo::new("rev");
    repo.git(&["init", "-q", "-b", "main"]);
    repo.write("src/a.py", "def old():\n    return 1\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "v1"]);
    repo.write(
        "src/a.py",
        "def new():\n    return 2\n\n\ndef other():\n    pass\n",
    );

    let now = stdout_ok(&yonk(&repo.0, &["outline", "src/a.py"]));
    assert_eq!(now, "fn new 1-2\nfn other 5-6\n");
    let then = stdout_ok(&yonk(&repo.0, &["outline", "--rev", "HEAD", "src/a.py"]));
    assert_eq!(then, "fn old 1-2\n");
    // Paths are relative to the current directory, also at a revision.
    let sub = stdout_ok(&yonk(
        &repo.0.join("src"),
        &["outline", "--rev", "HEAD", "a.py"],
    ));
    assert_eq!(sub, "fn old 1-2\n");
    // A path absent at the revision is an error.
    let out = yonk(&repo.0, &["outline", "--rev", "HEAD", "src/b.py"]);
    assert!(!out.status.success());
}

/// On a 500-line file the outline is under 5% of the file's bytes.
#[test]
fn outline_is_small() {
    let repo = TempRepo::new("small");
    let mut src = String::from("import { readFile } from \"node:fs/promises\";\n\n");
    let mut i = 0;
    while src.lines().count() < 490 {
        src.push_str(&format!(
            "/**\n\
             \x20* Load record {i} and validate its fields before use.\n\
             \x20* @param path the file to read\n\
             \x20* @returns the weighted total of its values\n\
             \x20*/\n\
             export async function loadRecord{i}(path: string): Promise<number> {{\n\
             \x20 const text = await readFile(path, \"utf8\");\n\
             \x20 const lines = text.split(\"\\n\").filter((l) => l.length > 0);\n\
             \x20 if (lines.length === 0) {{\n\
             \x20   return 0;\n\
             \x20 }}\n\
             \x20 let total = 0;\n\
             \x20 for (const line of lines) {{\n\
             \x20   const value = Number.parseInt(line.trim(), 10);\n\
             \x20   if (Number.isNaN(value)) {{\n\
             \x20     throw new Error(`bad value in ${{path}}: ${{line}}`);\n\
             \x20   }}\n\
             \x20   total += value * {i};\n\
             \x20 }}\n\
             \x20 return total;\n\
             }}\n\n"
        ));
        i += 1;
    }
    let lines = src.lines().count();
    assert!((490..=510).contains(&lines), "{lines} lines");
    repo.write("big.ts", &src);
    let out = stdout_ok(&yonk(&repo.0, &["outline", "big.ts"]));
    assert_eq!(out.lines().count(), i + 1, "{out}");
    assert!(
        out.len() * 20 < src.len(),
        "outline is {} bytes for a {}-byte file",
        out.len(),
        src.len()
    );
}

/// A temp dir removed on drop.
struct TempRepo(PathBuf);

impl TempRepo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-outline-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempRepo(dir)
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

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
