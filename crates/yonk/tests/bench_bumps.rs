//! `yonk bench` counts the conflicts Yonk removed only because the
//! version-bump rule (`merge.yonk.bumps=higher`, bead yonk-slg.52) took the
//! higher version, as `removed_by_bump` (bead yonk-slg.53), end to end on
//! synthetic temp git repos (no network).

#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::{enospc, YonkSnapshot};

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

struct Sandbox {
    root: PathBuf,
    date: u64,
    yonk: YonkSnapshot,
}

/// A file write on one side.
type Change<'a> = (&'a str, &'a [u8]);

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root =
            std::env::temp_dir().join(format!("yonk-bench-bumps-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home", "tmp", "repo"] {
            enospc::io_ok(
                std::fs::create_dir_all(root.join(d)),
                "creating the test sandbox",
            );
        }
        let yonk = YonkSnapshot::new(&root.join("bin"));
        let sb = Sandbox {
            root,
            date: 1_700_000_000,
            yonk,
        };
        sb.git(&["init", "-q", "-b", "main"]);
        sb
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn env(&self, c: &mut Command) {
        let home = self.root.join("home");
        c.env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("GIT_CONFIG_GLOBAL", home.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Yonk Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Yonk Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .env("TMPDIR", self.root.join("tmp"))
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("YONK_STATS");
    }

    fn git_out(&self, args: &[&str]) -> Output {
        let mut c = Command::new("git");
        c.current_dir(self.repo()).args(args);
        self.env(&mut c);
        let date = format!("@{} +0000", self.date);
        c.env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date);
        enospc::output_ok(c.output(), "running git")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.git_out(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn apply(&mut self, changes: &[Change<'_>], msg: &str) {
        for (path, content) in changes {
            enospc::io_ok(
                std::fs::write(self.repo().join(path), content),
                "writing a test file",
            );
        }
        self.date += 60;
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    /// Branch `name` off main with `theirs`, commit `ours` on main, and merge
    /// (git must conflict); the human resolution takes theirs. Returns the
    /// merge commit.
    fn conflict(&mut self, name: &str, ours: &[Change<'_>], theirs: &[Change<'_>]) -> String {
        self.git(&["checkout", "-q", "-b", name]);
        self.apply(theirs, &format!("{name}: theirs"));
        self.git(&["checkout", "-q", "main"]);
        self.apply(ours, &format!("{name}: ours"));
        self.date += 60;
        let out = self.git_out(&["merge", "-q", "--no-ff", "--no-edit", name]);
        assert!(!out.status.success(), "expected git to conflict on {name}");
        let mut args = vec!["checkout", name, "--"];
        args.extend(theirs.iter().map(|(p, _)| *p));
        self.git(&args);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--no-edit"]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn bench(&self, args: &[&str]) -> String {
        let mut c = self.yonk.command();
        c.current_dir(self.repo()).arg("bench").args(args);
        self.env(&mut c);
        let out = enospc::output_ok(c.output(), "running yonk bench");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn bench_json(&self) -> Value {
        serde_json::from_str(&self.bench(&["--json"])).expect("valid JSON")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// A `package.json` with `express` at `express`.
fn package_json(express: &str) -> Vec<u8> {
    format!(
        "{{\n  \"name\": \"app\",\n  \"version\": \"1.0.0\",\n  \"dependencies\": {{\n    \"express\": \"{express}\",\n    \"lodash\": \"^4.17.20\"\n  }}\n}}\n"
    )
    .into_bytes()
}

const PY_BASE: &[u8] = b"def a():\n    return 1\n";
const PY_OURS: &[u8] = b"def a():\n    return 1\n\n\ndef b():\n    return 2\n";
const PY_THEIRS: &[u8] = b"def a():\n    return 1\n\n\ndef c():\n    return 3\n";

/// One structural merge: both sides append a different function, which git
/// conflicts on and Yonk merges entity by entity. Returns the merge commit.
fn structural_merge(sb: &mut Sandbox) -> String {
    sb.conflict("funcs", &[("m.py", PY_OURS)], &[("m.py", PY_THEIRS)])
}

fn merge<'a>(doc: &'a Value, commit: &str) -> &'a Value {
    doc["merges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["commit"] == commit)
        .unwrap_or_else(|| panic!("no merge {commit} in {doc:#}"))
}

/// Absent or 0.
fn zero(v: &Value) -> bool {
    v.is_null() || *v == 0
}

#[test]
fn counts_bump_removals() {
    let mut sb = Sandbox::new("counts");
    sb.apply(
        &[
            ("package.json", &package_json("^4.17.1")),
            ("m.py", PY_BASE),
        ],
        "base",
    );
    let structural = structural_merge(&mut sb);
    // Both sides bump express: git conflicts, Yonk takes the higher.
    let bump = sb.conflict(
        "bump",
        &[("package.json", &package_json("^4.18.2"))],
        &[("package.json", &package_json("^4.21.0"))],
    );

    let doc = sb.bench_json();
    let s = &doc["summary"];
    assert_eq!(s["git_conflicts"], 2, "{doc:#}");
    assert_eq!(s["conflicts_removed"], 2, "{doc:#}");
    assert_eq!(s["removed_by_bump"], 1, "{doc:#}");
    // Per kind: the one bump removal is a config file's.
    assert_eq!(s["by_kind"]["config"]["removed_by_bump"], 1, "{doc:#}");
    assert_eq!(s["by_kind"]["code"]["removed_by_bump"], 0, "{doc:#}");
    let per_kind: u64 = s["by_kind"]
        .as_object()
        .unwrap()
        .values()
        .map(|k| k["removed_by_bump"].as_u64().unwrap())
        .sum();
    assert_eq!(per_kind, 1, "{doc:#}");
    // Per merge.
    let b = merge(&doc, &bump);
    assert_eq!(b["removed_by_bump"], 1, "{doc:#}");
    assert_eq!(b["removed_by_bump_files"][0], "package.json", "{doc:#}");
    let st = merge(&doc, &structural);
    assert_eq!(st["conflicts_removed"], 1, "{doc:#}");
    assert!(zero(&st["removed_by_bump"]), "{doc:#}");

    // The text report says it, and --markdown shows the column.
    let text = sb.bench(&[]);
    assert!(
        text.contains(
            "1 of the 2 conflicts Yonk removed were removed only by the version-bump rule"
        ),
        "{text}"
    );
    let run = sb.root.join("run.json");
    enospc::io_ok(
        std::fs::write(&run, serde_json::to_string(&doc).unwrap()),
        "writing the run file",
    );
    let md = sb.bench(&["--markdown", run.to_str().unwrap()]);
    assert!(md.contains("| Of which by the bump rule |"), "{md}");
    assert!(md.contains("| . | 2 | 2 | 2 | 1 | 0 |"), "{md}");
}

#[test]
fn removed_by_bump_is_zero_without_bumps() {
    let mut sb = Sandbox::new("none");
    sb.apply(
        &[
            ("package.json", &package_json("^4.17.1")),
            ("m.py", PY_BASE),
        ],
        "base",
    );
    structural_merge(&mut sb);
    // A package.json conflict Yonk removes without a bump: each side adds
    // a different dependency next to express.
    let mut ours = String::from_utf8(package_json("^4.17.1")).unwrap();
    ours = ours.replace("\"lodash\"", "\"chalk\": \"^5.0.0\",\n    \"lodash\"");
    let mut theirs = String::from_utf8(package_json("^4.17.1")).unwrap();
    theirs = theirs.replace("\"lodash\"", "\"debug\": \"^4.3.0\",\n    \"lodash\"");
    sb.conflict(
        "deps",
        &[("package.json", ours.as_bytes())],
        &[("package.json", theirs.as_bytes())],
    );

    let doc = sb.bench_json();
    let s = &doc["summary"];
    assert_eq!(s["conflicts_removed"], 2, "{doc:#}");
    assert!(zero(&s["removed_by_bump"]), "{doc:#}");
    for (kind, k) in s["by_kind"].as_object().unwrap() {
        assert!(zero(&k["removed_by_bump"]), "{kind}: {doc:#}");
    }
    for m in doc["merges"].as_array().unwrap() {
        assert!(zero(&m["removed_by_bump"]), "{doc:#}");
    }
    let text = sb.bench(&[]);
    assert!(!text.contains("version-bump rule"), "{text}");
    let run = sb.root.join("run.json");
    enospc::io_ok(
        std::fs::write(&run, serde_json::to_string(&doc).unwrap()),
        "writing the run file",
    );
    let md = sb.bench(&["--markdown", run.to_str().unwrap()]);
    assert!(!md.contains("bump rule"), "{md}");
}

#[test]
fn counts_code_version_merge_forward() {
    let mut sb = Sandbox::new("code-version");
    let path = "__init__.py";
    sb.apply(&[(path, b"__version__ = '2.3.2'\n")], "base");
    let commit = sb.conflict(
        "release",
        &[(path, b"__version__ = '2.3.3'\n")],
        &[(path, b"__version__ = '3.0.0.dev'\n")],
    );
    let doc = sb.bench_json();
    let summary = &doc["summary"];
    assert_eq!(summary["removed_by_bump"], 1, "{doc:#}");
    assert_eq!(summary["by_kind"]["code"]["removed_by_bump"], 1, "{doc:#}");
    let record = merge(&doc, &commit);
    assert_eq!(record["removed_by_bump"], 1);
    assert_eq!(record["removed_by_bump_files"], serde_json::json!([path]));
}

#[test]
fn counts_bump_removals_criss_cross() {
    let mut sb = Sandbox::new("cross");
    sb.apply(
        &[
            ("package.json", &package_json("^4.17.1")),
            ("m.py", PY_BASE),
        ],
        "base",
    );
    sb.git(&["branch", "side"]);
    sb.apply(&[("a.txt", b"a")], "A1");
    let a1 = sb.git(&["rev-parse", "HEAD"]);
    sb.git(&["checkout", "-q", "side"]);
    sb.apply(&[("b.txt", b"b")], "B1");
    let b1 = sb.git(&["rev-parse", "HEAD"]);
    sb.git(&["merge", "--no-ff", "--no-edit", &a1]);
    let b2 = sb.git(&["rev-parse", "HEAD"]);
    sb.apply(
        &[
            ("package.json", &package_json("^4.21.0")),
            ("m.py", PY_THEIRS),
        ],
        "B3",
    );
    sb.git(&["checkout", "-q", "main"]);
    sb.git(&["merge", "--no-ff", "--no-edit", &b1]);
    let a2 = sb.git(&["rev-parse", "HEAD"]);
    sb.apply(
        &[
            ("package.json", &package_json("^4.18.2")),
            ("m.py", PY_OURS),
        ],
        "A3",
    );
    assert_eq!(
        sb.git(&["merge-base", "--all", "HEAD", "side"])
            .lines()
            .count(),
        2
    );
    assert_eq!(
        sb.git_out(&["merge", "--no-ff", "--no-edit", "side"])
            .status
            .code(),
        Some(1)
    );
    let merged = [PY_OURS, &PY_THEIRS[PY_BASE.len()..]].concat();
    sb.apply(
        &[
            ("package.json", &package_json("^4.21.0")),
            ("m.py", &merged),
        ],
        "resolve",
    );
    let doc = sb.bench_json();
    let record = merge(&doc, &sb.git(&["rev-parse", "HEAD"]));
    assert_eq!(record["conflicts_removed"], 2);
    assert_eq!(record["removed_by_bump"], 1);
    assert_eq!(
        record["removed_by_bump_files"],
        serde_json::json!(["package.json"])
    );
    assert_eq!(doc["summary"]["by_kind"]["config"]["removed_by_bump"], 1);
    for commit in [a2, b2] {
        assert!(zero(&merge(&doc, &commit)["removed_by_bump"]));
    }
}
