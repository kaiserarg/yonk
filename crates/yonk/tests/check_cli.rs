//! `yonk check`: run the built binary against real git merges. Local git
//! only, no network. The main case is YonkBench's `py-rename-vs-new-caller`
//! pair: a rename in one file and a new caller of the old name in another,
//! which git (and the per-file merge driver) merges cleanly.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::{Command, Output};

/// A temp git repo, removed on drop.
struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-check-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn git_out(&self, args: &[&str]) -> Output {
        Command::new("git")
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .expect("git is installed")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.git_out(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    fn check(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .arg("check")
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .expect("run yonk check")
    }
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("bad JSON ({e}): {}", stdout(o)))
}

/// The `py-rename-vs-new-caller` pair: `rename` renames `net` to `net_price`
/// in every current caller, `summary` adds a new caller of `net` in a new
/// file. Leaves `main` checked out with the `summary` branch unmerged.
fn rename_vs_new_caller(name: &str) -> Repo {
    let r = Repo::new(name);
    r.write(
        "prices.py",
        "def net(gross):\n    return round(gross / 1.2, 2)\n",
    );
    r.write(
        "report.py",
        "from prices import net\n\n\ndef line(gross):\n    return f\"net {net(gross)}\"\n",
    );
    r.write("notes file.txt", "a file name with a space\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "summary"]);
    r.write(
        "summary.py",
        "from prices import net\n\n\ndef total_net(grosses):\n    return sum(net(g) for g in grosses)\n",
    );
    r.commit("summary");
    r.git(&["checkout", "-q", "main"]);
    r.write(
        "prices.py",
        "def net_price(gross):\n    return round(gross / 1.2, 2)\n",
    );
    r.write(
        "report.py",
        "from prices import net_price\n\n\ndef line(gross):\n    return f\"net {net_price(gross)}\"\n",
    );
    r.commit("rename");
    r
}

#[test]
fn flags_rename_in_one_file_and_new_caller_in_another() {
    let r = rename_vs_new_caller("rename");
    // Git merges this cleanly: the two sides touch different files.
    r.git(&["merge", "-q", "--no-edit", "summary"]);

    for args in [&[][..], &["HEAD"][..]] {
        let out = r.check(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stdout(&out));
        let text = stdout(&out);
        assert!(
            text.contains("summary.py: broken-reference: `net` was renamed or deleted by ours"),
            "{text}"
        );
        assert!(text.contains("may be broken"), "{text}");
    }

    let out = r.check(&["--json"]);
    assert_eq!(out.status.code(), Some(2));
    let v = json(&out);
    assert_eq!(v["clear"], false);
    assert_eq!(v["merge"], r.git(&["rev-parse", "HEAD"]));
    assert_eq!(v["ours"], r.git(&["rev-parse", "HEAD^1"]));
    assert_eq!(v["theirs"], r.git(&["rev-parse", "HEAD^2"]));
    assert_eq!(v["base"], r.git(&["merge-base", "HEAD^1", "HEAD^2"]));
    assert_eq!(v["files"], 3); // prices.py, report.py, summary.py
    let findings = v["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "{findings:#?}");
    assert_eq!(findings[0]["path"], "summary.py");
    assert_eq!(findings[0]["kind"], "broken-reference");
    assert_eq!(findings[0]["symbol"], "net");
    assert_eq!(findings[0]["side"], "ours");
}

#[test]
fn checks_an_older_merge_by_revision() {
    let r = rename_vs_new_caller("older");
    r.git(&["merge", "-q", "--no-edit", "summary"]);
    let merge = r.git(&["rev-parse", "HEAD"]);
    r.write("later.txt", "later\n");
    r.commit("later");
    // HEAD is no longer a merge, but the merge commit can still be named.
    assert_eq!(r.check(&[]).status.code(), Some(1));
    let out = r.check(&[&merge]);
    assert_eq!(out.status.code(), Some(2), "{}", stdout(&out));
}

#[test]
fn checks_a_merge_in_progress_against_the_working_tree() {
    let r = rename_vs_new_caller("progress");
    r.git(&["merge", "-q", "--no-commit", "--no-ff", "summary"]);
    let out = r.check(&["--json"]);
    assert_eq!(out.status.code(), Some(2), "{}", stdout(&out));
    let v = json(&out);
    assert!(v["merge"].is_null());
    assert_eq!(v["findings"][0]["path"], "summary.py");

    // Fix the new caller in the working tree before committing: clear.
    r.write(
        "summary.py",
        "from prices import net_price\n\n\ndef total_net(grosses):\n    return sum(net_price(g) for g in grosses)\n",
    );
    let out = r.check(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    assert!(stdout(&out).contains("clear"));
}

#[test]
fn unrelated_changes_are_clear() {
    let r = Repo::new("clear");
    r.write("a.py", "def a():\n    return 1\n");
    r.write("b.py", "def b():\n    return 2\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "side"]);
    r.write("dir with space/c.py", "def c():\n    return b()\n");
    r.commit("side");
    r.git(&["checkout", "-q", "main"]);
    r.write("a.py", "def a():\n    return 10\n");
    // Move `b` to another file: still defined, so the new caller is fine.
    r.git(&["rm", "-q", "b.py"]);
    r.write(
        "b2.py",
        "def b():\n    return 2\n\n\ndef other():\n    return 0\n",
    );
    r.commit("main");
    r.git(&["merge", "-q", "--no-edit", "side"]);
    let out = r.check(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    assert!(
        stdout(&out).contains("clear, no semantic break"),
        "{}",
        stdout(&out)
    );
}

#[test]
fn both_edited_only_fails_with_strict() {
    let r = Repo::new("strict");
    let base =
        "def f(x):\n    a = 1\n    b = 2\n    c = 3\n    d = 4\n    return a + b + c + d + x\n";
    r.write("f.py", base);
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "side"]);
    r.write("f.py", &base.replace("a = 1", "a = 10"));
    r.commit("side");
    r.git(&["checkout", "-q", "main"]);
    r.write("f.py", &base.replace("d = 4", "d = 40"));
    r.commit("main");
    r.git(&["merge", "-q", "--no-edit", "side"]);

    let out = r.check(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    assert!(
        stdout(&out).contains("f.py: both-edited"),
        "{}",
        stdout(&out)
    );
    assert_eq!(json(&r.check(&["--json"]))["clear"], true);

    let out = r.check(&["--strict"]);
    assert_eq!(out.status.code(), Some(2), "{}", stdout(&out));
    assert_eq!(json(&r.check(&["--strict", "--json"]))["clear"], false);
}

/// Prometheus f6beddd492fd (fixture `tests/fixtures/go_both_add_resolved_to_one`):
/// both sides add a different `labelNameRequiresQuoting`, the merge
/// conflicts, and the person keeps one. Nothing is defined twice, so the
/// check must not block the merge (it used to exit 2 on a
/// `duplicate-definition`); it is a review hint, failing only with `--strict`.
#[test]
fn different_additions_resolved_to_one_do_not_block() {
    let fx = test_support::manifest_dir().join("../../tests/fixtures/go_both_add_resolved_to_one");
    let read = |f: &str| std::fs::read_to_string(fx.join(f)).unwrap();
    let r = Repo::new("resolved-to-one");
    r.write("promql/parser/printer.go", &read("base.go"));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "side"]);
    r.write("promql/parser/printer.go", &read("theirs.go"));
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write("promql/parser/printer.go", &read("ours.go"));
    r.commit("ours");
    let merge = r.git_out(&["merge", "-q", "--no-edit", "side"]);
    assert!(!merge.status.success(), "the merge must conflict");
    r.write("promql/parser/printer.go", &read("resolved.go"));
    r.commit("merge, keeping theirs");

    let out = r.check(&["--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    let v = json(&out);
    assert_eq!(v["clear"], true);
    let findings = v["findings"].as_array().unwrap();
    assert!(
        findings.iter().all(|f| f["kind"] != "duplicate-definition"),
        "{findings:#?}"
    );
    assert!(
        findings
            .iter()
            .any(|f| f["kind"] == "both-edited" && f["symbol"] == "labelNameRequiresQuoting"),
        "{findings:#?}"
    );
    let out = r.check(&["--strict"]);
    assert_eq!(out.status.code(), Some(2), "{}", stdout(&out));
}

#[test]
fn errors_exit_1() {
    let r = Repo::new("errors");
    r.write("a.py", "def a():\n    return 1\n");
    r.commit("base");
    let out = r.check(&[]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("not a merge commit"), "{err}");

    let out = r.check(&["no-such-rev"]);
    assert_eq!(out.status.code(), Some(1));

    let outside = std::env::temp_dir().join(format!("yonk-check-norepo-{}", std::process::id()));
    std::fs::create_dir_all(&outside).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .arg("check")
        .current_dir(&outside)
        .env("GIT_CEILING_DIRECTORIES", std::env::temp_dir())
        .env_remove("GIT_DIR")
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&outside);
    assert_eq!(out.status.code(), Some(1));
}

/// The flask b78b5a2 fixture (`tests/fixtures/py_wrap_vs_delete`) end to
/// end: the merge conflicts, and once it is resolved the naive way (keep the
/// wrapped `__getattr__`, without the `import typing as t` ours dropped) as
/// `resolved.py`, `yonk check` on the merge in progress flags `t`.
#[test]
fn flags_the_flask_wrap_vs_delete_resolution() {
    let fx = test_support::manifest_dir().join("../../tests/fixtures/py_wrap_vs_delete");
    let read = |f: &str| std::fs::read_to_string(fx.join(f)).unwrap();
    let r = Repo::new("flask");
    r.write("src/flask/__init__.py", &read("base.py"));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "wrap"]);
    r.write("src/flask/__init__.py", &read("theirs.py"));
    r.commit("wrap __getattr__ in if not t.TYPE_CHECKING");
    r.git(&["checkout", "-q", "main"]);
    r.write("src/flask/__init__.py", &read("ours.py"));
    r.commit("drop __getattr__ and typing");

    let merge = r.git_out(&["merge", "-q", "--no-edit", "wrap"]);
    assert!(!merge.status.success(), "the merge must conflict");
    r.write("src/flask/__init__.py", &read("resolved.py"));

    let out = r.check(&["--json"]);
    assert_eq!(out.status.code(), Some(2), "{}", stdout(&out));
    let v = json(&out);
    assert!(v["merge"].is_null());
    let findings = v["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "{findings:#?}");
    assert_eq!(findings[0]["path"], "src/flask/__init__.py");
    assert_eq!(findings[0]["kind"], "broken-reference");
    assert_eq!(findings[0]["symbol"], "t");
    assert_eq!(findings[0]["side"], "ours");

    // Restoring the import clears it.
    r.write(
        "src/flask/__init__.py",
        &format!("import typing as t\n\n{}", read("resolved.py")),
    );
    let out = r.check(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
}

/// Bead yonk-7f1z (nest f0c95c8): ours deletes `const jsonCodec` and its
/// uses, theirs adds a test that calls it. Git merges cleanly and the merge
/// commit calls a name nothing defines; `yonk check` flags it.
#[test]
fn flags_the_nest_deleted_const_still_used() {
    let fx = test_support::manifest_dir()
        .join("../../tests/fixtures/bench_regress_nest_f0c95c8_nats_record_serializer_spec");
    let read = |f: &str| std::fs::read_to_string(fx.join(f)).unwrap();
    let file = "packages/microservices/test/serializers/nats-record.serializer.spec.ts";
    let r = Repo::new("nest-jsoncodec");
    r.write(file, &read("base.ts"));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "headers"]);
    r.write(file, &read("theirs.ts"));
    r.commit("test packet headers");
    r.git(&["checkout", "-q", "main"]);
    r.write(file, &read("ours.ts"));
    r.commit("move to @nats-io/nats-core, drop jsonCodec");
    r.git(&["merge", "-q", "--no-edit", "headers"]);
    assert_eq!(
        std::fs::read_to_string(r.0.join(file)).unwrap(),
        read("expected.ts")
    );

    let out = r.check(&["--json"]);
    assert_eq!(out.status.code(), Some(2), "{}", stdout(&out));
    let v = json(&out);
    let findings = v["findings"].as_array().unwrap();
    assert!(
        findings.iter().any(|f| f["path"] == file
            && f["kind"] == "broken-reference"
            && f["symbol"] == "jsonCodec"
            && f["side"] == "ours"),
        "{findings:#?}"
    );
}

/// Bead yonk-emxk (same nest f0c95c8 merge): ours drops chai's `expect`
/// import but keeps calling `expect` (jest's global), and theirs' new test
/// calls it too. `expect` is ambient on ours, not lost: `yonk check` must
/// not report it, while still reporting `jsonCodec`.
#[test]
fn does_not_flag_the_nest_test_runner_global_expect() {
    let fx = test_support::manifest_dir()
        .join("../../tests/fixtures/bench_regress_nest_f0c95c8_nats_record_serializer_spec");
    let read = |f: &str| std::fs::read_to_string(fx.join(f)).unwrap();
    let file = "packages/microservices/test/serializers/nats-record.serializer.spec.ts";
    let r = Repo::new("nest-expect");
    r.write(file, &read("base.ts"));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "headers"]);
    r.write(file, &read("theirs.ts"));
    r.commit("test packet headers");
    r.git(&["checkout", "-q", "main"]);
    r.write(file, &read("ours.ts"));
    r.commit("move to jest and @nats-io/nats-core");
    r.git(&["merge", "-q", "--no-edit", "headers"]);

    let out = r.check(&["--json"]);
    let v = json(&out);
    let findings = v["findings"].as_array().unwrap();
    assert!(
        !findings
            .iter()
            .any(|f| f["kind"] == "broken-reference" && f["symbol"] == "expect"),
        "{findings:#?}"
    );
    assert!(
        findings
            .iter()
            .any(|f| f["kind"] == "broken-reference" && f["symbol"] == "jsonCodec"),
        "{findings:#?}"
    );
}

/// Bead yonk-x9h4: a `go.mod` neither side changed is still read, so Go
/// import paths resolve exactly in every check. Ours adds a parameter to
/// `util.F`; theirs adds a one-argument call through `imp`. The module's own
/// `example.com/m/util` is that package (an arity break); an external
/// `github.com/other/util` is not, though its last element names the
/// directory `util`. Checked as a merge commit and in PR mode.
#[test]
fn unchanged_go_mod_resolves_go_imports_exactly() {
    for (imp, broken) in [
        ("example.com/m/util", true),
        ("github.com/other/util", false),
    ] {
        let r = Repo::new(&format!("gomod-{broken}"));
        r.write("go.mod", "module example.com/m\n\ngo 1.22\n");
        r.write(
            "util/util.go",
            "package util\n\nfunc F(a int) int {\n\treturn a\n}\n",
        );
        let main = |body: &str| {
            format!("package main\n\nimport \"{imp}\"\n\nfunc Main() int {{\n\treturn {body}\n}}\n")
        };
        r.write("cmd/main.go", &main("0"));
        r.commit("base");
        r.git(&["checkout", "-q", "-b", "caller"]);
        r.write("cmd/main.go", &main("util.F(1)"));
        r.commit("caller");
        r.git(&["checkout", "-q", "main"]);
        r.write(
            "util/util.go",
            "package util\n\nfunc F(a, b int) int {\n\treturn a + b\n}\n",
        );
        r.commit("signature");
        r.git(&["merge", "-q", "--no-edit", "caller"]);

        for args in [
            &["--json"][..],
            &["--json", "--base", "main~1", "--head", "caller"][..],
        ] {
            let out = r.check(args);
            let v = json(&out);
            let arity: Vec<_> = v["findings"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|f| f["kind"] == "arity-mismatch")
                .collect();
            assert_eq!(
                !arity.is_empty(),
                broken,
                "{imp} {args:?}: {}",
                stdout(&out)
            );
            assert_eq!(
                out.status.code(),
                Some(if broken { 2 } else { 0 }),
                "{imp} {args:?}"
            );
            if let Some(f) = arity.first() {
                assert_eq!(f["path"], "cmd/main.go");
            }
        }
    }
}

/// Bead yonk-hpd5: a decorator module the merge did not change is read
/// from the repository, so a call through a project's pass-through
/// decorator imported from it is still checked. Ours adds a parameter to
/// `g`; theirs adds a one-argument call. A decorator that changes the
/// signature keeps it Unknown: no finding.
#[test]
fn unchanged_decorator_module_is_read_from_the_repository() {
    let passthrough = "import functools\n\n\ndef logged(fn):\n    @functools.wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n";
    let changes = "def logged(fn):\n    return lambda *a: fn(1, *a)\n";
    for (deco, broken) in [(passthrough, true), (changes, false)] {
        let r = Repo::new(&format!("pydeco-{broken}"));
        r.write("app/__init__.py", "");
        r.write("app/deco.py", deco);
        let views = |sig: &str, call: &str| {
            format!("from .deco import logged\n\n\n@logged\ndef g({sig}):\n    return 0\n\n\ndef main():\n    return {call}\n")
        };
        r.write("app/views.py", &views("a", "0"));
        r.commit("base");
        r.git(&["checkout", "-q", "-b", "caller"]);
        r.write("app/views.py", &views("a", "g(1)"));
        r.commit("caller");
        r.git(&["checkout", "-q", "main"]);
        r.write("app/views.py", &views("a, b", "0"));
        r.commit("signature");
        r.git(&["merge", "-q", "--no-edit", "caller"]);
        let out = r.check(&["--json"]);
        let v = json(&out);
        let arity = v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["kind"] == "arity-mismatch" && f["path"] == "app/views.py");
        assert_eq!(arity, broken, "{}", stdout(&out));
        assert_eq!(v["files"], 1, "only views.py changed");
    }
}

