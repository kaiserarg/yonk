//! `yonk report`: run the built binary against real merges in temp git
//! repos (local git only, no network). The repo uses yonk as its merge
//! driver, so the merge being reported is one yonk actually made.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use yonk_core::parse::parse_entities;
use yonk_core::{EntityKind, Language};

/// A temp git repo, removed on drop.
struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn git_cmd(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .expect("git is installed")
}

impl Repo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-report-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        let driver = format!(
            "\"{}\" merge --marker-size %L %O %A %B %P",
            env!("CARGO_BIN_EXE_yonk")
        );
        r.git(&["config", "merge.yonk.name", "yonk"]);
        r.git(&["config", "merge.yonk.driver", &driver]);
        r.write(".gitattributes", "* merge=yonk\n");
        r
    }

    fn git(&self, args: &[&str]) -> String {
        let out = git_cmd(&self.0, args);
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

    fn yonk(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("YONK_STATS", "0")
            .output()
            .expect("run yonk")
    }

    fn report(&self, args: &[&str]) -> PathBuf {
        let out = self.yonk(&[&["report"], args].concat());
        assert!(
            out.status.success(),
            "yonk report {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        self.0.clone()
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.0.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }
}

const BASE: &str = r#"import os
from billing.gateway import AcmeGateway


class InvoiceService:
    """Charges Acme customers."""

    def charge(self, customer_id, amount):
        # call the acme gateway
        gw = AcmeGateway(os.environ["ACME_SECRET_TOKEN"])
        return gw.charge(customer_id, amount)
    def refund(self, customer_id, amount):
        gw = AcmeGateway(os.environ["ACME_SECRET_TOKEN"])
        return gw.refund(customer_id, amount)


def monthly_total(invoices):
    return sum(i.amount for i in invoices)
"#;

/// Ours edits `charge`, theirs edits `refund`, right below it: adjacent
/// lines, so git's line merge conflicts and yonk's entity merge does not.
fn edit_ours(s: &str) -> String {
    s.replace(
        "        return gw.charge(customer_id, amount)",
        "        return gw.charge(customer_id, amount, currency=\"EUR\")",
    )
}

fn edit_theirs(s: &str) -> String {
    s.replace(
        "    def refund(self, customer_id, amount):",
        "    def refund(self, customer_id, amount, reason):\n        log_refund(customer_id, reason)",
    )
}

/// A repo whose `main` merged `feature` through yonk; returns it and the
/// merge commit.
fn merged_repo(name: &str) -> (Repo, String) {
    let r = Repo::new(name);
    r.write("src/billing/service.py", BASE);
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("src/billing/service.py", &edit_theirs(BASE));
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write("src/billing/service.py", &edit_ours(BASE));
    r.commit("ours");
    r.git(&["merge", "-q", "--no-edit", "feature"]);
    let sha = r.git(&["rev-parse", "HEAD"]);
    (r, sha)
}

fn manifest(dir: &Path) -> serde_json::Value {
    let text = std::fs::read_to_string(dir.join("report.json")).expect("report.json");
    serde_json::from_str(&text).expect("report.json is JSON")
}

fn kinds(src: &str) -> Vec<EntityKind> {
    parse_entities(Language::Python, src)
        .expect("parses")
        .into_iter()
        .map(|e| e.kind)
        .collect()
}

#[test]
fn report_bundles_three_versions() {
    let (r, sha) = merged_repo("bundle");
    // A .tar.gz, from a subdirectory, with a cwd-relative path.
    let out = r.0.join("bundle.tar.gz");
    let out_s = out.to_string_lossy().into_owned();
    let sub = r.0.join("src");
    let res = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args([
            "report",
            "billing/service.py",
            "--merge",
            &sha,
            "--no-redact",
            "-o",
            &out_s,
        ])
        .current_dir(&sub)
        .env("YONK_STATS", "0")
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );

    let x = r.0.join("x");
    std::fs::create_dir_all(&x).unwrap();
    let tar = Command::new("tar")
        .arg("xzf")
        .arg(&out)
        .arg("-C")
        .arg(&x)
        .output()
        .expect("tar is installed");
    assert!(
        tar.status.success(),
        "{}",
        String::from_utf8_lossy(&tar.stderr)
    );
    let dir = x.join("yonk-report");
    let file =
        |n: &str| std::fs::read_to_string(dir.join(n)).unwrap_or_else(|e| panic!("{n}: {e}"));

    assert_eq!(file("base.py"), BASE);
    assert_eq!(file("ours.py"), edit_ours(BASE));
    assert_eq!(file("theirs.py"), edit_theirs(BASE));
    let committed = r.read("src/billing/service.py");
    assert_eq!(file("committed.py"), committed);
    assert_eq!(
        file("yonk-result.py"),
        committed,
        "yonk merged it, so it replays"
    );
    assert!(file("git-result.py").contains("<<<<<<< ours"));

    let m = manifest(&dir);
    assert_eq!(m["path"], "src/billing/service.py");
    assert_eq!(m["language"], "python");
    assert_eq!(m["redacted"], false);
    assert_eq!(m["yonk_version"], env!("CARGO_PKG_VERSION"));
    assert!(m["git_version"]
        .as_str()
        .unwrap()
        .starts_with("git version"));
    assert_eq!(m["merge"]["commit"], sha.as_str());
    assert_eq!(m["merge"]["ours"], r.git(&["rev-parse", "HEAD^1"]).as_str());
    assert_eq!(
        m["merge"]["theirs"],
        r.git(&["rev-parse", "HEAD^2"]).as_str()
    );
    assert_eq!(
        m["merge"]["base"],
        r.git(&["merge-base", "HEAD^1", "HEAD^2"]).as_str()
    );
    assert_eq!(m["yonk"]["strategy"], "entity");
    assert_eq!(m["yonk"]["clean"], true);
    assert_eq!(m["git"]["conflicts"], 1);
    assert!(m["repro"].as_str().unwrap().starts_with("yonk merge "));
}

