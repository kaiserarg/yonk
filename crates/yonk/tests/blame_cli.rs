//! `yonk blame <path>::<entity>`: run the built binary in temp repos.
//! Local git only.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A temp repo, removed on drop.
struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-blame-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(self.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Ann")
            .env("GIT_AUTHOR_EMAIL", "a@example.com")
            .env("GIT_COMMITTER_NAME", "Ann")
            .env("GIT_COMMITTER_EMAIL", "a@example.com")
            .output()
            .expect("git is installed");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Write `rel` and commit everything; returns the short sha.
    fn commit(&self, rel: &str, text: &str, msg: &str) -> String {
        let p = self.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
        self.git(&["rev-parse", "--short=7", "HEAD"])
    }

    fn yonk(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(self.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.yonk(args);
        assert!(
            out.status.success(),
            "yonk {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
}

/// A TS file with `foo` and `bar` returning the given values.
fn ts(foo_ret: &str, bar_ret: &str) -> String {
    format!(
        "export function foo() {{\n  return {foo_ret};\n}}\n\nexport function bar() {{\n  return {bar_ret};\n}}\n"
    )
}

#[test]
fn blame_lists_commits_that_touched_entity() {
    let r = Repo::new("touched");
    let c1 = r.commit("src/a.ts", &ts("1", "1"), "add foo and bar");
    let _c2 = r.commit("src/a.ts", &ts("1", "2"), "tweak bar");
    let c3 = r.commit(
        "src/a.ts",
        &ts("2", "2"),
        "fix foo\n\nWhy it was wrong.\n\nBead: yonk-42",
    );
    let _c4 = r.commit("src/a.ts", &ts("2", "3"), "tweak bar again");
    let _c5 = r.commit("other.py", "def x():\n    pass\n", "unrelated file");
    let c6 = r.commit("src/a.ts", &ts("3", "3"), "foo returns 3");

    let out = r.ok(&["blame", "src/a.ts::foo"]);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert!(lines[0].starts_with(&format!("{c6} ")), "{out}");
    assert!(lines[0].ends_with(" Ann foo returns 3"), "{out}");
    assert!(lines[1].starts_with(&format!("{c3} ")), "{out}");
    assert!(lines[1].ends_with(" Ann fix foo (Bead: yonk-42)"), "{out}");
    assert!(lines[2].starts_with(&format!("{c1} ")), "{out}");
    assert!(lines[2].ends_with("[added foo]"), "{out}");
    assert!(
        !out.contains("tweak bar"),
        "commits that only touched bar are left out:\n{out}"
    );

    // --limit stops early.
    let out = r.ok(&["blame", "src/a.ts::foo", "--limit", "1"]);
    assert_eq!(out.lines().count(), 1, "{out}");
    assert!(out.starts_with(&c6), "{out}");

    // --json carries the same commits.
    let v: serde_json::Value =
        serde_json::from_str(&r.ok(&["blame", "src/a.ts::foo", "--json"])).unwrap();
    let commits = v["commits"].as_array().unwrap();
    assert_eq!(commits.len(), 3);
    assert_eq!(commits[1]["bead"], "yonk-42");
    assert_eq!(commits[1]["change"], "modified");
    assert_eq!(commits[2]["change"], "added");
    assert!(commits[0]["sha"].as_str().unwrap().starts_with(&c6));

    // bar sees its own commits only.
    let out = r.ok(&["blame", "src/a.ts::bar"]);
    assert_eq!(out.lines().count(), 3, "{out}");
    assert!(!out.contains("fix foo"), "{out}");

    // A missing entity is an error, not an empty list.
    let out = r.yonk(&["blame", "src/a.ts::nope"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("nope"));
}

#[test]
fn blame_follows_in_file_rename() {
    let r = Repo::new("rename");
    let body = |name: &str, extra: &str| {
        format!(
            "def {name}(items):\n    total = 0\n    for item in items:\n        total += item.price * item.qty\n    {extra}return total\n\n\ndef other():\n    return 0\n"
        )
    };
    let c1 = r.commit("app.py", &body("compute", ""), "add compute");
    let c2 = r.commit(
        "app.py",
        &body("compute", "total = round(total, 2)\n    "),
        "round compute",
    );
    let _c3 = r.commit(
        "app.py",
        &body("compute", "total = round(total, 2)\n    ").replace("return 0", "return 1"),
        "touch other",
    );
    let c4 = r.commit(
        "app.py",
        &body("cart_total", "total = round(total, 2)\n    ").replace("return 0", "return 1"),
        "rename compute to cart_total",
    );
    // And the file itself moves.
    r.git(&["mv", "app.py", "cart.py"]);
    r.git(&["commit", "-q", "-m", "move app.py to cart.py"]);

    let out = r.ok(&["blame", "cart.py::cart_total"]);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert!(lines[0].starts_with(&format!("{c4} ")), "{out}");
    assert!(
        lines[0].ends_with("[renamed compute -> cart_total]"),
        "{out}"
    );
    assert!(lines[1].starts_with(&format!("{c2} ")), "{out}");
    assert!(lines[1].ends_with("[as compute]"), "{out}");
    assert!(lines[2].starts_with(&format!("{c1} ")), "{out}");
    assert!(lines[2].ends_with("[added compute]"), "{out}");
    assert!(!out.contains("touch other"), "{out}");
}

/// A Python file with `f` and `g` returning the given values.
fn py(f_ret: &str, g_ret: &str) -> String {
    format!("def f():\n    return {f_ret}\n\n\ndef g():\n    return {g_ret}\n")
}

impl Repo {
    /// `git merge --no-ff <branch>`, allowed to stop on a conflict.
    fn merge(&self, branch: &str) {
        let _ = Command::new("git")
            .args(["merge", "-q", "--no-ff", "--no-edit", branch])
            .current_dir(self.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Ann")
            .env("GIT_AUTHOR_EMAIL", "a@example.com")
            .env("GIT_COMMITTER_NAME", "Ann")
            .env("GIT_COMMITTER_EMAIL", "a@example.com")
            .output()
            .unwrap();
    }
}

#[test]
fn blame_attributes_a_change_made_in_a_merge_resolution() {
    let r = Repo::new("evil-merge");
    let c1 = r.commit("a.py", &py("1", "1"), "add f and g");
    r.git(&["checkout", "-q", "-b", "side"]);
    let side = r.commit("a.py", &py("10", "1"), "side: f returns 10");
    r.git(&["checkout", "-q", "main"]);
    let main = r.commit("a.py", &py("11", "1"), "main: f returns 11");
    r.merge("side"); // conflicts in f
    let merge = r.commit("a.py", &py("99", "1"), "merge side, resolve f");

    let out = r.ok(&["blame", "a.py::f"]);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{out}");
    assert!(lines[0].starts_with(&format!("{merge} ")), "{out}");
    assert!(lines[0].ends_with("[changed in merge]"), "{out}");
    let rest = lines[1..3].join("\n");
    assert!(rest.contains(&side) && rest.contains(&main), "{out}");
    assert!(lines[3].starts_with(&format!("{c1} ")), "{out}");

    let v: serde_json::Value =
        serde_json::from_str(&r.ok(&["blame", "a.py::f", "--json"])).unwrap();
    assert_eq!(v["commits"][0]["change"], "merge");

    // g never changed after it was added: the merge is not blamed for it.
    let out = r.ok(&["blame", "a.py::g"]);
    assert_eq!(out.lines().count(), 1, "{out}");
    assert!(out.starts_with(&c1), "{out}");
}

#[test]
fn blame_skips_a_merge_that_takes_one_side() {
    let r = Repo::new("clean-merge");
    let _c1 = r.commit("a.py", &py("1", "1"), "add f and g");
    r.git(&["checkout", "-q", "-b", "side"]);
    let side = r.commit("a.py", &py("10", "1"), "side: f returns 10");
    r.git(&["checkout", "-q", "main"]);
    let main = r.commit("a.py", &py("1", "2"), "main: g returns 2");
    r.merge("side"); // clean: f from side, g from main
    let merge = r.git(&["rev-parse", "--short=7", "HEAD"]);
    assert_ne!(merge, main, "a merge commit was made");

    let out = r.ok(&["blame", "a.py::f"]);
    assert!(!out.contains(&merge), "{out}");
    assert!(out.lines().next().unwrap().starts_with(&side), "{out}");
    assert_eq!(out.lines().count(), 2, "{out}");

    let out = r.ok(&["blame", "a.py::g"]);
    assert!(!out.contains(&merge), "{out}");
    assert!(out.lines().next().unwrap().starts_with(&main), "{out}");
}

/// A member is found in every spelling of its name that the source may have.
#[test]
fn blame_finds_a_quoted_member() {
    let r = Repo::new("quoted");
    let c1 = r.commit("a.ts", "class C {\n  'k'() { return 1; }\n}\n", "add k");
    let c2 = r.commit("a.ts", "class C {\n  \"k\"() { return 2; }\n}\n", "edit k");
    for name in ["C.k", "C.'k'", "C.\"k\"", "C['k']"] {
        let out = r.ok(&["blame", &format!("a.ts::{name}")]);
        assert!(out.contains(&c1) && out.contains(&c2), "{name}: {out}");
    }
    assert!(!r.yonk(&["blame", "a.ts::C.'j'"]).status.success());
}

#[test]
fn blame_finds_an_interface_member_with_a_dot_in_its_name() {
    let r = Repo::new("dotted");
    let src = |t: &str| {
        format!("interface A {{\n  [A.b]: {t};\n  z: 1;\n}}\n\ninterface D {{\n  'x.y': {t};\n  z: 1;\n}}\n")
    };
    let c1 = r.commit("a.ts", &src("1"), "add");
    let c2 = r.commit("a.ts", &src("2"), "edit");
    for name in ["A.[A.b]", "A.[(A.b)]", "D.'x.y'", "D['x.y']", "D.x.y"] {
        let out = r.ok(&["blame", &format!("a.ts::{name}")]);
        assert!(out.contains(&c1) && out.contains(&c2), "{name}: {out}");
        assert!(!out.contains("%2E"), "{name}: {out}");
    }
}
