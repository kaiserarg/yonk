//! A definition both sides added, which the line fallback would hold twice,
//! is a conflict; names that repeat on purpose stay clean (bead yonk-cw5k9).

use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files(Path::new(path), base, ours, theirs, &MergeOptions::default()).expect("merge")
}

/// Git's line merge is clean and yonk's is not, in both side orders.
fn refused(why: &str, path: &str, [base, x, y]: [&str; 3]) {
    for (ours, theirs) in [(x, y), (y, x)] {
        let lines = merge_lines(base, ours, theirs, &Labels::default());
        assert!(lines.is_clean(), "{why}: the case needs a clean line merge");
        let r = merge(path, base, ours, theirs);
        assert!(matches!(r, MergeOutcome::Conflict { .. }), "{why}: {r:?}");
    }
}

/// Clean in both side orders, with `texts` in the result.
fn stays(why: &str, path: &str, [base, x, y]: [&str; 3], texts: &[&str]) {
    for (ours, theirs) in [(x, y), (y, x)] {
        let r = merge(path, base, ours, theirs);
        let MergeOutcome::Clean(merged) = &r else {
            panic!("{why}: {r:?}");
        };
        for text in texts {
            assert!(merged.contains(text), "{why}: {merged}");
        }
    }
}

// Dropping one of the two `first`s moves `#n` keys, so the line merge decides.
const BASE: &str = "\
class Client:
    def first(self):
        return 1

    def first(self):
        return 2

    def second(self):
        return 3

    def third(self):
        return 4
";

fn without_a_first(text: &str) -> String {
    text.replacen("    def first(self):\n        return 2\n\n", "", 1)
}

/// `BASE` with `added` before the method `before`.
fn with(before: &str, added: &str) -> String {
    let at = format!("    def {before}(self):");
    BASE.replacen(&at, &format!("{added}\n{at}"), 1)
}

#[test]
fn a_method_both_added_at_two_places() {
    let x = without_a_first(&with("second", "    def read_back(self):\n        return 'x'\n"));
    let y = with("third", "    def read_back(self):\n        return 'y'\n");
    refused("python method", "a.py", [BASE, &x, &y]);
}

#[test]
fn a_property_both_added() {
    let add = |v: &str| format!("    @property\n    def size(self):\n        return {v}\n");
    let x = without_a_first(&with("second", &add("1")));
    let y = with("third", &add("2"));
    refused("python property", "a.py", [BASE, &x, &y]);
}

#[test]
fn overloads_of_one_name_stay() {
    let add = |t: &str| {
        format!("    @typing.overload\n    def get(self, a: {t}) -> {t}: ...\n")
    };
    let x = without_a_first(&with("second", &add("int")));
    let y = with("third", &add("str"));
    stays("overload", "a.py", [BASE, &x, &y], &["a: int", "a: str"]);
}

#[test]
fn a_setter_beside_the_other_sides_property_stays() {
    let x = without_a_first(&with(
        "second",
        "    @property\n    def size(self):\n        return self._size\n",
    ));
    let y = with(
        "third",
        "    @size.setter\n    def size(self, v):\n        self._size = v\n",
    );
    stays("setter", "a.py", [BASE, &x, &y], &["@property", "@size.setter"]);
}

#[test]
fn register_implementations_named_underscore_stay() {
    let add = |t: &str| {
        format!("    @show.register\n    def _(self, a: {t}):\n        return a\n")
    };
    let x = without_a_first(&with("second", &add("int")));
    let y = with("third", &add("str"));
    stays("register", "a.py", [BASE, &x, &y], &["a: int", "a: str"]);
}

#[test]
fn one_side_adding_a_repeat_stays() {
    let x = with("second", "    def read_back(self):\n        return 'x'\n");
    let x = x.replacen(
        "    def third",
        "    def read_back(self):\n        return 'z'\n\n    def third",
        1,
    );
    let x = without_a_first(&x);
    let y = BASE.replace("return 4", "return 40");
    stays("one side", "a.py", [BASE, &x, &y], &["'x'", "'z'", "return 40"]);
}

#[test]
fn typescript_method_both_added() {
    let base = "\
class C {
  first() {
    return 1;
  }

  first() {
    return 2;
  }

  second() {
    return 3;
  }

  third() {
    return 4;
  }
}
";
    let add = |before: &str, text: &str| {
        let at = format!("  {before}() {{");
        base.replacen(&at, &format!("{text}\n{at}"), 1)
    };
    let drop = |text: String| text.replacen("  first() {\n    return 2;\n  }\n\n", "", 1);
    let x = drop(add("second", "  read() {\n    return 'x';\n  }\n"));
    let y = add("third", "  read() {\n    return 'y';\n  }\n");
    refused("ts method", "a.ts", [base, &x, &y]);
    let x = drop(add("second", "  get(a: number): number;\n"));
    let y = add("third", "  get(a: string): string;\n");
    stays("ts signatures", "a.ts", [base, &x, &y], &["number", "string"]);
}

#[test]
fn a_class_and_a_function_both_added() {
    let base = "\
def first():
    return 1


def first():
    return 2


def second():
    return 3


def third():
    return 4
";
    let add = |before: &str, text: &str| {
        let at = format!("def {before}():");
        base.replacen(&at, &format!("{text}\n\n{at}"), 1)
    };
    let drop = |text: String| text.replacen("def first():\n    return 2\n\n\n", "", 1);
    for (why, x, y) in [
        (
            "class",
            "class Waited:\n    pass\n",
            "class Waited:\n    ok = True\n",
        ),
        (
            "function",
            "def wait():\n    return 'x'\n",
            "def wait():\n    return 'y'\n",
        ),
    ] {
        let (x, y) = (drop(add("second", x)), add("third", y));
        refused(why, "a.py", [base, &x, &y]);
    }
}
