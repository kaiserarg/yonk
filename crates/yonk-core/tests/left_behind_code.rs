//! Loose code that stays when one side deletes the definition before it keeps
//! its place among what the other side adds.

use std::path::Path;

use yonk_core::{merge::MergeOptions, merge_files, MergeOutcome};

const TS: &str = "if (x1) {\n  y1();\n}\n";
const PY: &str = "if x1:\n    y1()\n";

/// The lines that hold code: blank lines are not what these tests are about.
fn code(text: &str) -> Vec<&str> {
    text.lines().filter(|l| !l.trim().is_empty()).collect()
}

/// Merge with the deletion on either side; both must give the code of `want`.
#[track_caller]
fn assert_both_ways(path: &str, base: &str, deleted: &str, added: &str, want: &str) {
    for (ours, theirs) in [(deleted, added), (added, deleted)] {
        match merge_files(Path::new(path), base, ours, theirs, &MergeOptions::default()) {
            Ok(MergeOutcome::Clean(text)) => {
                assert_eq!(code(&text), code(want), "\nours:\n{ours}\ntheirs:\n{theirs}");
            }
            other => panic!("{other:?}\nours:\n{ours}\ntheirs:\n{theirs}"),
        }
    }
}

#[test]
fn an_addition_above_the_deleted_definition_stays_above() {
    for (path, gone, added, code) in [
        ("a.ts", "class C0 {\n}\n\n", "y100(100);\n\n", TS),
        ("a.ts", "class C0 {\n}\n\n", "const k = 5;\n\n", TS),
        (
            "a.ts",
            "function f0() {\n  q();\n}\n\n",
            "y100(100);\n\n",
            TS,
        ),
        ("a.ts", "const c0 = 1;\n\n", "y100(100);\n\n", TS),
        ("a.py", "def f0():\n    q()\n\n\n", "K = 5\n\n\n", PY),
    ] {
        let base = format!("{gone}{code}");
        let theirs = format!("{added}{base}");
        assert_both_ways(path, &base, code, &theirs, &format!("{added}{code}"));
    }
}

/// The deleting side also edits the code it keeps.
#[test]
fn edited_code_keeps_its_place() {
    let base = format!("class C0 {{\n}}\n\n{TS}");
    let edited = TS.replace("y1", "y2");
    let theirs = format!("y100(100);\n\n{base}");
    let want = format!("y100(100);\n\n{edited}");
    assert_both_ways("a.ts", &base, &edited, &theirs, &want);
}

/// The deleting side adds more code before what it keeps than it keeps.
#[test]
fn kept_code_below_new_code_keeps_its_place() {
    let base = format!("class C0 {{\n}}\n\n{TS}");
    let ours = format!("n1();\nn2();\nn3();\n{TS}");
    let theirs = format!("y100(100);\n\n{base}");
    let want = format!("y100(100);\n\n{ours}");
    assert_both_ways("a.ts", &base, &ours, &theirs, &want);
}

/// The code is folded into a function that the deleting side adds before it.
#[test]
fn code_folded_into_a_new_definition_keeps_its_place() {
    let h = "function h() {\n  hh();\n}\n\n";
    let base = format!("class C0 {{\n}}\n\n{TS}");
    let theirs = format!("const k = 5;\n\n{base}");
    let want = format!("const k = 5;\n\n{h}{TS}");
    assert_both_ways("a.ts", &base, &format!("{h}{TS}"), &theirs, &want);
}

/// A class added after the code stays after it, also when the deleting side
/// adds a definition there too.
#[test]
fn an_addition_below_the_code_stays_below() {
    let k = "\nclass K {\n  a() {\n    w();\n  }\n}\n";
    let base = format!("function f0() {{\n  q();\n}}\n\n{TS}");
    let ours = format!("{TS}\nfunction h() {{\n  hh();\n}}\n");
    let theirs = format!("{base}{k}");
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let Ok(MergeOutcome::Clean(text)) =
            merge_files(Path::new("a.ts"), &base, o, t, &MergeOptions::default()) else {
            panic!("not clean");
        };
        assert!(text.starts_with(TS), "{text}");
        assert!(text.contains(k) && text.contains("function h()"), "{text}");
    }
}

