//! `yonk bench --driver CMD` (bead yonk-slg.7.1): the replay runs an
//! external merge driver in Yonk's place and scores it with Yonk's metrics,
//! end to end on synthetic temp git repos (no network).

#![cfg(unix)]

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

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root =
            std::env::temp_dir().join(format!("yonk-bench-driver-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home", "tmp", "repo", "drivers"] {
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

    /// Write an executable driver script; return its path.
    fn driver(&self, name: &str, body: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let p = self.root.join("drivers").join(name);
        enospc::io_ok(
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")),
            "writing the driver script",
        );
        enospc::io_ok(
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)),
            "making the driver script executable",
        );
        p.to_str().unwrap().to_owned()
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

    fn write_commit(&mut self, files: &[(&str, &str)], msg: &str) {
        for (path, content) in files {
            enospc::io_ok(
                std::fs::write(self.repo().join(path), content),
                "writing a test file",
            );
        }
        self.date += 60;
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    /// Branch `name` off main with `theirs`, commit `ours` on main, merge
    /// (git must conflict) and commit `human` as the resolution.
    fn conflict(
        &mut self,
        name: &str,
        ours: &[(&str, &str)],
        theirs: &[(&str, &str)],
        human: &[(&str, &str)],
    ) -> String {
        self.git(&["checkout", "-q", "-b", name]);
        self.write_commit(theirs, &format!("{name}: theirs"));
        self.git(&["checkout", "-q", "main"]);
        self.write_commit(ours, &format!("{name}: ours"));
        self.date += 60;
        let out = self.git_out(&["merge", "-q", "--no-ff", "--no-edit", name]);
        assert!(!out.status.success(), "expected git to conflict on {name}");
        for (path, content) in human {
            enospc::io_ok(
                std::fs::write(self.repo().join(path), content),
                "writing a test file",
            );
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--no-edit"]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn bench(&self, extra: &[&str]) -> Output {
        let mut c = self.yonk.command();
        c.current_dir(self.repo()).arg("bench").args(extra);
        self.env(&mut c);
        let out = enospc::output_ok(c.output(), "running yonk bench");
        assert!(
            out.status.success(),
            "yonk bench {extra:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }

    fn bench_json(&self, extra: &[&str]) -> Value {
        let mut args = vec!["--json", "--jobs", "1"];
        args.extend_from_slice(extra);
        serde_json::from_slice(&self.bench(&args).stdout).expect("valid JSON")
    }

    fn bench_text(&self, extra: &[&str]) -> String {
        let mut args = vec!["--jobs", "1"];
        args.extend_from_slice(extra);
        String::from_utf8_lossy(&self.bench(&args).stdout).into_owned()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const LIB: &str = "function setPrototyeOf(obj, proto) { obj.__proto__ = proto; return obj; }\n";
const LIB_OURS: &str =
    "function setPrototypeOf(obj, proto) { obj.__proto__ = proto; return obj; }\n";
const APP: &str = "function init(app) { setPrototyeOf(app, {}); }\n";
const APP_OURS: &str = "function init(app) { setPrototypeOf(app, {}); }\n";
const APP_THEIRS: &str =
    "function handle(req) { setPrototyeOf(req, {}); }\nfunction init(app) { setPrototyeOf(app, {}); }\n";
const F: &str = "def f():\n    return 1\n";

/// Two merges git conflicts on:
/// 1. a rename against a new caller (express c319fe260ade's shape): taking
///    theirs wholesale keeps the call to the old name, a false clean merge
///    `yonk check` flags; the human took theirs too.
/// 2. both sides add a function: taking theirs drops ours, so the clean
///    result differs from the human resolution (both functions).
fn two_merges(name: &str) -> Sandbox {
    let mut sb = Sandbox::new(name);
    sb.write_commit(&[("lib.js", LIB), ("app.js", APP), ("m.py", F)], "base");
    sb.conflict(
        "rename",
        &[("lib.js", LIB_OURS), ("app.js", APP_OURS)],
        &[("app.js", APP_THEIRS)],
        &[("app.js", APP_THEIRS)],
    );
    let ours = format!("{F}\n\ndef b():\n    return 2\n");
    let theirs = format!("{F}\n\ndef c():\n    return 3\n");
    let human = format!("{F}\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n");
    sb.conflict(
        "add",
        &[("m.py", &ours)],
        &[("m.py", &theirs)],
        &[("m.py", &human)],
    );
    sb
}

#[test]
fn take_theirs_driver_is_scored_like_yonk() {
    let sb = two_merges("theirs");
    let drv = sb.driver("take-theirs.sh", "cp \"$2\" \"$1\"");
    let cmd = format!("{drv} %A %B");
    let v = sb.bench_json(&["--driver", &cmd]);
    let s = &v["summary"];
    assert_eq!(v["tool"], "take-theirs.sh", "{v:#}");
    assert_eq!(s["git_conflicts"], 2, "{s:#}");
    assert_eq!(s["conflicts_removed"], 2, "{s:#}");
    assert_eq!(s["driver_errors"], 0, "{s:#}");
    assert_eq!(v["driver_errors"], serde_json::json!([]));
    // Human diff counts: the rename merge took theirs like the human, the
    // added-functions merge dropped ours.
    assert_eq!(s["removed_match_human"], 1, "{s:#}");
    assert_eq!(s["removed_differ_human"], 1, "{s:#}");
    // The false clean merge, confirmed by `yonk check`.
    assert_eq!(s["removed_flagged"], 1, "{s:#}");
    let suspects = v["false_clean_suspects"].as_array().unwrap();
    assert_eq!(suspects.len(), 1, "{suspects:#?}");
    assert_eq!(suspects[0]["path"], "app.js");
    assert_eq!(suspects[0]["kind"], "broken-reference");

    let text = sb.bench_text(&["--driver", &cmd]);
    assert!(
        text.contains("merge driver: take-theirs.sh (in place of Yonk); 0 driver error(s)"),
        "{text}"
    );
    assert!(
        text.contains("1 of 2 removed conflicts flagged by yonk check"),
        "{text}"
    );
}

#[test]
fn conflicting_and_missing_drivers_count_as_conflicts() {
    let sb = two_merges("fail");
    // A driver that exits 1: every file stays a conflict, no driver error.
    let drv = sb.driver("conflict.sh", "exit 1");
    let v = sb.bench_json(&["--driver", &format!("{drv} %O %A %B %P %L")]);
    let s = &v["summary"];
    assert_eq!(s["git_conflicts"], 2, "{s:#}");
    assert_eq!(s["yonk_conflicts"], 2, "{s:#}");
    assert_eq!(s["conflicts_removed"], 0, "{s:#}");
    assert_eq!(s["driver_errors"], 0, "{s:#}");

    // A missing binary: conflicts, tallied as driver errors, no crash.
    let v = sb.bench_json(&["--driver", "yonk-no-such-driver-xyz %O %A %B"]);
    let s = &v["summary"];
    assert_eq!(v["tool"], "yonk-no-such-driver-xyz");
    assert_eq!(s["yonk_conflicts"], 2, "{s:#}");
    assert_eq!(s["conflicts_removed"], 0, "{s:#}");
    assert_eq!(s["driver_errors"], 2, "{s:#}");
    let errs = v["driver_errors"].as_array().unwrap();
    let mut paths: Vec<&str> = errs.iter().map(|e| e["path"].as_str().unwrap()).collect();
    paths.sort_unstable();
    assert_eq!(paths, ["app.js", "m.py"]);
    assert!(errs.iter().all(|e| e["kind"] == "missing"), "{errs:#?}");
}

#[test]
fn hanging_driver_times_out_as_a_driver_error() {
    let mut sb = Sandbox::new("timeout");
    sb.write_commit(&[("m.py", F)], "base");
    sb.conflict(
        "add",
        &[("m.py", &format!("{F}\n\ndef b():\n    return 2\n"))],
        &[("m.py", &format!("{F}\n\ndef c():\n    return 3\n"))],
        &[("m.py", F)],
    );
    let drv = sb.driver("hang.sh", "cp \"$2\" \"$1\"; sleep 60");
    let start = std::time::Instant::now();
    let v = sb.bench_json(&["--driver", &format!("{drv} %A %B"), "--driver-timeout", "1"]);
    assert!(start.elapsed() < std::time::Duration::from_secs(30));
    assert_eq!(v["summary"]["conflicts_removed"], 0, "{v:#}");
    assert_eq!(v["summary"]["driver_errors"], 1, "{v:#}");
    assert_eq!(v["driver_errors"][0]["kind"], "timeout");
}

#[test]
fn without_driver_output_is_unchanged() {
    let sb = two_merges("plain");
    let plain = sb.bench_json(&[]);
    assert!(plain.get("tool").is_none(), "{plain:#}");
    assert!(plain.get("driver_errors").is_none());
    assert!(plain["summary"].get("driver_errors").is_none());
    let text = sb.bench_text(&[]);
    assert!(!text.contains("merge driver:"), "{text}");

    // Yonk itself through the wrapper scores exactly as Yonk's own run: the
    // same records, plus only the `tool` and driver-error fields.
    let yonk = sb.yonk.path().to_str().unwrap().to_owned();
    let mut wrapped = sb.bench_json(&["--driver", &format!("{yonk} merge %O %A %B %P")]);
    assert_eq!(wrapped["tool"], "yonk");
    let obj = wrapped.as_object_mut().unwrap();
    obj.remove("tool");
    obj.remove("driver_errors");
    obj["summary"]
        .as_object_mut()
        .unwrap()
        .remove("driver_errors");
    // Minus the Yonk-engine verdict fields, which a `--driver` run leaves
    // out (bead yonk-s88m); this fixture has none to report.
    let mut plain = plain;
    assert_eq!(plain["summary"]["clean_merges_refused"], 0);
    assert_eq!(plain["summary"]["removed_by_bump"], 0);
    strip_engine_fields(&mut plain);
    assert_eq!(wrapped, plain);
}

/// `plain` without the fields a `--driver` run never writes: the Yonk
/// engine's `clean_merges_refused` / `refused_clean_files` and the bump
/// rule's `removed_by_bump*` (summary, `by_kind` entries, merges).
fn strip_engine_fields(plain: &mut Value) {
    const FIELDS: [&str; 4] = [
        "clean_merges_refused",
        "refused_clean_files",
        "removed_by_bump",
        "removed_by_bump_files",
    ];
    let summary = plain["summary"].as_object_mut().unwrap();
    for f in FIELDS {
        summary.remove(f);
    }
    for k in summary["by_kind"].as_object_mut().unwrap().values_mut() {
        k.as_object_mut().unwrap().remove("removed_by_bump");
    }
    for m in plain["merges"].as_array_mut().unwrap() {
        for f in FIELDS {
            m.as_object_mut().unwrap().remove(f);
        }
    }
}

const LIB_BASE: &str = "var depd = require('depd');\nvar deprecate = depd('lib');\n\nfunction helper() {\n  return 1;\n}\n\nfunction a() {\n  return 2;\n}\n\nfunction z() {\n  return 3;\n}\n\nmodule.exports = { a, z };\n";
const HELPER: &str = "function helper() {\n  return 1;\n}\n\n";

/// A `package.json` with `express` at `v`.
fn package_json(v: &str) -> String {
    format!(
        "{{\n  \"name\": \"app\",\n  \"dependencies\": {{\n    \"express\": \"{v}\"\n  }}\n}}\n"
    )
}

/// One merge with both Yonk-engine verdicts: `package.json` bumped on both
/// sides (git conflicts; Yonk removes it only by the bump rule), and
/// `lib.js` where ours deletes `helper` and theirs moves it (git merges
/// cleanly; Yonk keeps the conflict as a refused clean merge).
fn engine_verdicts_repo(name: &str) -> Sandbox {
    let mut sb = Sandbox::new(name);
    sb.write_commit(
        &[
            ("package.json", &package_json("^4.17.1")),
            ("lib.js", LIB_BASE),
        ],
        "base",
    );
    let deleted = LIB_BASE.replace(HELPER, "");
    let moved = deleted.replace("module.exports", &format!("{HELPER}module.exports"));
    sb.conflict(
        "bump",
        &[
            ("package.json", &package_json("^4.18.2")),
            ("lib.js", &deleted),
        ],
        &[
            ("package.json", &package_json("^4.21.0")),
            ("lib.js", &moved),
        ],
        &[("package.json", &package_json("^4.21.0"))],
    );
    sb
}

/// Bead yonk-s88m: an external driver's added and removed conflicts are not
/// labelled with the Yonk engine's verdicts. Even Yonk itself run through
/// `--driver` (same results as the engine run) gets neither label, because
/// the bench cannot know an external driver's reasons.
#[test]
fn external_driver_gets_no_yonk_engine_verdicts() {
    let sb = engine_verdicts_repo("verdicts");

    // The engine run labels both (guards the fixture).
    let plain = sb.bench_json(&[]);
    let s = &plain["summary"];
    assert_eq!(s["conflicts_removed"], 1, "{s:#}");
    assert_eq!(s["conflicts_added"], 1, "{s:#}");
    assert_eq!(s["clean_merges_refused"], 1, "{s:#}");
    assert_eq!(s["removed_by_bump"], 1, "{s:#}");
    assert_eq!(
        plain["merges"][0]["refused_clean_files"],
        serde_json::json!(["lib.js"])
    );
    assert_eq!(
        plain["merges"][0]["removed_by_bump_files"],
        serde_json::json!(["package.json"])
    );
    let text = sb.bench_text(&[]);
    assert!(text.contains("clean merges refused"), "{text}");
    assert!(text.contains("lib.js (refused clean)"), "{text}");
    assert!(text.contains("version-bump rule"), "{text}");

    // Through `--driver`: the same conflicts removed and added, no labels.
    let yonk = sb.yonk.path().to_str().unwrap().to_owned();
    let cmd = format!("{yonk} merge %O %A %B %P");
    let v = sb.bench_json(&["--driver", &cmd]);
    let s = &v["summary"];
    assert_eq!(s["conflicts_removed"], 1, "{s:#}");
    assert_eq!(s["conflicts_added"], 1, "{s:#}");
    assert_eq!(
        v["merges"][0]["yonk_conflicted_files"],
        serde_json::json!(["lib.js"])
    );
    for field in ["clean_merges_refused", "removed_by_bump"] {
        assert!(s.get(field).is_none(), "summary.{field}: {s:#}");
    }
    for k in s["by_kind"].as_object().unwrap().values() {
        assert!(k.get("removed_by_bump").is_none(), "{k:#}");
    }
    let m = &v["merges"][0];
    for field in [
        "clean_merges_refused",
        "refused_clean_files",
        "removed_by_bump",
        "removed_by_bump_files",
    ] {
        assert!(m.get(field).is_none(), "merges[0].{field}: {m:#}");
    }
    let text = sb.bench_text(&["--driver", &cmd]);
    assert!(!text.contains("refused"), "{text}");
    assert!(!text.contains("version-bump rule"), "{text}");
    assert!(text.contains("lib.js (yonk)"), "{text}");

    // An external driver that conflicts on everything: lib.js is still an
    // added conflict, never a refused clean merge.
    let drv = sb.driver("conflict.sh", "exit 1");
    let v = sb.bench_json(&["--driver", &format!("{drv} %A")]);
    assert_eq!(v["summary"]["conflicts_added"], 1, "{v:#}");
    assert!(v["summary"].get("clean_merges_refused").is_none(), "{v:#}");
    assert!(v["merges"][0].get("refused_clean_files").is_none(), "{v:#}");
}

#[test]
fn exec_driver_takes_paths_starting_with_a_dash() {
    let sb = Sandbox::new("dash");
    let a = sb.root.join("tmp").join("a");
    enospc::io_ok(std::fs::write(&a, "x\n"), "writing a test file");
    let mut c = sb.yonk.command();
    c.args(["bench", "--driver", "true %P", "--exec-driver", "o"])
        .arg(&a)
        .args(["b", "-x.js", "7"]);
    sb.env(&mut c);
    let out = enospc::output_ok(c.output(), "running yonk bench");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
