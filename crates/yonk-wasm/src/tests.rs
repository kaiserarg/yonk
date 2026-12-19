use super::*;
use std::path::PathBuf;

fn input(path: &str, base: &str, ours: &str, theirs: &str) -> MergeInput {
    MergeInput {
        path: path.into(),
        base: base.into(),
        ours: ours.into(),
        theirs: theirs.into(),
        style: None,
    }
}

#[path = "../../yonk-core/src/test_support.rs"]
mod test_support;

fn fixtures_dir() -> PathBuf {
    test_support::manifest_dir().join("../../tests/fixtures")
}

/// The options `yonk merge` (`crates/yonk/src/merge_cmd.rs`) runs with its
/// defaults: `git merge`'s histogram diff and zealous merge level, spelled
/// out here rather than taken from the crate under test.
fn cli_options() -> MergeOptions {
    MergeOptions {
        line: line::MergeOptions {
            diff_algorithm: line::DiffAlgorithm::Histogram,
            level: line::MergeLevel::Zealous,
            ..Default::default()
        },
        ..MergeOptions::default()
    }
}

/// The fixture cases: each dir with a `base.<ext>`; a dir without one (such
/// as `decorators/`) groups cases in its subdirectories, and `verify_*` dirs
/// are whole repos for the test map, not merge cases.
fn fixture_cases() -> Vec<(String, PathBuf, String)> {
    let base_ext = |dir: &Path| {
        std::fs::read_dir(dir).unwrap().find_map(|e| {
            let f = e.unwrap().file_name().to_string_lossy().into_owned();
            f.strip_prefix("base.").map(str::to_owned)
        })
    };
    let mut cases = Vec::new();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(fixtures_dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        // `bumps/` cases need their real file name (package.json, uv.lock, ...);
        // the structured drivers' own tests read them.
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy();
            !n.starts_with("verify_") && n != "bumps"
        })
        .collect();
    dirs.sort();
    for dir in dirs {
        let group = dir.file_name().unwrap().to_string_lossy().into_owned();
        if let Some(ext) = base_ext(&dir) {
            cases.push((group, dir, ext));
            continue;
        }
        let mut subs: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_dir())
            .collect();
        subs.sort();
        for sub in subs {
            let ext = base_ext(&sub).unwrap_or_else(|| panic!("{}: no base.<ext>", sub.display()));
            let name = format!("{group}/{}", sub.file_name().unwrap().to_string_lossy());
            cases.push((name, sub, ext));
        }
    }
    cases
}

/// Non-blank lines, trimmed, as a sorted multiset, for comparing with git's
/// own clean merge the way `crates/yonk/tests/bench_regressions.rs` does.
fn line_multiset(s: &str) -> Vec<&str> {
    let mut v: Vec<&str> = s.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    v.sort_unstable();
    v
}

