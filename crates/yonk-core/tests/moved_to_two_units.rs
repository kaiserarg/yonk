//! Both sides add a definition in the middle of one function, so the lines
//! below it belong to another definition on each side. Taking both writes
//! those lines twice, and brings back what one side deleted of them.

use std::path::Path;

use yonk_core::line::{merge_lines, Labels};
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .unwrap()
}

const COUNTER: &str = "def make_counter(start):
    count = start

    def step():
        nonlocal count
        count -= 1
        return count

    return step
";

/// `COUNTER` with a new function `name` above `step`, which it takes over.
fn cut(name: &str) -> String {
    COUNTER.replace(
        "\n    def step",
        &format!("\ndef {name}():\n    return \"{name}\"\n\n    def step"),
    )
}

/// The merge of `ours` and `theirs`, and that of the two swapped, conflicts
/// and holds `def step` once.
fn conflicts_with_one_step(ours: &str, theirs: &str) {
    for (o, t) in [(ours, theirs), (theirs, ours)] {
        match merge("counter.py", COUNTER, o, t) {
            MergeOutcome::Conflict { merged, .. } => {
                assert_eq!(merged.matches("def step").count(), 1, "{merged}");
            }
            MergeOutcome::Clean(text) => panic!("clean:\n{text}"),
        }
    }
}

#[test]
fn a_def_added_by_both_sides_above_lines_that_one_side_deletes_conflicts() {
    let theirs = cut("theirs").replace("        count -= 1\n        return count\n", "");
    conflicts_with_one_step(&cut("ours"), &theirs);
}

#[test]
fn a_def_added_by_both_sides_above_lines_that_both_keep_conflicts() {
    conflicts_with_one_step(&cut("ours"), &cut("theirs"));
}

/// One line below the new functions is enough.
#[test]
fn a_def_added_by_both_sides_above_the_last_line_conflicts() {
    let base = "def total(items):\n    log(items)\n    return sum(items)\n";
    let version = |name: &str| {
        base.replace(
            "    return",
            &format!("def {name}():\n    return \"{name}\"\n\n    return"),
        )
    };
    let merged = merge("t.py", base, &version("ours"), &version("theirs"));
    let MergeOutcome::Conflict { merged, .. } = merged else {
        panic!("clean: {merged:?}");
    };
    assert_eq!(merged.matches("sum(items)").count(), 1, "{merged}");
}

/// The one line below the new functions is deleted by one side.
#[test]
fn a_def_added_by_both_sides_above_a_line_that_one_side_deletes_conflicts() {
    let base = "def total(items):\n    log(items)\n    audit(items)\n";
    let new = |name: &str| format!("def {name}():\n    return \"{name}\"\n");
    let ours = base.replace("    audit", &format!("{}\n    audit", new("ours")));
    let theirs = base.replace("    audit(items)\n", &new("theirs"));
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let merged = merge("t.py", base, o, t);
        assert!(
            matches!(merged, MergeOutcome::Conflict { .. }),
            "{merged:?}"
        );
    }
}

/// A field of a class is a unit: neither side has it as a field any more.
#[test]
fn a_def_added_by_both_sides_between_the_fields_of_a_class_conflicts() {
    let base = "class Order:\n    id: str\n    note: str\n    currency: str\n";
    let new = |name: &str| format!("def {name}():\n    return \"{name}\"\n\n");
    let ours = base.replace(
        "    currency",
        &format!("{}    currency", new("added_ours")),
    );
    let theirs = base.replace("    note: str\n", &new("added_theirs"));
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        match merge("order.py", base, o, t) {
            MergeOutcome::Conflict { merged, .. } => {
                assert_eq!(merged.matches("currency").count(), 1, "{merged}");
            }
            MergeOutcome::Clean(text) => panic!("clean:\n{text}"),
        }
    }
}

/// One side makes the last fields a class of their own, the other puts a `def`
/// above one of them and deletes the last.
#[test]
fn fields_that_go_to_a_class_and_below_a_def_conflict() {
    let base = "class Order:\n    id: str\n    note: str\n    currency: str\n    total: int\n";
    let ours = "class Order:\n    note: str\nclass Price:\n    currency: str\n    total: int\n";
    let theirs = base
        .replace("    currency", "def parse():\n    currency")
        .replace("    total: int\n", "");
    for (o, t) in [(ours, theirs.as_str()), (theirs.as_str(), ours)] {
        match merge("order.py", base, o, t) {
            MergeOutcome::Conflict { merged, .. } => {
                assert_eq!(merged.matches("currency").count(), 1, "{merged}");
            }
            MergeOutcome::Clean(text) => panic!("clean:\n{text}"),
        }
    }
}

