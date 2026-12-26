//! One key added by both sides to a Java `Map.of(...)` or
//! `Map.ofEntries(...)` (bead yonk-hp5sc), which throws on a repeat.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram).
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeOutcome)) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, [base, ours, theirs]) in [
            ("as is", [base, ours, theirs]),
            ("swapped", [base, theirs, ours]),
        ] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got = merge_files(Path::new("A.java"), base, ours, theirs, &opts)
                .expect("merge never errors");
            check(&format!("{order}, {diff:?}"), got);
        }
    }
}

fn assert_clean(name: &str, texts: [&str; 3], want: &str) {
    each_way(texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{name} ({how})"),
        MergeOutcome::Conflict { merged, .. } => panic!("{name} ({how}) conflicts:\n{merged}"),
    });
}

fn assert_conflict(name: &str, texts: [&str; 3], holds: &[&str]) {
    each_way(texts, |how, got| match got {
        MergeOutcome::Clean(text) => panic!("{name} ({how}) merges clean:\n{text}"),
        MergeOutcome::Conflict { merged, conflicts } => {
            assert!(conflicts > 0, "{name} ({how})");
            for part in holds {
                assert!(merged.contains(part), "{name} ({how}): no {part}\n{merged}");
            }
        }
    });
}

/// How a map is written.
#[derive(Clone, Copy, Debug)]
enum Form {
    Entry,
    MapEntry,
    Of,
}

const FORMS: [Form; 3] = [Form::Entry, Form::MapEntry, Form::Of];

impl Form {
    fn pair(self, key: &str, value: u32) -> String {
        match self {
            Form::Entry => format!("entry({key}, {value})"),
            Form::MapEntry => format!("Map.entry({key}, {value})"),
            Form::Of => format!("{key}, {value}"),
        }
    }

    /// A map of `pairs`, one per line.
    fn map(self, pairs: &[String]) -> String {
        let name = match self {
            Form::Of => "of",
            _ => "ofEntries",
        };
        format!("Map.{name}(\n      {})", pairs.join(",\n      "))
    }

    /// `"b"` to `"e"`, with `first` after the opening and `last` after `"d"`.
    fn filled(self, first: &[String], last: &[String]) -> String {
        let of = |key: &str, value| self.pair(&format!("\"{key}\""), value);
        let mut pairs = first.to_vec();
        pairs.extend([of("b", 2), of("c", 3), of("d", 4)]);
        pairs.extend_from_slice(last);
        pairs.push(of("e", 5));
        self.map(&pairs)
    }
}

/// Base, ours (`one` first) and theirs (`two` after `"d"`), each put in place
/// of the `$` in `shell`.
fn sides(shell: &str, form: Form, one: &str, two: &str) -> [String; 3] {
    let none: &[String] = &[];
    [
        form.filled(none, none),
        form.filled(&[one.to_owned()], none),
        form.filled(none, &[two.to_owned()]),
    ]
    .map(|map| shell.replace('$', &map))
}

fn refs(texts: &[String; 3]) -> [&str; 3] {
    texts.each_ref().map(String::as_str)
}

const FIELD: &str = "class A {\n  static final Map<String, Integer> M = $;\n}\n";
const METHOD: &str = "class A {\n  Object f() {\n    return $;\n  }\n}\n";

/// Where a map can stand.
const SHELLS: &[(&str, &str)] = &[
    ("static field", FIELD),
    (
        "field between members",
        "public class A {\n  int a = 1;\n\n  private static final Map<String, Integer> M = $;\n\n  int z() {\n    return 2;\n  }\n}\n",
    ),
    ("method", METHOD),
    (
        "constructor",
        "class A {\n  Object m;\n\n  A() {\n    m = $;\n  }\n\n  int z() {\n    return 2;\n  }\n}\n",
    ),
    (
        "static initializer",
        "class A {\n  static Object m;\n\n  static {\n    m = $;\n  }\n\n  int z() {\n    return 2;\n  }\n}\n",
    ),
    (
        "nested class",
        "class A {\n  static class B {\n    static final Object M = $;\n  }\n}\n",
    ),
    (
        "nested class without modifiers",
        "class A {\n  class B {\n    final Object m = $;\n  }\n}\n",
    ),
    ("interface", "interface A {\n  Object M = $;\n}\n"),
    (
        "enum",
        "enum A {\n  RED,\n  BLUE;\n\n  static final Object M = $;\n}\n",
    ),
    (
        "record",
        "record A(int x) {\n  static final Object M = $;\n}\n",
    ),
    (
        "value of a map",
        "class A {\n  static final Object M = Map.of(\"m\", $);\n}\n",
    ),
];