/// Benchmark cases Yonk still loses to git on (`bench_regress_known.txt`,
/// owned by `crates/yonk/tests/bench_regressions.rs`): the playground must
/// still match the CLI there, but not git.
fn known_bench_misses() -> Vec<String> {
    let text =
        std::fs::read_to_string(fixtures_dir().join("bench_regress_known.txt")).unwrap_or_default();
    text.lines()
        .filter_map(|l| l.split('#').next()?.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

/// Every fixture merges through the playground API exactly as `yonk merge`
/// would (the same text and conflict count as yonk-core's entity merge with
/// the CLI's options), and meets the fixture's own expectation: an
/// `expect_conflict` marker or a README `expect: conflict` or `expect: caught`
/// (the benchmark regressions) must conflict, never merge cleanly.
#[test]
fn fixtures_merge_like_the_cli() {
    let cases = fixture_cases();
    assert!(cases.len() >= 30, "fixture corpus went missing");
    let known = known_bench_misses();
    for (name, dir, ext) in cases {
        let read = |stem: &str| std::fs::read_to_string(dir.join(format!("{stem}.{ext}"))).ok();
        let path = format!("case.{ext}");
        let i = input(
            &path,
            &read("base").unwrap(),
            &read("ours").unwrap(),
            &read("theirs").unwrap(),
        );
        let got = merge(&i);
        let core = merge_one(
            Path::new(&path),
            &i.base,
            &i.ours,
            &i.theirs,
            &cli_options(),
        );
        assert_eq!(got.merged, core.outcome.text(), "{name}");
        assert_eq!(got.conflicts, core.outcome.conflicts(), "{name}");
        // Markers at a line's start: a file may hold the text in a
        // string or comment (bench/e2e/run.py, bead yonk-2py3).
        assert_eq!(
            got.conflicts == 0,
            !got.merged.lines().any(|l| l.starts_with("<<<<<<<")),
            "{name}"
        );

        let readme = std::fs::read_to_string(dir.join("README")).unwrap_or_default();
        let bench_expect = readme
            .lines()
            .find_map(|l| l.strip_prefix("expect:"))
            .map(str::trim);
        if dir.join("expect_conflict").exists()
            || matches!(bench_expect, Some("conflict" | "caught"))
        {
            // `expect: caught`: git merges clean but leaves a real break that
            // Yonk keeps as a conflict (see crates/yonk/tests/bench_regressions.rs).
            assert!(
                got.conflicts > 0,
                "{name}: FALSE CLEAN MERGE, must conflict"
            );
        } else if bench_expect.is_some() {
            if known.contains(&name) {
                continue; // a known miss: the CLI conflicts here too
            }
            // `expect: clean`: expected.<ext> is git's own merge; Yonk may
            // order lines differently but must keep the same lines.
            assert_eq!(got.conflicts, 0, "{name}");
            let expected = read("expected").unwrap();
            assert_eq!(
                line_multiset(&got.merged),
                line_multiset(&expected),
                "{name}"
            );
        } else if let Some(expected) = read("expected") {
            assert_eq!(got.conflicts, 0, "{name}");
            assert_eq!(got.merged, expected, "{name}");
        }
    }
}

#[test]
fn unsupported_language_falls_back_to_line_merge() {
    let r = merge(&input("notes.txt", "a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n"));
    assert_eq!(r.merged, "A\nb\nC\n");
    assert_eq!(r.conflicts, 0);
    assert_eq!(r.strategy, "line (unsupported language)");
    assert_eq!(r.language, None);
    assert!(r.findings.is_empty());
}

#[test]
fn line_conflict_is_reported_with_markers() {
    let r = merge(&input("notes.txt", "a\n", "b\n", "c\n"));
    assert_eq!(r.conflicts, 1);
    assert_eq!(r.git_conflicts, 1);
    assert!(r.merged.contains("<<<<<<<") && r.merged.contains(">>>>>>>"));
}

#[test]
fn conflict_style_is_honoured() {
    let mut i = input("notes.txt", "a\n", "b\n", "c\n");
    i.style = Some("diff3".into());
    let r = merge(&i);
    assert_eq!(r.conflicts, 1);
    assert!(r.merged.contains("|||||||"), "{}", r.merged);
    i.style = Some("bogus".into());
    assert!(!merge(&i).merged.contains("|||||||"));
}

#[test]
fn entity_merge_resolves_what_git_conflicts_on() {
    let base = "def a():\n    return 1\n\n\ndef b():\n    return 2\n";
    let ours = "def a():\n    return 1\n\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n";
    let theirs = "def a():\n    return 1\n\n\ndef b():\n    return 2\n\n\ndef d():\n    return 4\n";
    let r = merge(&input("m.py", base, ours, theirs));
    assert_eq!(r.conflicts, 0, "{}", r.merged);
    assert_eq!(r.git_conflicts, 1, "git's line merge conflicts here");
    assert!(r.merged.contains("def c()") && r.merged.contains("def d()"));
    assert_eq!(r.language.as_deref(), Some("python"));
}

#[test]
fn semantic_findings_are_reported() {
    let base = "def f():\n    return 1\n";
    let ours = "def f():\n    return 2\n";
    let theirs = "def f():\n    x = 1\n    return 1\n";
    let r = merge(&input("m.py", base, ours, theirs));
    assert!(
        r.conflicts > 0 || !r.findings.is_empty(),
        "both sides edited f: expected a conflict or a both-edited finding"
    );

    let base = "def helper():\n    return 1\n\n\ndef main():\n    return 0\n";
    let ours = "def helper2():\n    return 1\n\n\ndef main():\n    return 0\n";
    let theirs = "def helper():\n    return 1\n\n\ndef main():\n    return helper()\n";
    let r = merge(&input("m.py", base, ours, theirs));
    let broken = |fs: &[checks::Finding]| {
        fs.iter()
            .any(|f| f.kind == checks::FindingKind::BrokenReference && f.symbol == "helper")
    };
    // Git merges this cleanly into broken code. Yonk either keeps a conflict
    // (and shows the break in git's result) or keeps git's result flagged.
    assert_eq!(r.git_conflicts, 0);
    if r.conflicts > 0 {
        assert!(broken(&r.git_breaks), "{:?}", r.git_breaks);
    } else {
        assert!(broken(&r.findings), "{:?}", r.findings);
    }
}

#[test]
fn git_breaks_stay_empty_without_a_break() {
    // A real conflict git also has: no clean git result to blame.
    let base = "def add(a, b):\n    return a + b\n";
    let ours = "def add(a, b):\n    return a + b + 1\n";
    let theirs = "def add(a, b):\n    return a + b + 2\n";
    let r = merge(&input("a.py", base, ours, theirs));
    assert!(r.conflicts > 0);
    assert!(r.git_breaks.is_empty(), "{:?}", r.git_breaks);
    // A clean merge.
    let r = merge(&input("a.py", base, ours, base));
    assert!(r.git_breaks.is_empty());
    // A TOML real conflict that is no break.
    let r = merge(&input(
        "Cargo.toml",
        "[a]\nv = 1\n",
        "[a]\nv = 2\n",
        "[a]\nv = 3\n",
    ));
    assert!(r.conflicts > 0);
    assert!(r.git_breaks.is_empty(), "{:?}", r.git_breaks);
}

#[test]
fn toml_break_is_named_in_git_breaks() {
    let base = "[\"a b\"]\nx = 1\ny = 1\nw = 1\n";
    let ours = "[\"a b\"]\nz.\"q r\" = 1\nx = 1\ny = 1\nw = 1\n";
    let theirs = "[\"a b\"]\nx = 1\ny = 1\nw = 1\nz.\"q r\" = 2\n";
    let r = merge(&input("Cargo.toml", base, ours, theirs));
    assert_eq!(r.conflicts, 1);
    assert_eq!(r.git_breaks.len(), 1, "{:?}", r.git_breaks);
    assert_eq!(
        r.git_breaks[0].kind,
        checks::FindingKind::DuplicateDefinition
    );
    assert_eq!(r.git_breaks[0].symbol, "\"a b\".z.\"q r\"");
}

#[test]
fn json_api_round_trips_and_never_panics() {
    let out = merge_json(r#"{"path":"a.txt","base":"a\n","ours":"b\n","theirs":"a\n"}"#);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["merged"], "b\n");
    assert_eq!(v["conflicts"], 0);
    assert_eq!(v["strategy"], "trivial");
    assert!(v["findings"].is_array());

    for bad in ["", "not json", "[1,2]", r#"{"base": 3}"#] {
        let v: serde_json::Value = serde_json::from_str(&merge_json(bad)).unwrap();
        assert!(v["error"].is_string(), "{bad}: {v}");
    }
    // Missing fields default to empty strings.
    let v: serde_json::Value = serde_json::from_str(&merge_json("{}")).unwrap();
    assert_eq!(v["merged"], "");
}
