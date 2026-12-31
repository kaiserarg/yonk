//! Both sides rename one function or method, each to another name, and rewrite
//! its body. Each rewrite scores below the rename threshold, so the merge read
//! a delete on both sides plus two additions and kept both rewrites, cleanly.
//! Git conflicts, and so must Yonk.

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
