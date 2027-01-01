//! `yonk verify --only <FILE>` end to end. Shims on `PATH` stand in for the
//! runners; pytest and go also run for real when they are installed.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::{Command, Output};

struct Repo {
    base: PathBuf,
    dir: PathBuf,
    bin: PathBuf,
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let st = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c"])
        .arg("commit.gpgsign=false")
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .expect("git is installed");
    assert!(st.success(), "git {args:?} failed");
}

/// pytest, Vitest and go tests, each with one that passes and one that fails
/// when the runner is real.
const FILES: &[(&str, &str)] = &[
    (
        "tests/test_a.py",
        "import pytest\n\ndef test_ok():\n    pass\n\ndef test_bad():\n    assert False\n\n@pytest.mark.parametrize('v', ['a b', '[x]'])\ndef test_param(v):\n    pass\n",
    ),
    ("tests/test_b.py", "def test_b():\n    pass\n"),
    ("web/package.json", "{\"devDependencies\": {\"vitest\": \"1\"}}\n"),
    (
        "web/a.test.ts",
        "import { test } from 'vitest'\ntest('a', () => {})\n",
    ),
    ("go.mod", "module example.com/m\n\ngo 1.20\n"),
    (
        "calc/calc_test.go",
        "package calc\n\nimport \"testing\"\n\nfunc TestOk(t *testing.T) {}\n\nfunc TestBad(t *testing.T) { t.Fatal(\"bad\") }\n",
    ),
];