/// A new statement that shares only a generic line (`else:`) with the code
/// of a deleted unit is an addition: it stays where its side wrote it.
#[test]
fn a_generic_line_is_no_sign_of_the_same_code() {
    let py = |n: &str| format!("if x{n}:\n    y{n}()\nelse:\n    z{n}()\n\n\n");
    let ts = |n: &str| format!("if (x{n}) {{\n  y{n}();\n}} else {{\n  z{n}();\n}}\n\n");
    let catch = |n: &str| format!("try {{\n  y{n}();\n}} catch (e) {{\n  z{n}();\n}}\n\n");
    let except = |n: &str| format!("try:\n    y{n}()\nexcept OSError:\n    z{n}()\n\n\n");
    let class = "class C2:\n    def m2(self):\n        w2()\n\n\n";
    let tried = "try:\n    t3()\nexcept E3:\n    pass\n\n\n";
    let (f5, f102, f201) = (
        "def f5():\n    q5()\n",
        "def f102():\n    q102()\n\n\n",
        "def f201():\n    q201()\n\n\n",
    );
    let ts_class = "class C2 {\n  m2() {\n    w2();\n  }\n}\n\n";
    // Path, base, one side (its `if x101` comes before the next line), other.
    let two = format!("{class}call3()\n\n\n{}K5 = 5\n", py("4"));
    let one = format!("{class}call3()\n\n\nK5 = 5\n");
    let cases = [
        // `else:` twice in base.
        (
            "a.py",
            format!("{}{two}", py("1")),
            format!("{}{two}", py("101")),
            format!("call3()\n\n\ncall201()\n\n\n{}K5 = 5\n", py("4")),
            "call3()",
        ),
        (
            "a.py",
            format!("{}K2 = 2\n\n\n{tried}{}{f5}", py("1"), py("4")),
            format!("{}K2 = 2\n\n\n{tried}{f102}{}{f5}", py("101"), py("4")),
            format!("{f201}{tried}call202()\n\n\n{}{f5}", py("4")),
            "t3()",
        ),
        // Once.
        (
            "a.py",
            format!("{}{one}", py("1")),
            format!("{}{one}", py("101")),
            "call3()\n\n\ncall201()\n\n\nK5 = 5\n".to_owned(),
            "call3()",
        ),
        (
            "a.py",
            format!("{}{one}", except("1")),
            format!("{}{one}", except("101")),
            "call3()\n\n\ncall201()\n\n\nK5 = 5\n".to_owned(),
            "call3()",
        ),
        (
            "a.ts",
            format!("{}{ts_class}call3();\n\nconst k5 = 5;\n", ts("1")),
            format!("{}{ts_class}call3();\n\nconst k5 = 5;\n", ts("101")),
            "call3();\n\ncall201();\n\nconst k5 = 5;\n".to_owned(),
            "call3()",
        ),
        (
            "a.ts",
            format!("{}{ts_class}call3();\n\nconst k5 = 5;\n", catch("1")),
            format!("{}{ts_class}call3();\n\nconst k5 = 5;\n", catch("101")),
            "call3();\n\ncall201();\n\nconst k5 = 5;\n".to_owned(),
            "call3()",
        ),
    ];
    for (path, base, new, other, next) in &cases {
        for (ours, theirs) in [(new, other), (other, new)] {
            let merged = merge_files(
                Path::new(path),
                base,
                ours,
                theirs,
                &MergeOptions::default(),
            );
            // A conflict is safe; a clean merge must keep the order.
            if let MergeOutcome::Clean(text) = merged.unwrap() {
                let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("no {s} in\n{text}"));
                assert!(at("y101()") < at(next), "{text}");
            }
        }
    }
}

/// Only the body of a `try` tells which statement it is.
#[test]
fn a_kept_try_block_keeps_its_place() {
    let base = "class C0 {\n}\n\ntry {\n  t3();\n} catch (e) {\n  h3();\n}\n";
    let code = "try {\n  t3();\n} catch (e) {\n  h3();\n}\n";
    let theirs = format!("y100(100);\n\n{base}");
    let want = format!("y100(100);\n\n{code}");
    assert_both_ways("a.ts", base, code, &theirs, &want);
}