/// One branch adds an abstract method to a class in `base.py`, the other a
/// subclass without it in `t.py`. Git merges the two files cleanly.
#[test]
fn flags_a_python_subclass_missing_an_abstract_method_of_an_imported_base() {
    let r = Repo::new("pyabc");
    let base = "from abc import ABC, abstractmethod\n\n\nclass I(ABC):\n    @abstractmethod\n    def a(self): ...\n";
    let user = "from base import I\n\nx = 1\n";
    r.write("base.py", base);
    r.write("t.py", user);
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "subclass"]);
    r.write(
        "t.py",
        &format!("{user}\n\nclass T(I):\n    def a(self):\n        return 1\n\n\nt = T()\n"),
    );
    r.commit("subclass");
    r.git(&["checkout", "-q", "main"]);
    r.write(
        "base.py",
        &format!("{base}\n    @abstractmethod\n    def b(self): ...\n"),
    );
    r.commit("abstract method");
    r.git(&["merge", "-q", "--no-edit", "subclass"]);

    let out = r.check(&["--json"]);
    assert_eq!(out.status.code(), Some(2), "{}", stdout(&out));
    let v = json(&out);
    assert_eq!(v["clear"], false);
    let findings = v["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "{v}");
    assert_eq!(findings[0]["path"], "t.py");
    assert_eq!(findings[0]["kind"], "missing-field");
    assert_eq!(findings[0]["symbol"], "T");
    assert_eq!(findings[0]["side"], "ours");
}