/// Far apart, git puts each line where it belongs: its clean result stands.
#[test]
fn defs_that_split_one_function_in_two_places_merge_as_git_does() {
    let lines: Vec<String> = (0..12).map(|i| format!("    use(item_{i})\n")).collect();
    let version = |ours: bool, theirs: bool| {
        let mut text = "def run():\n".to_owned();
        for (i, line) in lines.iter().enumerate() {
            if ours && i == 3 {
                text += "\n\ndef second():\n";
            }
            if theirs && i == 9 {
                text += "\n\ndef third():\n";
            }
            text += line;
        }
        text
    };
    let (base, ours, theirs) = (
        version(false, false),
        version(true, false),
        version(false, true),
    );
    let git = merge_lines(&base, &ours, &theirs, &Labels::default());
    assert!(git.is_clean());
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        assert_eq!(
            merge("run.py", &base, o, t),
            MergeOutcome::Clean(version(true, true))
        );
    }
}

/// Both sides cut the same common lines, and each adds a function that has
/// them too: nothing moved.
#[test]
fn new_functions_with_lines_that_every_function_has_stay_clean() {
    let check = "\tif err != nil {\n\t\treturn err\n\t}\n";
    let func = |name: &str, check: &str| {
        format!("func {name}() error {{\n\terr := {name}Step()\n{check}\treturn nil\n}}\n")
    };
    let file = |first: &str, a: &str, b: &str, c: &str| {
        format!(
            "package p\n\n{first}\n{a}{}\n{b}{}\n{c}",
            func("Mid", check),
            func("End", check)
        )
    };
    let (kept, cut) = (func("Run", check), func("Run", ""));
    let ours = format!("{}\n", func("Ours", check));
    let theirs = format!("{}\n", func("Theirs", check));
    let base = file(&kept, "", "", "");
    let merged = merge(
        "p.go",
        &base,
        &file(&cut, &ours, "", ""),
        &file(&cut, "", &theirs, ""),
    );
    assert_eq!(merged, MergeOutcome::Clean(file(&cut, &ours, &theirs, "")));
}

/// A value that one function had and another one has now, by chance, is no
/// moved line: each function keeps its own conflict.
#[test]
fn a_value_that_another_function_had_leaves_each_function_its_conflict() {
    let func = |name: &str, x: &str| format!("function {name}(a: number) {{\n{x}}}\n");
    let file = |f0: &str, f1: &str, f2: &str| {
        let (f1, f2) = (func("f1", &format!("{f1}  const rest = 0;\n")), func("f2", f2));
        format!("const SEP0 = 0;\n\n{f0}const SEP1 = 0;\n\n{f1}\nconst SEP2 = 0;\n\n{f2}")
    };
    let f0 = |x: &str| format!("{}\n", func("f0", x));
    let base = file(&f0("  const x = 1;\n"), "  const x = 2;\n", "  const x = 100;\n");
    let ours = file("", "", "  const x = 2;\n");
    let theirs = file(&f0("  const x = 100;\n"), "  const x = 1;\n", "  const x = 1;\n");
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let MergeOutcome::Conflict { merged, conflicts } = merge("a.ts", &base, o, t) else {
            panic!("clean");
        };
        assert_eq!(conflicts, 3, "{merged}");
        // The separators are outside the conflicts, so they are there once.
        for sep in ["SEP0", "SEP1", "SEP2"] {
            assert_eq!(merged.matches(sep).count(), 1, "{merged}");
        }
    }
}

/// The same, with the value now in another function on each side.
#[test]
fn a_value_that_two_functions_got_leaves_each_function_its_conflict() {
    let func = |name: &str, x: &str| format!("function {name}(a: number) {{\n{x}}}\n\n");
    let f0 = |x: &str| func("f0", &format!("  const x = {x};\n"));
    let f1 = |x: &str| func("f1", &format!("  const x = {x};\n"));
    let file = |f0: &str, f1: &str, x: &str| {
        let f2 = func("f2", &format!("{x}  const rest = 0;\n"));
        format!("const SEP0 = 0;\n\n{f0}const SEP1 = 0;\n\n{f1}const SEP2 = 0;\n\n{f2}")
    };
    let base = file(&f0("10"), &f1("1"), "  const x = 100;\n");
    let ours = file(&f0("100"), "", "");
    let theirs = file("", &f1("100"), "  const x = 1;\n");
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let MergeOutcome::Conflict { merged, conflicts } = merge("a.ts", &base, o, t) else {
            panic!("clean");
        };
        assert_eq!(conflicts, 3, "{merged}");
        for sep in ["SEP0", "SEP1", "SEP2"] {
            assert_eq!(merged.matches(sep).count(), 1, "{merged}");
        }
    }
}

/// A conflict elsewhere in the file doesn't hide the line that is there twice.
#[test]
fn one_line_below_two_new_defs_is_there_once_beside_another_conflict() {
    let version = |name: &str, limit: &str| {
        let new = match name {
            "" => String::new(),
            name => format!("def {name}():\n    return \"{name}\"\n\n"),
        };
        format!(
            "def limit():\n    return {limit}\n\n\ndef total(items):\n    log(items)\n{new}    return sum(items)\n"
        )
    };
    let base = version("", "1");
    let (ours, theirs) = (version("ours", "2"), version("theirs", "3"));
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let MergeOutcome::Conflict { merged, .. } = merge("t.py", &base, o, t) else {
            panic!("clean");
        };
        assert_eq!(merged.matches("sum(items)").count(), 1, "{merged}");
    }
}
