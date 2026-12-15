//! End to end with Jujutsu: Yonk is registered as a jj merge tool, either by
//! `yonk setup --jj` or by hand from the TOML snippet in `docs/jj.md`, then
//! `jj resolve --tool yonk` resolves a conflict that jj's line merge leaves
//! (two sides each add a different Python function at the end of a file). A
//! true conflict (both sides change the same function) must stay a conflict.
//!
//! Skipped (passes with a note) when `jj` isn't installed. Set `JJ_BIN` or
//! `YONK_TEST_JJ` to a jj binary to use one that isn't on PATH. Set `YONK_TEST_JJ_REQUIRED=1`
//! to fail instead of skipping (CI's `jj` workflow does, so the test can't
//! silently stop running there). No network: everything runs in a temp dir
//! with an isolated HOME and jj config.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Sandbox {
    root: PathBuf,
    jj: OsString,
    path_var: OsString,
}

impl Sandbox {
    fn new(jj: OsString, name: &str) -> Sandbox {
        let root = std::env::temp_dir().join(format!("yonk-jj-e2e-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::write(
            root.join("home/jj-user.toml"),
            "[user]\nname = \"Yonk Test\"\nemail = \"test@example.com\"\n",
        )
        .unwrap();
        // jj runs `program = "yonk"` from PATH: put the freshly built binary first.
        let bin_dir = Path::new(env!("CARGO_BIN_EXE_yonk")).parent().unwrap();
        let mut paths = vec![bin_dir.to_path_buf()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let path_var = std::env::join_paths(paths).unwrap();
        Sandbox { root, jj, path_var }
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn cmd(&self, program: &OsString, dir: &Path) -> Command {
        let home = self.root.join("home");
        let mut c = Command::new(program);
        c.current_dir(dir)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("JJ_CONFIG", home.join("jj-user.toml"))
            .env("GIT_CONFIG_GLOBAL", home.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PATH", &self.path_var)
            .env_remove("JJ_USER")
            .env_remove("JJ_EMAIL");
        c
    }

    fn jj(&self, args: &[&str]) -> Output {
        let out = self
            .cmd(&self.jj, &self.repo())
            .args(args)
            .output()
            .expect("run jj");
        assert!(
            out.status.success(),
            "jj {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.cmd(&env!("CARGO_BIN_EXE_yonk").into(), &self.repo())
            .args(args)
            .output()
            .expect("run yonk")
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.repo().join(name), text).unwrap();
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn find_jj() -> Option<OsString> {
    let jj = ["JJ_BIN", "YONK_TEST_JJ"]
        .iter()
        .find_map(|k| std::env::var_os(k).filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "jj".into());
    let ok = Command::new(&jj)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    ok.then_some(jj)
}

/// True when `YONK_TEST_JJ_REQUIRED` is set to anything but empty or `0`.
fn jj_required() -> bool {
    std::env::var_os("YONK_TEST_JJ_REQUIRED").is_some_and(|v| !v.is_empty() && v != "0")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// The jj binary, or `None` after printing why the test is skipped.
fn jj_or_skip() -> Option<OsString> {
    let jj = find_jj();
    if jj.is_none() {
        assert!(
            !jj_required(),
            "jj not found but YONK_TEST_JJ_REQUIRED is set (JJ_BIN={:?}, YONK_TEST_JJ={:?})",
            std::env::var_os("JJ_BIN"),
            std::env::var_os("YONK_TEST_JJ")
        );
        eprintln!("skipping: jj is not installed (set JJ_BIN or YONK_TEST_JJ to a jj binary)");
    }
    jj
}

/// The ```toml block of `docs/jj.md`: the config users paste by hand.
fn documented_snippet() -> &'static str {
    const DOC: &str = include_str!("../../../docs/jj.md");
    let start = DOC
        .find("```toml\n")
        .expect("docs/jj.md has a ```toml block")
        + 8;
    let len = DOC[start..].find("```").expect("toml block is closed");
    let snippet = &DOC[start..start + len];
    assert!(snippet.starts_with("[merge-tools.yonk]"), "{snippet}");
    snippet
}

/// `jj git init`, then base -> left and base -> right, then a merge commit
/// `@` on top of both. Asserts jj's own merge leaves `name` conflicted.
fn conflicted_merge(sb: &Sandbox, name: &str, base: &str, left: &str, right: &str) {
    let init = sb
        .cmd(&sb.jj, &sb.root)
        .args(["git", "init", "repo"])
        .output()
        .expect("run jj git init");
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    sb.write(name, base);
    sb.jj(&["describe", "-m", "base"]);
    sb.jj(&["bookmark", "create", "base", "-r", "@"]);
    sb.jj(&["new", "base", "-m", "left"]);
    sb.write(name, left);
    sb.jj(&["bookmark", "create", "left", "-r", "@"]);
    sb.jj(&["new", "base", "-m", "right"]);
    sb.write(name, right);
    sb.jj(&["bookmark", "create", "right", "-r", "@"]);
    sb.jj(&["new", "left", "right", "-m", "merge"]);

    let list = sb.jj(&["resolve", "--list"]);
    assert!(
        stdout(&list).contains(name),
        "jj's own merge should conflict: {}",
        stdout(&list)
    );
}

/// Change ids of `@` if jj still records a conflict there (empty if none).
/// `resolve --list` exits non-zero when there is none, so use the revset.
fn conflicts_at_head(sb: &Sandbox) -> String {
    let out = sb.jj(&[
        "log",
        "--no-graph",
        "-r",
        "conflicts() & @",
        "-T",
        "change_id",
    ]);
    stdout(&out).trim().to_owned()
}

/// Register yonk the way a user following `docs/jj.md` by hand would: paste
/// the documented snippet into the user config (`jj config edit --user`).
fn configure_from_docs(sb: &Sandbox) {
    let cfg = sb.root.join("home/jj-user.toml");
    let mut text = std::fs::read_to_string(&cfg).unwrap();
    text.push('\n');
    text.push_str(documented_snippet());
    std::fs::write(&cfg, text).unwrap();
    let got = sb.jj(&["config", "get", "merge-tools.yonk.program"]);
    assert_eq!(stdout(&got).trim(), "yonk");
}

const BASE: &str = "def a():\n    return 1\n";

#[test]
fn jj_resolve_with_yonk_merges_two_added_functions() {
    let Some(jj) = jj_or_skip() else { return };
    let sb = Sandbox::new(jj, "setup");
    conflicted_merge(
        &sb,
        "m.py",
        BASE,
        &format!("{BASE}\n\ndef b():\n    return 2\n"),
        &format!("{BASE}\n\ndef c():\n    return 3\n"),
    );

    // Register yonk in the repo config, then let jj call it.
    let setup = sb.yonk(&["setup", "--jj"]);
    assert!(
        setup.status.success(),
        "yonk setup --jj: {}",
        String::from_utf8_lossy(&setup.stderr)
    );
    let cfg = sb.jj(&["config", "get", "merge-tools.yonk.program"]);
    assert_eq!(stdout(&cfg).trim(), "yonk");

    sb.jj(&["resolve", "--tool", "yonk", "m.py"]);

    let merged = std::fs::read_to_string(sb.repo().join("m.py")).unwrap();
    assert!(!merged.contains("<<<<<<<"), "{merged}");
    for f in ["def a():", "def b():", "def c():"] {
        assert!(merged.contains(f), "{merged:?} lacks {f:?}");
    }
    assert_eq!(conflicts_at_head(&sb), "", "@ still has conflicts");
}

#[test]
fn documented_snippet_resolves_two_added_functions() {
    let Some(jj) = jj_or_skip() else { return };
    let sb = Sandbox::new(jj, "docs-clean");
    conflicted_merge(
        &sb,
        "m.py",
        BASE,
        &format!("{BASE}\n\ndef b():\n    return 2\n"),
        &format!("{BASE}\n\ndef c():\n    return 3\n"),
    );
    configure_from_docs(&sb);

    sb.jj(&["resolve", "--tool", "yonk", "m.py"]);

    let merged = std::fs::read_to_string(sb.repo().join("m.py")).unwrap();
    assert!(!merged.contains("<<<<<<<"), "{merged}");
    for f in ["def a():", "def b():", "def c():"] {
        assert!(merged.contains(f), "{merged:?} lacks {f:?}");
    }
    assert_eq!(conflicts_at_head(&sb), "", "@ still has conflicts");
}

/// True conflicts no merge tool may resolve cleanly: (name, file, base, left, right).
const TRUE_CONFLICTS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "same-body",
        "m.py",
        BASE,
        "def a():\n    return 2\n",
        "def a():\n    return 3\n",
    ),
    (
        "both-add-same-name",
        "m.py",
        BASE,
        "def a():\n    return 1\n\n\ndef b():\n    return 2\n",
        "def a():\n    return 1\n\n\ndef b():\n    return 3\n",
    ),
    (
        "modify-delete",
        "m.py",
        "def a():\n    return 1\n\n\ndef b():\n    return 2\n",
        "def a():\n    return 1\n\n\ndef b():\n    return 20\n",
        "def a():\n    return 1\n",
    ),
    (
        "plain-text",
        "notes.txt",
        "a\nb\nc\n",
        "a\nx\nc\n",
        "a\ny\nc\n",
    ),
    // Lines that look like conflict markers make jj expect longer markers
    // (`$marker_length` > 7); Yonk must write markers of that length.
    (
        "marker-like-lines",
        "notes.md",
        "Title\n=======\n<<<<<<< not a marker\na\n",
        "Title\n=======\n<<<<<<< not a marker\nx\n",
        "Title\n=======\n<<<<<<< not a marker\ny\n",
    ),
];

#[test]
fn documented_snippet_keeps_a_true_conflict() {
    let Some(jj) = jj_or_skip() else { return };
    for &(case, file, base, left, right) in TRUE_CONFLICTS {
        let sb = Sandbox::new(jj.clone(), &format!("docs-conflict-{case}"));
        conflicted_merge(&sb, file, base, left, right);
        configure_from_docs(&sb);

        // Yonk exits 1 (a `merge-conflict-exit-codes` entry) and writes
        // markers jj can parse, so jj accepts the result and the commit
        // stays conflicted. A jj error here means jj could not read Yonk's
        // markers.
        let out = sb
            .cmd(&sb.jj, &sb.repo())
            .args(["resolve", "--tool", "yonk", file])
            .output()
            .expect("run jj resolve");
        assert!(
            out.status.success(),
            "{case}: jj resolve --tool yonk failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let merged = std::fs::read_to_string(sb.repo().join(file)).unwrap();
        assert_ne!(
            conflicts_at_head(&sb),
            "",
            "{case}: a true conflict was resolved cleanly: {merged}"
        );
        assert!(merged.contains("<<<<<<<"), "{case}: {merged}");
    }
}