/// A Java class moved to another package and a new import of it from the old
/// one (bead yonk-g4j6f). An unchanged file that still declares the class in
/// another source tree keeps the check silent.
#[test]
fn java_import_of_a_moved_class() {
    let class = |package: &str| format!("package {package};\n\npublic class K {{\n}}\n");
    for twin in [false, true] {
        for mover_is_ours in [false, true] {
            let r = Repo::new(&format!("java-moved-{twin}-{mover_is_ours}"));
            r.write("a/src/main/java/p/K.java", &class("p"));
            if twin {
                r.write("b/src/main/java/p/K.java", &class("p"));
            }
            r.commit("base");
            r.git(&["checkout", "-q", "-b", "mover"]);
            r.git(&["rm", "-q", "a/src/main/java/p/K.java"]);
            r.write("a/src/main/java/q/K.java", &class("q"));
            r.commit("move");
            r.git(&["checkout", "-q", "-b", "user", "main"]);
            r.write(
                "a/src/main/java/r/B.java",
                "package r;\n\nimport p.K;\n\npublic class B {\n    K k;\n}\n",
            );
            r.commit("import");
            let (ours, theirs) = if mover_is_ours {
                ("mover", "user")
            } else {
                ("user", "mover")
            };
            r.git(&["checkout", "-q", ours]);
            r.git(&["merge", "-q", "--no-edit", theirs]);
            let out = r.check(&[]);
            let text = stdout(&out);
            let code = if twin { 0 } else { 2 };
            assert_eq!(out.status.code(), Some(code), "{ours} <- {theirs}: {text}");
            assert_eq!(text.contains("moved `p.K` to `q.K`"), !twin, "{text}");
        }
    }
}