#[test]
fn one_key_with_two_values_conflicts() {
    for form in FORMS {
        let (one, two) = (form.pair("\"n\"", 1), form.pair("\"n\"", 9));
        for (name, shell) in SHELLS {
            for imports in ["", "import java.util.Map;\n\n", "import java.util.*;\n\n"] {
                let texts = sides(&format!("{imports}{shell}"), form, &one, &two);
                let name = format!("{name}, {form:?}, {imports:?}");
                assert_conflict(&name, refs(&texts), &[&one, &two]);
            }
            // Written in full, whatever is imported.
            let texts = sides(&format!("import b.Map;\n\n{shell}"), form, &one, &two)
                .map(|t| t.replace("Map.", "java.util.Map."));
            assert_conflict(&format!("{name}, {form:?}, in full"), refs(&texts), &[]);
        }
    }
}

#[test]
fn only_constant_keys_count() {
    for form in FORMS {
        for key in ["\"n\"", "1", "-1", "'n'", "Color.RED", "RED"] {
            let (one, two) = (form.pair(key, 1), form.pair(key, 9));
            let texts = sides(FIELD, form, &one, &two);
            assert_conflict(&format!("{key}, {form:?}"), refs(&texts), &[&one, &two]);
        }
        for (one, two) in [("n", "n"), ("f()", "f()"), ("\"1\"", "1"), ("1", "1L")] {
            assert_both(FIELD, form, one, two);
        }
    }
}

/// `one` and `two` merge clean, and both are kept.
fn assert_both(shell: &str, form: Form, one: &str, two: &str) {
    let (first, last) = (form.pair(one, 1), form.pair(two, 9));
    let texts = sides(shell, form, &first, &last);
    let want = shell.replace('$', &form.filled(&[first], &[last]));
    assert_clean(&format!("{one}, {two}, {form:?}"), refs(&texts), &want);
}

#[test]
fn another_map_class_is_left_alone() {
    for form in FORMS {
        for imports in [
            "import io.vavr.collection.Map;",
            "import io.vavr.collection.Map;\nimport java.util.*;",
            "import io.vavr.collection.*;",
        ] {
            for (_, shell) in SHELLS {
                assert_both(&format!("{imports}\n\n{shell}"), form, "\"n\"", "\"n\"");
            }
        }
    }
}

#[test]
fn different_keys_merge_clean() {
    for form in FORMS {
        for (_, shell) in SHELLS {
            assert_both(shell, form, "\"n\"", "\"p\"");
        }
    }
}

#[test]
fn one_line_from_both_sides_is_never_there_twice() {
    for form in FORMS {
        let n = form.pair("\"n\"", 1);
        for (name, shell) in SHELLS {
            let texts = sides(shell, form, &n, &n);
            let [base, _, last] = refs(&texts);
            each_way(refs(&texts), |how, got| {
                if let MergeOutcome::Clean(text) = got {
                    assert_eq!(text.matches(&n).count(), 1, "{name} ({how}):\n{text}");
                }
            });
            // At one place, next to another edit.
            let edited = last.replace("\"b\", 2", "\"b\", 7");
            assert_clean(name, [base, last, &edited], &edited);
        }
    }
}

#[test]
fn a_repeat_of_an_input_does_not_conflict() {
    for form in FORMS {
        let (one, two) = (form.pair("\"n\"", 1), form.pair("\"n\"", 9));
        for (name, shell) in SHELLS {
            let none = shell.replace('$', &form.filled(&[], &[]));
            let twice = shell.replace('$', &form.filled(&[one.clone(), two.clone()], &[]));
            let edit = |text: &str| text.replace("\"e\", 5", "\"e\", 7");
            assert_clean(name, [&twice, &twice, &edit(&twice)], &edit(&twice));
            assert_clean(name, [&none, &twice, &edit(&none)], &edit(&twice));
            // Both sides edit a map that has the repeat already.
            let other = |text: &str| text.replace("\"b\", 2", "\"b\", 8");
            assert_clean(
                name,
                [&twice, &other(&twice), &edit(&twice)],
                &other(&edit(&twice)),
            );
        }
    }
}