impl Repo {
    fn new(name: &str) -> Repo {
        let base =
            std::env::temp_dir().join(format!("yonk-verify-only-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("repo");
        for (path, text) in FILES {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "init"]);
        let bin = base.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        Repo { base, dir, bin }
    }

    /// A fake runner that logs `program cwd args`. It exits with
    /// `$FAKE_EXIT`, or as pytest does for an id ending in `::gone`.
    #[cfg(unix)]
    fn shim(&self, program: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = self.bin.join(program);
        let script = format!(
            r#"#!/bin/sh
echo "{program} $(pwd) $*" >> '{log}'
missing=0
for a in "$@"; do
  case "$a" in *::gone) echo "ERROR: not found: $(pwd)/$a" >&2; missing=1;; esac
done
[ $missing = 1 ] && exit 4
exit ${{FAKE_EXIT:-0}}
"#,
            log = self.base.join("runner.log").display()
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn only(&self, list: &str, env: &[(&str, &str)], more: &[&str]) -> Output {
        let file = self.base.join("only.txt");
        std::fs::write(&file, list).unwrap();
        let mut paths = vec![self.bin.clone()];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(["verify", "--only"])
            .arg(&file)
            .args(more)
            .current_dir(&self.dir)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    /// What the shims ran, with the repository written as `.`.
    fn ran(&self) -> Vec<String> {
        let log = self.base.join("runner.log");
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(log);
        let root = self.dir.canonicalize().unwrap();
        let root = root.to_str().unwrap();
        text.lines().map(|l| l.replace(root, ".")).collect()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[cfg(unix)]
#[test]
fn runs_exactly_what_is_listed_with_each_runner() {
    let repo = Repo::new("exact");
    for program in ["pytest", "npx", "go"] {
        repo.shim(program);
    }
    let list = "tests/test_a.py::test_param[a b]\ntests/test_a.py::test_ok\ntests/test_b.py\n./web/a.test.ts\n./calc#TestOk\nexample.com/m/calc#TestBad\n";
    let out = repo.only(list, &[], &[]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        repo.ran(),
        [
            "pytest . tests/test_b.py",
            "pytest . tests/test_a.py::test_ok tests/test_a.py::test_param[a b]",
            "npx ./web --no-install vitest run a.test.ts",
            "go . test -run ^(TestBad|TestOk)$ ./calc",
        ]
    );
    // A failure in any runner is exit 1, and all of them still run.
    let out = repo.only(list, &[("FAKE_EXIT", "1")], &[]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(repo.ran().len(), 4);
    // The package form of `--list` runs the whole package.
    let out = repo.only("./calc\n./calc#TestOk\n", &[], &[]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(repo.ran(), ["go . test ./calc"]);
}

#[cfg(unix)]
#[test]
fn what_is_not_here_is_left_out() {
    let repo = Repo::new("missing");
    for program in ["pytest", "npx", "go"] {
        repo.shim(program);
    }
    let out = repo.only(
        "tests/test_new.py\ntests/test_new.py::test_x\nweb/new.test.ts\n./new\n./new#TestX\n",
        &[("FAKE_EXIT", "1")],
        &[],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stderr(&out).contains("none of the listed tests is here"));
    assert_eq!(repo.ran(), [""; 0]);
    // The id pytest can't find is dropped and the file's others run again.
    let out = repo.only(
        "tests/test_a.py::gone\ntests/test_a.py::test_ok\n",
        &[],
        &[],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("left out tests/test_a.py::gone"),
        "{}",
        stderr(&out)
    );
    assert_eq!(
        repo.ran(),
        [
            "pytest . tests/test_a.py::gone tests/test_a.py::test_ok",
            "pytest . tests/test_a.py::test_ok",
        ]
    );
    let out = repo.only("tests/test_a.py::gone\n", &[], &[]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(repo.ran().len(), 1);
}

#[cfg(unix)]
#[test]
fn nothing_runs_for_an_empty_list_a_bad_line_or_a_dry_run() {
    let repo = Repo::new("bad");
    for program in ["pytest", "npx", "go"] {
        repo.shim(program);
    }
    let out = repo.only("\n\n", &[], &[]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    // A good line first: the whole list is checked before anything runs.
    for bad in [
        "../x/test_a.py",
        "tests/../../test_a.py::t",
        "/etc/passwd",
        "-exec=id",
        "--pyargs::x",
        "./-x",
        "cargo --config a=b t",
        "go.mod",
        "nowhere.test/x#TestA",
    ] {
        let out = repo.only(&format!("tests/test_a.py\n{bad}\n"), &[], &[]);
        assert_eq!(out.status.code(), Some(2), "{bad}: {}", stderr(&out));
    }
    std::os::unix::fs::symlink(&repo.base, repo.dir.join("out")).unwrap();
    let out = repo.only("out/only.txt\n", &[], &[]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    let out = repo.only("tests/test_a.py\n", &[], &["--dry-run"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(out.stdout, b"tests/test_a.py\n");
    for flag in [
        &["--base", "main"][..],
        &["--list"],
        &["--why", "x"],
        &["--history", "1"],
        &["--learn"],
        &["--json"],
    ] {
        let out = repo.only("tests/test_a.py\n", &[], flag);
        assert_eq!(out.status.code(), Some(2), "{flag:?}: {}", stderr(&out));
    }
    assert_eq!(repo.ran(), [""; 0]);
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["verify", "--only", "no-such-file"])
        .current_dir(&repo.dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

/// pytest's starts are counted by a shim in front of the real one.
#[cfg(unix)]
#[test]
fn missing_tests_do_not_add_pytest_starts() {
    if !installed("pytest", "--version") {
        return;
    }
    let repo = Repo::new("starts");
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("pytest"))
        .find(|p| p.is_file())
        .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        let shim = repo.bin.join("pytest");
        std::fs::write(
            &shim,
            format!(
                "#!/bin/sh\necho start >> '{}'\nexec '{}' \"$@\"\n",
                repo.base.join("runner.log").display(),
                real.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let test = "tests/test_a.py";
    for missing in [1, 20] {
        // Parameters of one test, some of which are here.
        let mut list: String = (0..missing)
            .map(|n| format!("{test}::test_param[gone::{n}]\n"))
            .collect();
        list += &format!("{test}::test_param[a b]\n{test}::test_param[[x]]\n");
        // The second deselects every test: what is here is still found.
        for (addopts, ran) in [("", "2 passed"), ("-k nothing", "2 deselected")] {
            let out = repo.only(&list, &[("PYTEST_ADDOPTS", addopts)], &[]);
            let (err, shown) = (stderr(&out), String::from_utf8_lossy(&out.stdout));
            assert_eq!(out.status.code(), Some(0), "{err}");
            assert!(shown.contains(ran), "{shown}{err}");
            assert_eq!(err.matches(": pytest finds no such test").count(), missing);
            assert!(!err.contains("left out tests/test_a.py::test_param[a b]"));
            assert!(!err.contains("left out tests/test_a.py::test_param[[x]]"));
            assert_eq!(repo.ran().len(), 3, "{err}");
        }
        // Tests of their own: pytest names each, so no collection is needed.
        let mut list: String = (0..missing)
            .map(|n| format!("{test}::test_gone{n}\n"))
            .collect();
        list += &format!("{test}::test_bad\n");
        let out = repo.only(&list, &[], &[]);
        assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
        assert_eq!(repo.ran().len(), 2, "{}", stderr(&out));
        // Nothing of them is here: a run and a collection, and nothing to run.
        let list: String = (0..missing)
            .flat_map(|n| {
                [
                    format!("{test}::test_gone[{n}]\n"),
                    format!("{test}::TestNo::test_x{n}\n"),
                    format!("{test}::TestNo::test_x{n}[a]\n"),
                ]
            })
            .chain([format!("{test}::test_gone\n")])
            .collect();
        let out = repo.only(&list, &[], &[]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let left = stderr(&out).matches(": pytest finds no such test").count();
        assert_eq!(left, 3 * missing + 1, "{}", stderr(&out));
        assert!(repo.ran().len() <= 2, "{}", stderr(&out));
    }
}

fn installed(program: &str, arg: &str) -> bool {
    Command::new(program)
        .arg(arg)
        .output()
        .is_ok_and(|o| o.status.success())
}

#[test]
fn real_pytest_and_go() {
    let repo = Repo::new("real");
    let code = |list: &str| {
        let out = repo.only(list, &[], &[]);
        (out.status.code(), stderr(&out))
    };
    if installed("pytest", "--version") {
        for (list, want) in [
            ("tests/test_a.py::test_ok\ntests/test_b.py\n", 0),
            ("tests/test_a.py::test_bad\n", 1),
            (
                "tests/test_a.py::test_gone\ntests/test_a.py::test_ok\ntests/test_a.py::TestNo::test_x\n",
                0,
            ),
            // One parameter is here and one is not: pytest names neither.
            (
                "tests/test_a.py::test_param[[x]]\ntests/test_a.py::test_param[zz]\n",
                0,
            ),
            (
                "tests/test_a.py::test_gone\ntests/test_a.py::test_bad\n",
                1,
            ),
        ] {
            let (got, err) = code(list);
            assert_eq!(got, Some(want), "{list}: {err}");
        }
        // A file that no longer imports fails; it is not "left out".
        std::fs::write(repo.dir.join("tests/test_b.py"), "import no_such_module\n").unwrap();
        let (got, err) = code("tests/test_b.py::test_b\n");
        assert_eq!(got, Some(1), "{err}");
    }
    if installed("go", "version") {
        for (list, want) in [("./calc#TestOk\n", 0), ("example.com/m/calc#TestBad\n", 1)] {
            let (got, err) = code(list);
            assert_eq!(got, Some(want), "{list}: {err}");
        }
    }
}