#[test]
fn report_defaults_to_head_and_redacts() {
    let (r, _) = merged_repo("default");
    // No --merge: HEAD is the merge. No --redact: redaction is the default.
    let root = r.report(&["src/billing/service.py", "-o", "out"]);
    let dir = root.join("out");
    let m = manifest(&dir);
    assert_eq!(m["redacted"], true);
    assert_eq!(
        m["path"], "file.py",
        "directories and file name are redacted"
    );
    for entry in std::fs::read_dir(&dir).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        for secret in [
            "billing",
            "Acme",
            "ACME_SECRET_TOKEN",
            "InvoiceService",
            "customer_id",
            "monthly_total",
            "currency",
            "EUR",
            "log_refund",
        ] {
            assert!(!text.contains(secret), "{secret} leaked:\n{text}");
        }
    }
}

#[test]
fn report_redact_keeps_structure() {
    let (r, sha) = merged_repo("structure");
    r.report(&[
        "src/billing/service.py",
        "--merge",
        &sha,
        "-o",
        "plain",
        "--no-redact",
    ]);
    r.report(&[
        "src/billing/service.py",
        "--merge",
        &sha,
        "-o",
        "red",
        "--redact",
    ]);
    for v in ["base", "ours", "theirs", "yonk-result", "committed"] {
        let plain = r.read(&format!("plain/{v}.py"));
        let red = r.read(&format!("red/{v}.py"));
        assert_ne!(plain, red, "{v} was not redacted");
        assert_eq!(
            kinds(&plain),
            kinds(&red),
            "{v}: entity kinds differ\n{red}"
        );
        assert_eq!(plain.lines().count(), red.lines().count(), "{v}");
    }
    let (p, q) = (manifest(&r.0.join("plain")), manifest(&r.0.join("red")));
    assert_eq!(p["yonk"], {
        let mut y = q["yonk"].clone();
        y["file"] = p["yonk"]["file"].clone();
        y
    });
    assert_eq!(p["git"]["conflicts"], q["git"]["conflicts"]);
    assert_eq!(q["redaction_preserved_outcome"], true);
    // The redacted bundle replays: `yonk merge` on its files gives its result.
    let red = r.0.join("red");
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args([
            "merge",
            "-o",
            "replay.py",
            "base.py",
            "ours.py",
            "theirs.py",
            "file.py",
        ])
        .current_dir(&red)
        .env("YONK_STATS", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(r.read("red/replay.py"), r.read("red/yonk-result.py"));
}

#[test]
fn report_during_a_conflicted_merge() {
    let r = Repo::new("progress");
    r.write("a.go", "package a\n\nfunc F() int {\n\treturn 1\n}\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("a.go", "package a\n\nfunc F() int {\n\treturn 2\n}\n");
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write("a.go", "package a\n\nfunc F() int {\n\treturn 3\n}\n");
    r.commit("ours");
    let merge = git_cmd(&r.0, &["merge", "-q", "--no-edit", "feature"]);
    assert!(!merge.status.success(), "the merge should conflict");
    r.report(&["a.go", "-o", "out", "--no-redact"]);
    let m = manifest(&r.0.join("out"));
    assert_eq!(m["merge"]["commit"], serde_json::Value::Null);
    assert_eq!(m["yonk"]["clean"], false);
    assert!(
        r.read("out/committed.go").contains("<<<<<<<"),
        "the worktree file"
    );
    assert!(r.read("out/theirs.go").contains("return 2"));
}

#[test]
fn report_rejects_a_non_merge() {
    let r = Repo::new("nonmerge");
    r.write("a.py", "x = 1\n");
    r.commit("base");
    let out = r.yonk(&["report", "a.py", "-o", "out"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("not a merge commit"), "{err}");
    assert!(!r.0.join("out").exists());
}

/// A Go file both sides edit (each on its own function), so a merge of
/// `feature` into `main` hands it, and the Python file, to the driver.
const GO_BASE: &str = "package billing\n\nfunc Total(amount []int) int {\n\treturn 0\n}\n\nfunc Count(xs []int) int {\n\treturn len(xs)\n}\n";

/// `merged_repo` plus `src/billing/total.go`, edited on both sides, and
/// `README.md`, edited on `feature` only.
fn merged_repo_two_files(name: &str) -> (Repo, String) {
    let r = Repo::new(name);
    r.write("src/billing/service.py", BASE);
    r.write("src/billing/total.go", GO_BASE);
    r.write("README.md", "billing\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("src/billing/service.py", &edit_theirs(BASE));
    r.write(
        "src/billing/total.go",
        &GO_BASE.replace("return len(xs)", "return len(xs) + 0"),
    );
    r.write("README.md", "billing service\n");
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write("src/billing/service.py", &edit_ours(BASE));
    r.write(
        "src/billing/total.go",
        &GO_BASE.replace("return 0", "return 1"),
    );
    r.commit("ours");
    r.git(&["merge", "-q", "--no-edit", "feature"]);
    let sha = r.git(&["rev-parse", "HEAD"]);
    (r, sha)
}

#[test]
fn report_bundles_several_paths() {
    let (r, sha) = merged_repo_two_files("several");
    // Two paths (one twice): one numbered folder each, plus an index.
    r.report(&[
        "src/billing/service.py",
        "src/billing/total.go",
        "src/billing/service.py",
        "--merge",
        &sha,
        "--no-redact",
        "-o",
        "out",
    ]);
    let m = manifest(&r.0.join("out"));
    let files = m["files"].as_array().expect("files array");
    assert_eq!(files.len(), 2, "{m}");
    assert_eq!(files[0]["dir"], "1");
    assert_eq!(files[0]["path"], "src/billing/service.py");
    assert_eq!(files[1]["dir"], "2");
    assert_eq!(files[1]["path"], "src/billing/total.go");
    assert_eq!(files[1]["language"], "go");
    assert_eq!(files[1]["yonk"]["clean"], true);
    assert_eq!(m["merge"]["commit"], sha.as_str());
    assert_eq!(m["redacted"], false);

    assert_eq!(r.read("out/1/base.py"), BASE);
    assert_eq!(
        r.read("out/1/committed.py"),
        r.read("src/billing/service.py")
    );
    assert_eq!(
        manifest(&r.0.join("out/1"))["path"],
        "src/billing/service.py"
    );
    assert_eq!(r.read("out/2/base.go"), GO_BASE);
    assert_eq!(
        r.read("out/2/yonk-result.go"),
        r.read("src/billing/total.go")
    );
    assert_eq!(manifest(&r.0.join("out/2"))["yonk"]["clean"], true);

    // The same bundle as a .tar.gz has the folders too.
    r.report(&[
        "src/billing/service.py",
        "src/billing/total.go",
        "--merge",
        &sha,
        "--no-redact",
        "-o",
        "out.tgz",
    ]);
    let x = r.0.join("x");
    std::fs::create_dir_all(&x).unwrap();
    let tar = Command::new("tar")
        .arg("xzf")
        .arg(r.0.join("out.tgz"))
        .arg("-C")
        .arg(&x)
        .output()
        .expect("tar is installed");
    assert!(
        tar.status.success(),
        "{}",
        String::from_utf8_lossy(&tar.stderr)
    );
    for f in ["report.json", "1/report.json", "1/ours.py", "2/theirs.go"] {
        assert!(x.join("yonk-report").join(f).is_file(), "{f} missing");
    }
}

#[test]
fn report_without_paths_takes_every_file_both_sides_changed() {
    let (r, _) = merged_repo_two_files("nopath");
    // No path, HEAD is a merge commit: the files both sides changed (not the
    // README, which only `feature` touched). Redacted, with one mapping for
    // all files.
    r.report(&["-o", "out"]);
    let m = manifest(&r.0.join("out"));
    let files = m["files"].as_array().expect("files array");
    assert_eq!(files.len(), 2, "{m}");
    assert_eq!(m["redacted"], true);
    assert_eq!(files[0]["path"], "file.py");
    assert_eq!(files[1]["path"], "file.go");
    assert!(!r.0.join("out/3").exists());
    let walk = |dir: &Path| -> Vec<String> {
        let mut out = Vec::new();
        for sub in ["", "1", "2"] {
            for e in std::fs::read_dir(dir.join(sub)).unwrap() {
                let p = e.unwrap().path();
                if p.is_file() {
                    out.push(std::fs::read_to_string(p).unwrap());
                }
            }
        }
        out
    };
    for text in walk(&r.0.join("out")) {
        for secret in ["billing", "Acme", "InvoiceService", "Total", "Count"] {
            assert!(!text.contains(secret), "{secret} leaked:\n{text}");
        }
    }
    // `amount` is a parameter in both files: the same placeholder in each.
    let py = r.read("out/1/base.py");
    let def = py.lines().find(|l| l.contains("def ")).unwrap();
    let py_param = def.rsplit(", ").next().unwrap().trim_end_matches("):");
    let go = r.read("out/2/base.go");
    let func = go.lines().find(|l| l.starts_with("func ")).unwrap();
    let go_param = func.split('(').nth(1).unwrap().split(' ').next().unwrap();
    assert!(py_param.starts_with("id"), "{def}");
    assert_eq!(py_param, go_param, "{def} / {func}");
}

#[test]
fn report_without_paths_during_a_merge_takes_the_conflicted_files() {
    let r = Repo::new("unmerged");
    let go = |n: u32| format!("package a\n\nfunc F() int {{\n\treturn {n}\n}}\n");
    r.write("a.go", &go(1));
    r.write("b.go", &go(1));
    r.write("c.go", &go(1));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("a.go", &go(2));
    r.write("b.go", &go(2));
    r.write("c.go", &go(2));
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write("a.go", &go(3));
    r.write("c.go", &go(3));
    r.commit("ours");
    let merge = git_cmd(&r.0, &["merge", "-q", "--no-edit", "feature"]);
    assert!(!merge.status.success(), "the merge should conflict");
    r.report(&["-o", "out", "--no-redact"]);
    let m = manifest(&r.0.join("out"));
    let paths: Vec<&str> = m["files"]
        .as_array()
        .expect("files array")
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["a.go", "c.go"], "b.go merged cleanly: {m}");
    assert_eq!(m["merge"]["commit"], serde_json::Value::Null);
    assert!(r.read("out/2/committed.go").contains("<<<<<<<"));
}

#[test]
fn report_without_paths_and_nothing_to_report_fails() {
    let r = Repo::new("empty");
    r.write("a.py", "x = 1\n");
    r.write("b.py", "y = 1\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("b.py", "y = 2\n");
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write("a.py", "x = 2\n");
    r.commit("ours");
    r.git(&["merge", "-q", "--no-edit", "feature"]);
    let out = r.yonk(&["report", "-o", "out"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("pass the paths"), "{err}");
    assert!(!r.0.join("out").exists());
}
