//! Property: a delete on one side versus a change, move, rename or wrap of
//! the same code on the other never merges clean, unless git's line merge
//! is clean too and Yonk's result is byte-identical to it.

use super::delete_vs_change::case;
use crate::line::{self, Labels};
use crate::merge::{merge_files_report, MergeOptions, MergeOutcome};
use proptest::prelude::*;
use std::path::Path;

/// `Err` with the case and both results when the merge is a false clean.
fn check(bytes: &[u8]) -> Result<(), String> {
    let c = case(bytes);
    let r = merge_files_report(
        Path::new(c.path),
        &c.base,
        &c.ours,
        &c.theirs,
        &MergeOptions::default(),
    )
    .map_err(|e| format!("merge failed: {e}"))?;
    if !c.changed {
        // The target was left alone: the delete wins, cleanly.
        return match (&c.want, &r.outcome) {
            (Some(want), MergeOutcome::Clean(text)) if text != want => Err(format!(
                "wrong clean merge: {}\n--- want\n{want}--- merged\n{text}",
                c.label
            )),
            (Some(_), MergeOutcome::Conflict { merged, .. }) => Err(format!(
                "false conflict: {}\n--- base\n{}--- ours\n{}--- theirs\n{}--- merged\n{merged}",
                c.label, c.base, c.ours, c.theirs
            )),
            _ => Ok(()),
        };
    }
    let MergeOutcome::Clean(text) = &r.outcome else {
        return Ok(());
    };
    let git = line::merge_lines(&c.base, &c.ours, &c.theirs, &Labels::default());
    if git.is_clean() && &git.text == text {
        return Ok(());
    }
    Err(format!(
        "false clean merge ({:?}, git clean: {}): {}\n--- base\n{}--- ours\n{}--- theirs\n{}--- merged\n{}--- git\n{}",
        r.strategy,
        git.is_clean(),
        c.label,
        c.base,
        c.ours,
        c.theirs,
        text,
        git.text
    ))
}

/// At least 512 cases (`PROPTEST_CASES` raises it) and a fixed seed so CI
/// is reproducible (`PROPTEST_RNG_SEED` changes it).
fn config() -> ProptestConfig {
    use proptest::test_runner::RngSeed;
    let env = ProptestConfig::default();
    let rng_seed = match env.rng_seed {
        RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
        seed => seed,
    };
    ProptestConfig {
        cases: env.cases.max(512),
        failure_persistence: None,
        rng_seed,
        ..env
    }
}

fn case_bytes() -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(any::<u8>(), 12..20)
}

