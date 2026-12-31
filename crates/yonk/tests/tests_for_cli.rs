//! `yonk tests-for <path>::<entity>` end to end: the built binary against
//! the `yonk-core` verify fixtures (TS, Python, Go), copied into temp git
//! repos.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

fn fixture(lang: &str) -> PathBuf {
    test_support::manifest_dir()
        .join("../yonk-core/src/verify/fixtures")
        .join(lang)
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dest = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &dest);
        } else {
            std::fs::copy(entry.path(), dest).unwrap();
        }
    }
}

/// A git repo holding fixture `lang`, removed on drop.
struct Repo(PathBuf);

impl Repo {
    fn new(lang: &str) -> Repo {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("yonk-tests-for-{lang}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        copy_dir(&fixture(lang), &dir);
        let st = Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(&dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .expect("git is installed");
        assert!(st.success());
        Repo(dir)
    }

    fn run_in(&self, sub: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .arg("tests-for")
            .args(args)
            .current_dir(self.0.join(sub))
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .expect("yonk runs")
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_in("", args)
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stdout(out: &Output) -> String {
    assert!(
        out.status.success(),
        "exit {:?}, stderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout.clone()).unwrap()
}

fn lines(out: &Output) -> Vec<String> {
    stdout(out).lines().map(str::to_string).collect()
}

/// `(fixture, target, expected test ids)`.
const CASES: &[(&str, &str, &[&str])] = &[
    (
        "ts",
        "src/math.ts::add",
        &[
            "tests/add.test.ts",
            "tests/calc.test.ts",
            "tests/fmt.spec.ts",
        ],
    ),
    ("ts", "src/math.ts::Calc.sum", &["tests/calc.test.ts"]),
    ("ts", "src/greet.ts::greet", &["src/__tests__/greet.ts"]),
    ("ts", "src/greet.ts::other", &[]),
    ("py", "app/core.py::area", &["tests/test_area.py"]),
    (
        "py",
        "app/core.py::PI",
        &["tests/test_area.py", "tests/test_ring.py"],
    ),
    ("py", "app/util.py::noop", &[]),
    ("go", "geom/geom.go::Add", &["./geom"]),
    ("go", "geom/scale.go::Point.Scale", &["./geom", "./render"]),
    ("go", "render/render.go::Banner", &["./render"]),
    ("go", "geom/geom.go::Origin", &[]),
];

#[test]
fn each_entity_lists_exactly_its_reaching_tests() {
    for lang in ["ts", "py", "go"] {
        let repo = Repo::new(lang);
        for (_, target, want) in CASES.iter().filter(|c| c.0 == lang) {
            assert_eq!(lines(&repo.run(&[target])), *want, "{lang}: {target}");
        }
    }
}

#[test]
fn an_entity_no_test_reaches_prints_nothing_and_exits_0() {
    for (lang, target) in [
        ("ts", "src/greet.ts::other"),
        ("py", "app/util.py::noop"),
        ("go", "geom/geom.go::Origin"),
    ] {
        let repo = Repo::new(lang);
        for flags in [&[][..], &["--cmd"][..]] {
            let out = repo.run(&[&[target][..], flags].concat());
            assert_eq!(out.status.code(), Some(0), "{lang} {target} {flags:?}");
            assert!(out.stdout.is_empty(), "{lang} {target} {flags:?}");
        }
        let json: Value = serde_json::from_str(&stdout(&repo.run(&[target, "--json"]))).unwrap();
        assert_eq!(json["tests"], serde_json::json!([]));
    }
}

#[test]
fn cmd_prints_a_command_that_names_those_tests() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "ts",
            "src/math.ts::add",
            &["npx --no-install vitest run tests/add.test.ts tests/calc.test.ts tests/fmt.spec.ts"],
        ),
        (
            "py",
            "app/core.py::PI",
            &["pytest tests/test_area.py tests/test_ring.py"],
        ),
        (
            "go",
            "geom/scale.go::Point.Scale",
            // `render` has an unselected test file: only the selected
            // file's functions run (bead yonk-85m.12).
            &["go test ./geom", "go test ./render -run '^(TestShow)$'"],
        ),
    ];
    for (lang, target, want) in cases {
        let repo = Repo::new(lang);
        assert_eq!(
            lines(&repo.run(&[target, "--cmd"])),
            *want,
            "{lang}: {target}"
        );
    }
}

#[test]
fn json_lists_ids_paths_and_frameworks() {
    let repo = Repo::new("go");
    let json: Value =
        serde_json::from_str(&stdout(&repo.run(&["render/render.go::Show", "--json"]))).unwrap();
    assert_eq!(json["target"]["path"], "render/render.go");
    assert_eq!(json["target"]["entity"], "Show");
    assert_eq!(
        json["tests"],
        serde_json::json!([
            { "id": "./render", "path": "render/show_test.go", "framework": "go-test" }
        ])
    );
}

#[test]
fn paths_are_relative_to_the_current_directory_too() {
    let repo = Repo::new("py");
    assert_eq!(
        lines(&repo.run_in("app", &["core.py::area"])),
        ["tests/test_area.py"]
    );
    // A whole file: every test that loads it.
    assert_eq!(lines(&repo.run(&["app/core.py"])).len(), 4);
}

#[test]
fn unknown_paths_and_bad_targets_are_errors() {
    let repo = Repo::new("ts");
    for target in ["src/missing.ts::f", "package.json", "::f", "src/math.ts::"] {
        let out = repo.run(&[target]);
        assert_eq!(out.status.code(), Some(1), "{target}");
        assert!(out.stdout.is_empty(), "{target}");
        assert!(!out.stderr.is_empty(), "{target}");
    }
}

/// A member may be asked for as the source spells it.
#[test]
fn a_quoted_member_lists_the_tests_of_its_key() {
    let repo = Repo::new("ts");
    let path = repo.0.join("src/math.ts");
    let src = std::fs::read_to_string(&path).unwrap();
    assert!(src.contains(" sum("), "{src}");
    std::fs::write(&path, src.replacen(" sum(", " 'sum'(", 1)).unwrap();
    for name in ["Calc.sum", "Calc.'sum'", "Calc.\"sum\"", "Calc['sum']"] {
        let got = lines(&repo.run(&[&format!("src/math.ts::{name}")]));
        assert_eq!(got, ["tests/calc.test.ts"], "{name}");
    }
}
