//! Both sides rename one function or method, each to another name, and rewrite
//! its body. Each rewrite scores below the rename threshold, so the merge read
//! a delete on both sides plus two additions and kept both rewrites, cleanly.
//! Git conflicts, and so must Yonk.
//!
//! The same when each side drops another part of the body.

use std::path::Path;

use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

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

/// `file` with NAME, X and Y filled in for base, ours and theirs.
fn versions(file: &str, names: [&str; 3]) -> [String; 3] {
    let values = [("1", "5"), ("2", "6"), ("3", "7")];
    std::array::from_fn(|i| {
        file.replace("NAME", names[i])
            .replace("X", values[i].0)
            .replace("Y", values[i].1)
    })
}

/// Merges both ways round; each must conflict once around both names and leave
/// the neighbours alone.
fn conflicts(path: &str, [base, ours, theirs]: &[String; 3], names: [&str; 3]) {
    for (o, t) in [(ours, theirs), (theirs, ours)] {
        let MergeOutcome::Conflict { merged, .. } = merge(path, base, o, t) else {
            panic!("{path}: a clean merge kept both renames");
        };
        for name in &names[1..] {
            assert_eq!(merged.matches(name).count(), 1, "{path}:\n{merged}");
        }
        let (before, _) = merged.split_once("<<<<<<<").unwrap();
        let (_, after) = merged.rsplit_once(">>>>>>>").unwrap();
        assert!(before.contains("first"), "{path}:\n{merged}");
        assert!(after.contains("last"), "{path}:\n{merged}");
    }
}

const TS: &str = "export class ListTests {
  first() {
    check(0);
  }

  NAME() {
    const merged = merge(range(0, 9));
    expectCount(merged.items, X);
    expectRange(merged.range, Y);
  }

  last() {
    done(0);
  }
}
";

const NAMES: [&str; 3] = ["rangePreserved", "rangeApplied", "rangeDematerialized"];

#[test]
fn both_sides_rename_and_rewrite_one_method() {
    let java = "class ListTests {
    void first() {
        check(0);
    }

    void NAME() {
        List merged = merge(range(0, 9));
        expectCount(merged.items, X);
        expectRange(merged.range, Y);
    }

    void last() {
        done(0);
    }
}
";
    let python = "class ListTests:
    def first(self):
        check(0)

    def NAME(self):
        merged = merge(range(0, 9))
        expect_count(merged.items, X)
        expect_range(merged.range, Y)

    def last(self):
        done(0)
";
    let go = "package list

func first() {
	check(0)
}

func NAME() {
	merged := merge(span(0, 9))
	expectCount(merged.items, X)
	expectRange(merged.span, Y)
}

func last() {
	done(0)
}
";
    let suite = "describe('list', () => {
  it('first', () => {
    check(0);
  });

  it('NAME', () => {
    const merged = merge(range(0, 9));
    expectCount(merged.items, X);
    expectRange(merged.range, Y);
  });

  it('last', () => {
    done(0);
  });
});
";
    for (path, file) in [
        ("a.ts", TS),
        ("A.java", java),
        ("a.py", python),
        ("a.go", go),
        ("a.test.ts", suite),
    ] {
        conflicts(path, &versions(file, NAMES), NAMES);
    }
}

/// The shape of dotnet/roslyn c40ba18afebd: one side's rewrite is several
/// times as long as the method was.
#[test]
fn a_rewrite_that_adds_a_lot_is_still_the_renamed_method() {
    let mut files = versions(TS, NAMES);
    let more: String = (10..30)
        .map(|n| format!("    expectItem(merged.at({n}), {n});\n"))
        .collect();
    files[1] = files[1].replace("    expectRange(", &format!("{more}    expectRange("));
    conflicts("a.ts", &files, NAMES);
}

/// The class can be renamed too.
#[test]
fn both_rename_a_method_of_a_class_one_side_renamed() {
    let mut files = versions(TS, NAMES);
    files[1] = files[1].replace("ListTests", "MergedListTests");
    conflicts("a.ts", &files, NAMES);
}

/// Two methods that share nothing with the one both sides deleted are
/// additions.
#[test]
fn additions_beside_a_method_both_sides_deleted_stay_clean() {
    let method = &TS[TS.find("  NAME").unwrap()..TS.find("  last").unwrap()];
    let [base, ours, _] = versions(TS, NAMES);
    let without = TS.replace(method, "");
    let unrelated = |name: &str| format!("  {name}() {{\n    return this.{name}Cache;\n  }}\n\n");
    let beside = |name: &str| without.replace("  last", &format!("{}  last", unrelated(name)));
    for (o, t) in [
        (beside("open"), beside("close")),
        // At two ends of the class.
        (
            without.replace("  first", &format!("{}  first", unrelated("open"))),
            beside("close"),
        ),
    ] {
        let MergeOutcome::Clean(merged) = merge("a.ts", &base, &o, &t) else {
            panic!("unrelated additions conflict");
        };
        assert!(merged.contains("openCache") && merged.contains("closeCache"));
        assert!(!merged.contains(NAMES[0]));
    }
    // One side renames, the other keeps the method and adds one.
    let t = base.replace("  last", &format!("{}  last", unrelated("close")));
    let MergeOutcome::Clean(merged) = merge("a.ts", &base, &ours.replace('6', "5"), &t) else {
        panic!("a rename beside an addition conflicts");
    };
    assert!(merged.contains(NAMES[1]) && !merged.contains(NAMES[0]));
}

