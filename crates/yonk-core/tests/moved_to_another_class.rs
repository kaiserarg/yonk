//! One side moves a member to another class and the other side edits it, or
//! something around it. The merge gives the same answer whichever side is
//! "ours": the member is where it was moved to, with the edit.
use yonk_core::{merge::merge_files_report, MergeOptions, MergeOutcome};

/// `Ok` with the clean text, `Err` with the conflicted one.
fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> Result<String, String> {
    let r =
        merge_files_report(path.as_ref(), base, ours, theirs, &MergeOptions::default()).unwrap();
    match r.outcome {
        MergeOutcome::Clean(text) => Ok(text),
        MergeOutcome::Conflict { merged, .. } => Err(merged),
    }
}

/// `text` with `from`, which it must hold exactly once, replaced by `to`.
fn sub(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from:?} in:\n{text}");
    text.replacen(from, to, 1)
}

/// Class `A` with `f` and `g`, class `B` with `h`; then the same file after `f`
/// moved to the start of `B`, and after it moved to its end.
struct Lang {
    path: &'static str,
    base: &'static str,
    first: &'static str,
    last: &'static str,
}

const LANGS: [Lang; 5] = [
    Lang {
        path: "A.java",
        base: "class A {\n    int f() {\n        return 1;\n    }\n\n    int g() {\n        return 2;\n    }\n}\n\nclass B {\n    int h() {\n        return 3;\n    }\n}\n",
        first: "class A {\n    int g() {\n        return 2;\n    }\n}\n\nclass B {\n    int f() {\n        return 1;\n    }\n\n    int h() {\n        return 3;\n    }\n}\n",
        last: "class A {\n    int g() {\n        return 2;\n    }\n}\n\nclass B {\n    int h() {\n        return 3;\n    }\n\n    int f() {\n        return 1;\n    }\n}\n",
    },
    Lang {
        path: "A.cs",
        base: "class A\n{\n    int f()\n    {\n        return 1;\n    }\n\n    int g()\n    {\n        return 2;\n    }\n}\n\nclass B\n{\n    int h()\n    {\n        return 3;\n    }\n}\n",
        first: "class A\n{\n    int g()\n    {\n        return 2;\n    }\n}\n\nclass B\n{\n    int f()\n    {\n        return 1;\n    }\n\n    int h()\n    {\n        return 3;\n    }\n}\n",
        last: "class A\n{\n    int g()\n    {\n        return 2;\n    }\n}\n\nclass B\n{\n    int h()\n    {\n        return 3;\n    }\n\n    int f()\n    {\n        return 1;\n    }\n}\n",
    },
    Lang {
        path: "a.ts",
        base: "class A {\n  f() {\n    return 1;\n  }\n\n  g() {\n    return 2;\n  }\n}\n\nclass B {\n  h() {\n    return 3;\n  }\n}\n",
        first: "class A {\n  g() {\n    return 2;\n  }\n}\n\nclass B {\n  f() {\n    return 1;\n  }\n\n  h() {\n    return 3;\n  }\n}\n",
        last: "class A {\n  g() {\n    return 2;\n  }\n}\n\nclass B {\n  h() {\n    return 3;\n  }\n\n  f() {\n    return 1;\n  }\n}\n",
    },
    Lang {
        path: "a.py",
        base: "class A:\n    def f(self):\n        return 1\n\n    def g(self):\n        return 2\n\n\nclass B:\n    def h(self):\n        return 3\n",
        first: "class A:\n    def g(self):\n        return 2\n\n\nclass B:\n    def f(self):\n        return 1\n\n    def h(self):\n        return 3\n",
        last: "class A:\n    def g(self):\n        return 2\n\n\nclass B:\n    def h(self):\n        return 3\n\n    def f(self):\n        return 1\n",
    },
    Lang {
        path: "a.rs",
        base: "impl A {\n    fn f(&self) -> u8 {\n        1\n    }\n\n    fn g(&self) -> u8 {\n        2\n    }\n}\n\nimpl B {\n    fn h(&self) -> u8 {\n        3\n    }\n}\n",
        first: "impl A {\n    fn g(&self) -> u8 {\n        2\n    }\n}\n\nimpl B {\n    fn f(&self) -> u8 {\n        1\n    }\n\n    fn h(&self) -> u8 {\n        3\n    }\n}\n",
        last: "impl A {\n    fn g(&self) -> u8 {\n        2\n    }\n}\n\nimpl B {\n    fn h(&self) -> u8 {\n        3\n    }\n\n    fn f(&self) -> u8 {\n        1\n    }\n}\n",
    },
];

/// Both side orders of a move against `other` give `want`.
#[track_caller]
fn both_ways(path: &str, base: &str, moved: &str, other: &str, want: &str) {
    for (order, ours, theirs) in [("ours", moved, other), ("theirs", other, moved)] {
        let got = merge(path, base, ours, theirs);
        assert_eq!(got.as_deref(), Ok(want), "{path}, moved by {order}");
    }
}

#[test]
fn an_edit_follows_a_member_to_its_new_class_from_either_side() {
    for l in &LANGS {
        let edit = |text: &str| {
            let (from, to) = if l.path == "a.rs" {
                ("        1\n", "        10\n")
            } else {
                ("return 1", "return 10")
            };
            sub(text, from, to)
        };
        for moved in [l.first, l.last] {
            both_ways(l.path, l.base, moved, &edit(l.base), &edit(moved));
        }
    }
}

#[test]
fn a_member_moves_to_a_class_that_the_other_side_renamed() {
    let java = &LANGS[0];
    let rename = |text: &str| sub(text, "class B ", "class Better ");
    for moved in [java.first, java.last] {
        both_ways(
            java.path,
            java.base,
            moved,
            &rename(java.base),
            &rename(moved),
        );
    }
}

/// The members of a nested class go with it.
#[test]
fn a_nested_class_moves_with_its_members() {
    let inner = "    static class Inner {\n        int f() {\n            return one(1);\n        }\n\n        int k() {\n            return two(2);\n        }\n    }\n";
    let g = "    int g() {\n        return 2;\n    }\n";
    let h = "    int h() {\n        return 3;\n    }\n";
    let base = format!("class A {{\n{inner}\n{g}}}\n\nclass B {{\n{h}}}\n");
    let moved = format!("class A {{\n{g}}}\n\nclass B {{\n{h}\n{inner}}}\n");
    let edit = |text: &str| sub(text, "one(1)", "one(10)");
    both_ways("A.java", &base, &moved, &edit(&base), &edit(&moved));
}

/// Two different edits to the moved member still conflict, and so does the
/// move of a member that the other side deleted.
#[test]
fn a_real_conflict_stays_one_from_either_side() {
    for l in LANGS.iter().filter(|l| l.path != "a.rs") {
        let gone = l.first.replace("return 1", "return 0");
        let edited = sub(l.base, "return 1", "return 10");
        // Base without `f`: what `first` is without it in `B`.
        let cut = {
            let g = l.base.find("g(").unwrap();
            let start = l.base[..g].rfind("\n\n").unwrap() + 2;
            let head = l.base.find("f(").unwrap();
            let head = l.base[..head].rfind('\n').unwrap() + 1;
            format!("{}{}", &l.base[..head], &l.base[start..])
        };
        for (a, b) in [(gone.as_str(), edited.as_str()), (l.first, cut.as_str())] {
            for (ours, theirs) in [(a, b), (b, a)] {
                let got = merge(l.path, l.base, ours, theirs);
                assert!(got.is_err(), "{}: clean\n{}", l.path, got.unwrap());
            }
        }
    }
}