#[test]
fn fixed_seed_run_generates_rust_and_java() {
    use proptest::test_runner::{RngSeed, TestRunner};
    use std::{cell::RefCell, collections::HashSet};

    let mut runner = TestRunner::new(ProptestConfig {
        cases: 256,
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let seen = RefCell::new(HashSet::new());
    runner
        .run(&case_bytes(), |bytes| {
            seen.borrow_mut().insert(case(&bytes).path);
            check(&bytes).map_err(TestCaseError::fail)
        })
        .unwrap();
    let seen = seen.into_inner();
    assert!(seen.contains("m.rs") && seen.contains("m.java"), "{seen:?}");
}

#[test]
fn rust_and_java_fuzz_seeds() {
    for (lang, bytes) in [
        (
            "Rust",
            include_bytes!("../../../../fuzz/seeds/delete_vs_change/rs"),
        ),
        (
            "Java",
            include_bytes!("../../../../fuzz/seeds/delete_vs_change/java"),
        ),
    ] {
        assert!(case(bytes).label.starts_with(lang));
        check(bytes).unwrap();
    }
}

proptest! {
    #![proptest_config(config())]
    #[test]
    fn delete_versus_change_is_never_a_false_clean_merge(
        bytes in case_bytes()
    ) {
        if let Err(e) = check(&bytes) {
            prop_assert!(false, "{}", e);
        }
    }
}

/// Every generated version parses, and the generator reaches every shape in
/// every language (the property is not vacuous).
#[test]
fn generated_cases_parse_and_cover_every_shape() {
    use crate::parse::parse_entities;
    use crate::Language;
    use std::collections::HashSet;
    let mut seen = HashSet::new();
    let mut changed = 0;
    let mut total = 0;
    for seed in 0u32..4000 {
        let mut bytes: Vec<u8> = (0..16u32)
            .map(|j| {
                (seed.wrapping_mul(2_654_435_761).rotate_left(j * 5) >> 3) as u8
                    ^ (seed >> (j % 12)) as u8
            })
            .collect();
        for ext in 0..=2 {
            bytes.truncate(16);
            if ext != 0 {
                bytes.push(ext);
            }
            total += 1;
            let c = case(&bytes);
            let lang = Language::from_path(Path::new(c.path)).unwrap();
            for v in [&c.base, &c.ours, &c.theirs] {
                parse_entities(lang, v).unwrap_or_else(|e| panic!("{e}: {}\n{v}", c.label));
                assert!(
                    crate::parse::parse_with_tree(lang, v)
                        .is_ok_and(|p| !p.tree.root_node().has_error()),
                    "{}\n{v}",
                    c.label
                );
            }
            changed += usize::from(c.changed);
            let shape = c.label.split(' ').nth(5).unwrap_or_default().to_string();
            seen.insert((c.path, shape));
        }
    }
    assert!(changed * 4 > total * 3, "{changed}");
    for (path, n) in [
        ("m.py", 9),
        ("m.ts", 9),
        ("m.js", 9),
        ("m.go", 6),
        ("m.rs", 9),
        ("m.java", 6),
    ] {
        let shapes = seen.iter().filter(|(p, _)| *p == path).count();
        assert!(shapes >= n, "{path}: {shapes} shapes: {seen:?}");
    }
}

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files_report(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge_files_report never errors")
    .outcome
}

#[test]
fn move_versus_delete_conflicts_where_git_is_clean() {
    let base = "def h(s):\n    t = s.strip()\n    return t.lower()\n\n\ndef a():\n    return 1\n\n\ndef b():\n    return 2\n";
    let deleted = "def a():\n    return 1\n\n\ndef b():\n    return 2\n";
    let moved = "def a():\n    return 1\n\n\ndef b():\n    return 2\n\n\ndef h(s):\n    t = s.strip()\n    return t.lower()\n";
    for (o, t) in [(deleted, moved), (moved, deleted)] {
        assert!(line::merge_lines(base, o, t, &Labels::default()).is_clean());
        let r = merge("m.py", base, o, t);
        assert_eq!(r.conflicts(), 1, "{}", r.text());
    }
}

#[test]
fn swap_versus_delete_conflicts_where_git_keeps_the_deleted_one() {
    // Swapping two units moves either one, so git's clean text can keep the
    // one the other side deleted (bead yonk-fae20).
    let base = "def f0():\n    return 0\n\n\ndef f1():\n    return 1\n";
    let deleted = "def f1():\n    return 1\n";
    let swapped = "def f1():\n    return 1\n\n\ndef f0():\n    return 0\n";
    for (o, t) in [(deleted, swapped), (swapped, deleted)] {
        assert!(line::merge_lines(base, o, t, &Labels::default()).is_clean());
        let r = merge("m.py", base, o, t);
        assert!(r.conflicts() >= 1, "{}", r.text());
    }
}

/// Regression for the CI fuzzer find in yonk-slg.42 (input
/// `fuzz/seeds/delete_vs_change/ts_wrapped_move_last`): TypeScript, `f0`
/// wrapped in `if (process.env.DEBUG) { ... }`, one side moves it last with
/// edits while the other changes its body. Must conflict (or be git's own
/// clean line merge), never a false clean merge.
#[test]
fn fuzz_find_wrapped_move_last_versus_change_is_not_clean() {
    let bytes = [
        0x9d, 0x0e, 0x00, 0x8c, 0x61, 0x7a, 0x76, 0x30, 0x61, 0x6d, 0x08, 0x01, 0x02,
    ];
    assert_eq!(
        bytes.as_slice(),
        include_bytes!("../../../../fuzz/seeds/delete_vs_change/ts_wrapped_move_last")
    );
    let c = case(&bytes);
    assert!(c.changed, "{}", c.label);
    assert!(
        c.label.contains("base_wrapped=true MoveLast"),
        "{}",
        c.label
    );
    check(&bytes).unwrap_or_else(|e| panic!("{e}"));
    // git's line merge conflicts here, so the only right answer is a conflict.
    assert!(!line::merge_lines(&c.base, &c.ours, &c.theirs, &Labels::default()).is_clean());
    let r = merge(c.path, &c.base, &c.ours, &c.theirs);
    assert!(r.conflicts() > 0, "{}", r.text());
}

/// One version of a file whose last code is an anonymous top-level
/// statement (a loop over removed names) folded into the unit before it
/// (bead yonk-slg.40, express 62e12fe). `edit`: 0 leaves the statement
/// alone, 1 drops a name, 2 changes its body line, 3 splits it into a named
/// declaration plus a statement over it. `add`: 0 adds nothing, 1 a keyed
/// statement and 2 a function right above it. `keep`: whether the
/// statement (and its comment) is there at all.
fn loose_statement(lang: &str, keep: bool, edit: usize, add: usize) -> String {
    let py = lang == "py";
    let mut s = String::from(if py {
        "a = load('a')\n"
    } else {
        "exports.a = require('a');\n"
    });
    match (add, py) {
        (1, true) => s.push_str("b = load('b')\n"),
        (1, false) => s.push_str("exports.b = require('b');\n"),
        (2, true) => s.push_str("\n\ndef helper(x):\n    y = x + 1\n    return y\n"),
        (2, false) => s.push_str("\nfunction helper(x) {\n  const y = x + 1;\n  return y;\n}\n"),
        _ => {}
    }
    if !keep {
        return s;
    }
    let names = if edit == 1 {
        vec!["'x'"]
    } else {
        vec!["'b'", "'x'"]
    };
    let ind = if py { "    " } else { "  " };
    let list: String = names.iter().map(|n| format!("{ind}{n},\n")).collect();
    let body = match (edit == 2, py) {
        (false, true) => "globals()[name] = removed(name)",
        (true, true) => "globals()[name] = gone(name, 'see the changelog')",
        (false, false) => "Object.defineProperty(exports, name, { get: removed(name) });",
        (true, false) => {
            "Object.defineProperty(exports, name, { get: gone(name, 'see the changelog') });"
        }
    };
    s.push_str(if py { "\n\n" } else { "\n" });
    s.push_str(if py {
        "# Removed names throw.\n\n"
    } else {
        "/**\n * Removed names throw.\n */\n\n"
    });
    match (edit == 3, py) {
        (true, true) => s.push_str(&format!(
            "REMOVED = [\n{list}]\n\nfor name in REMOVED:\n    {body}\n"
        )),
        (true, false) => s.push_str(&format!(
            "var removed = [\n{list}];\n\nremoved.forEach(function (name) {{\n  {body}\n}});\n"
        )),
        (false, true) => s.push_str(&format!("for name in [\n{list}]:\n    {body}\n")),
        (false, false) => s.push_str(&format!(
            "[\n{list}].forEach(function (name) {{\n  {body}\n}});\n"
        )),
    }
    s
}

/// One side deletes an anonymous top-level statement; the other edits it
/// (or splits it into a named declaration plus a statement), with or
/// without adding a unit right above it. Never a clean merge that keeps the
/// deleted statement: a conflict, or git's clean line merge byte for byte.
/// Where the other side left the statement alone, the delete wins.
#[test]
fn deleted_loose_statement_versus_an_edit_conflicts() {
    for lang in ["js", "ts", "py"] {
        let path = format!("m.{lang}");
        let base = loose_statement(lang, true, 0, 0);
        for edit in 0..4 {
            for add in 0..3 {
                let deleter = loose_statement(lang, false, 0, 0);
                let changer = loose_statement(lang, true, edit, add);
                if changer == base {
                    continue;
                }
                for swap in [false, true] {
                    let (o, t) = if swap {
                        (&changer, &deleter)
                    } else {
                        (&deleter, &changer)
                    };
                    let label = format!("{lang} edit={edit} add={add} swap={swap}");
                    let r = merge(&path, &base, o, t);
                    let git = line::merge_lines(&base, o, t, &Labels::default());
                    match &r {
                        MergeOutcome::Clean(text) if edit == 0 => {
                            // Untouched statement: the delete wins, and the
                            // addition stays.
                            let want = loose_statement(lang, false, 0, add);
                            assert!(
                                text == &want || (git.is_clean() && text == &git.text),
                                "{label}: wrong clean merge\n{text}"
                            );
                        }
                        MergeOutcome::Clean(text) => assert!(
                            git.is_clean() && text == &git.text,
                            "{label}: false clean merge (git clean: {})\n--- base\n{base}--- ours\n{o}--- theirs\n{t}--- merged\n{text}",
                            git.is_clean()
                        ),
                        MergeOutcome::Conflict { merged, .. } => {
                            assert!(merged.contains("<<<<<<<"), "{label}: {merged}");
                            // The express repro must conflict: git does.
                            if edit != 0 {
                                continue;
                            }
                            assert!(!git.is_clean(), "{label}: false conflict\n{merged}");
                        }
                    }
                }
            }
        }
    }
}

/// Code cut from a unit is only stranded when the other side deleted it:
/// one side adds a unit above the statement (which then carries it), the
/// other edits an unrelated line. Clean, as git is.
#[test]
fn addition_above_a_loose_statement_versus_an_unrelated_edit_merges() {
    for lang in ["js", "py"] {
        let path = format!("m.{lang}");
        let base = loose_statement(lang, true, 0, 0);
        let added = loose_statement(lang, true, 0, 2);
        let edited = base.replacen("('a')", "('a2')", 1);
        for (o, t) in [(&added, &edited), (&edited, &added)] {
            let r = merge(&path, &base, o, t);
            let MergeOutcome::Clean(text) = &r else {
                panic!("{lang}: conflict\n{}", r.text());
            };
            assert!(text.contains("('a2')") && text.contains("helper"), "{text}");
            assert!(text.contains("Removed names throw"), "{text}");
        }
    }
}

/// Fuzz (delete_vs_change, PR #435's CI): a TS class method deleted on one
/// side and changed on the other (`methods=true n=5 k=1 MoveFirst
/// target_edit=Some(2) deleter_edit=Some((2, 2)) changer_edit=Some((2, 2))
/// swap=true`, libFuzzer input `AQEDflsWAP/8d59mdAEBAA==`). It must conflict,
/// or merge exactly as git does.
#[test]
fn fuzz_ts_method_deleted_vs_changed_is_not_a_false_clean_merge() {
    let bytes = [
        1u8, 1, 3, 126, 91, 22, 0, 255, 252, 119, 159, 102, 116, 1, 1, 0,
    ];
    let c = case(&bytes);
    assert!(c.changed, "{}", c.label);
    for want in ["Ts", "methods=true", "n=5", "k=1", "MoveFirst", "swap=true"] {
        assert!(c.label.contains(want), "{}", c.label);
    }
    check(&bytes).unwrap();
}