/// Two functions that share with the one both sides deleted only what every
/// function of the file has, its header and `return x;`, are additions, also
/// in a file that has no other function to compare with.
#[test]
fn additions_that_share_only_boilerplate_with_a_deleted_function_stay_clean() {
    let function = |name: &str, tokens: &[u32]| {
        let body: String = tokens
            .iter()
            .map(|n| format!("  const v{n} = {n};\n"))
            .collect();
        format!("function {name}(x: number): number {{\n{body}  return x;\n}}\n")
    };
    let before = function("f0", &[1, 2]);
    let after = format!(
        "{}\n{}",
        function("f2", &[5, 6, 7]),
        function("f3", &[8, 9])
    );
    for (before, after) in [(before.as_str(), after.as_str()), ("", "")] {
        let file = |middle: String| {
            format!("// generated\n\n{before}\n{middle}\n{after}")
                .trim_end()
                .to_owned()
                + "\n"
        };
        let base = file(function("f1", &[3, 4]));
        let ours = file(function("a0", &[11]));
        let theirs = file(function("b1", &[14, 15]));
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let MergeOutcome::Clean(merged) = merge("a.ts", &base, o, t) else {
                panic!("unrelated additions conflict");
            };
            for kept in ["function a0(", "v11 =", "function b1(", "v14 =", "v15 ="] {
                assert_eq!(merged.matches(kept).count(), 1, "{merged}");
            }
            assert!(!merged.contains("f1("), "{merged}");
        }
    }
}

/// Each side renames the function and drops another part of its body.
const DROPPED: [(&str, [&str; 3]); 3] = [
    (
        "a.py",
        [
            "def total(items):\n    s = 0\n    for i in items:\n        s += i\n    n = len(items)\n    print(s, n)\n    return s\n",
            "def totalTheirs(items):\n    s = 0\n    n = len(items)\n    return s\n",
            "def grand(items):\n    s = 0\n    for i in items:\n        s += i\n",
        ],
    ),
    (
        "a.ts",
        [
            "function total(items) {\n  let s = 0;\n  s += items[0];\n  s += items[1];\n  const n = items.length;\n  print(s, n);\n  return s;\n}\n",
            "function totalTheirs(items) {\n  let s = 0;\n  const n = items.length;\n  return s;\n}\n",
            "function grand(items) {\n  let s = 0;\n  s += items[0];\n  s += items[1];\n}\n",
        ],
    ),
    (
        "a.go",
        [
            "func total(items []int) int {\n\ts := 0\n\ts += items[0]\n\ts += items[1]\n\tn := len(items)\n\tprint(s, n)\n\treturn s\n}\n",
            "func totalTheirs(items []int) int {\n\ts := 0\n\tn := len(items)\n\treturn s\n}\n",
            "func grand(items []int) int {\n\ts := 0\n\ts += items[0]\n\ts += items[1]\n}\n",
        ],
    ),
];

/// `middle` between two functions, `first` and `last`.
fn between(path: &str, middle: &str) -> String {
    match path.rsplit_once('.').unwrap().1 {
        "py" => {
            format!("def first():\n    return 1\n\n\n{middle}\n\ndef last():\n    return 2\n")
        }
        "ts" => format!(
            "function first() {{\n  return 1;\n}}\n\n{middle}\nfunction last() {{\n  return 2;\n}}\n"
        ),
        _ => format!(
            "package a\n\nfunc first() int {{\n\treturn 1\n}}\n\n{middle}\nfunc last() int {{\n\treturn 2\n}}\n"
        ),
    }
}

#[test]
fn both_sides_rename_one_function_and_drop_part_of_it() {
    for (path, texts) in DROPPED {
        let files = texts.map(|text| between(path, text));
        conflicts(path, &files, ["total", "totalTheirs", "grand"]);
    }
}

/// The renamed functions also stand in different places.
#[test]
fn both_sides_rename_and_move_one_function() {
    for (path, [was, ours, theirs]) in DROPPED {
        let base = between(path, was);
        let ours = format!("{}\n\n{ours}", between(path, ""));
        let theirs = between(path, theirs);
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            assert!(
                matches!(merge(path, &base, o, t), MergeOutcome::Conflict { .. }),
                "{path}: a clean merge kept both renames"
            );
        }
    }
}

/// Both sides replace it by the very same function: one function, also when
/// one side adds a second one like it.
#[test]
fn both_sides_rename_one_function_the_same_way() {
    for (path, [was, same, other]) in DROPPED {
        let base = between(path, was);
        let ours = between(path, same);
        let more = between(path, &format!("{same}\n\n{other}"));
        for (o, t, others) in [(&ours, &ours, 0), (&ours, &more, 1), (&more, &ours, 1)] {
            let MergeOutcome::Clean(merged) = merge(path, &base, o, t) else {
                panic!("{path}: the same function on both sides conflicts");
            };
            assert_eq!(merged.matches("totalTheirs").count(), 1, "{merged}");
            assert_eq!(merged.matches("grand").count(), others, "{merged}");
        }
    }
}

/// One side keeps most of the function, the other only a few lines of it.
#[test]
fn both_sides_rename_one_function_and_one_cuts_it_down() {
    let was = "def total(items):\n    s = 0\n    for i in items:\n        s += i\n    n = len(items)\n    print(s, n)\n    return s\n";
    let most = was
        .replace("total", "totalTheirs")
        .replace("    print(s, n)\n", "");
    let cut = "def grand(items):\n    n = len(items)\n";
    let files = [was, &most, cut].map(|text| between("a.py", text));
    conflicts("a.py", &files, ["total", "totalTheirs", "grand"]);
}
