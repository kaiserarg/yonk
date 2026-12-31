//! One side deletes a decorator, annotation or attribute; the other adds a
//! definition right under it, so that the decorator is now the new
//! definition's. Taking both brought the deleted line back, clean, on a
//! definition its author never saw next to it. Git conflicts, and so must
//! Yonk. (Ticket bug-yonk-merge-a-decorator-annotation-or.)

use std::path::Path;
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

/// `marked` holds `<+...+>` around what one side adds and `<-...->` around
/// what the other deletes: (base, adder, deleter).
fn versions(marked: &str) -> [String; 3] {
    let cut = |add: bool, delete: bool| {
        let mut out = String::new();
        let mut rest = marked;
        while let Some(i) = rest.find("<+").into_iter().chain(rest.find("<-")).min() {
            let plus = rest[i..].starts_with("<+");
            let end = i + rest[i..].find(if plus { "+>" } else { "->" }).unwrap();
            out.push_str(&rest[..i]);
            if if plus { add } else { !delete } {
                out.push_str(&rest[i + 2..end]);
            }
            rest = &rest[end + 2..];
        }
        out + rest
    };
    [cut(false, false), cut(true, false), cut(false, true)]
}

/// Both ways round: the adder as ours, then as theirs.
fn both_ways(path: &str, marked: &str) -> [MergeOutcome; 2] {
    let [base, adder, deleter] = versions(marked);
    [
        merge(path, &base, &adder, &deleter),
        merge(path, &base, &deleter, &adder),
    ]
}

#[test]
fn a_deleted_decorator_that_an_added_definition_took_over_conflicts() {
    // (what, path, marked text, the deleted line)
    let cases = [
        (
            "Java",
            "BoxTest.java",
            "class BoxTest {\n<-    @Test\n-><+    String added() {\n        return \"a\";\n    }\n\n+>    void size() {\n        new Box().size();\n    }\n}\n",
            "@Test",
        ),
        (
            "Java, no blank line",
            "BoxTest.java",
            "class BoxTest {\n<-    @Test\n-><+    String added() {\n        return \"a\";\n    }\n+>    void size() {\n        new Box().size();\n    }\n}\n",
            "@Test",
        ),
        (
            "Python method",
            "a.py",
            "class A:\n    x = 1\n\n<-    @property\n-><+    def added(self):\n        return 2\n\n+>    def size(self):\n        return self.n\n",
            "@property",
        ),
        (
            "Python function",
            "a.py",
            "import x\n\n\n<-@cached\n-><+def added():\n    return 2\n\n\n+>def size():\n    return 1\n",
            "@cached",
        ),
        (
            "Rust attribute",
            "a.rs",
            "mod tests {\n    use super::*;\n\n<-    #[test]\n-><+    fn added() -> u8 {\n        2\n    }\n\n+>    fn size() {\n        assert_eq!(1, one());\n    }\n}\n",
            "#[test]",
        ),
        (
            "Rust struct",
            "a.rs",
            "use a::B;\n\n<-#[derive(Debug)]\n-><+struct Added {\n    a: B,\n}\n\n+>struct Size {\n    n: usize,\n}\n",
            "#[derive(Debug)]",
        ),
        (
            "TypeScript",
            "a.ts",
            "class A {\n<-  @log\n-><+  added() {\n    return 2;\n  }\n\n+>  size() {\n    return 1;\n  }\n}\n",
            "@log",
        ),
        (
            "C#",
            "A.cs",
            "class A {\n<-    [Fact]\n-><+    public void Added() {\n        Two();\n    }\n\n+>    public void Size() {\n        One();\n    }\n}\n",
            "[Fact]",
        ),
        (
            "a decorator over several lines",
            "a.ts",
            "import { C } from 'c';\n\n<-@C({\n  selector: 'x',\n})\n-><+class Added {\n  a = 1;\n}\n\n+>class Size {\n  b = 2;\n}\n",
            "selector: 'x',",
        ),
        (
            "the second decorator stays",
            "a.py",
            "import x\n\n\n<-@one\n-><+def added():\n    return 2\n\n\n+>@two\ndef size():\n    return 1\n",
            "@one",
        ),
        (
            "two added definitions",
            "a.py",
            "import x\n\n\n<-@one\n-><+def added():\n    return 2\n\n\ndef more():\n    return 3\n\n\n+>def size():\n    return 1\n",
            "@one",
        ),
        (
            "an added class with a method",
            "a.py",
            "import x\n\n\n<-@one\n-><+class Added:\n    def go(self):\n        return 2\n\n\n+>class Size:\n    def run(self):\n        return 1\n",
            "@one",
        ),
        (
            "a comment under the decorator",
            "a.py",
            "import x\n\n\n<-@one\n-><+def added():\n    return 2\n\n\n+># Why.\ndef size():\n    return 1\n",
            "@one",
        ),
    ];
    for (what, path, marked, line) in cases {
        for (merged, adder) in both_ways(path, marked).into_iter().zip(["ours", "theirs"]) {
            let MergeOutcome::Conflict { merged, .. } = merged else {
                panic!("{what}, {adder} adds: clean\n{merged:?}");
            };
            // The line is inside the markers: nobody gets it unasked.
            let before = merged.split("<<<<<<<").next().unwrap();
            let after = merged.split(">>>>>>>").last().unwrap();
            assert!(
                !before.contains(line) && !after.contains(line),
                "{what}, {adder} adds: outside the conflict\n{merged}"
            );
        }
    }
}

#[test]
fn a_conflict_elsewhere_does_not_hide_it() {
    let [base, adder, deleter] = versions(
        "import x\n\n\n<-@one\n-><+def added():\n    return 2\n\n\n+>def size():\n    return 1\n\n\ndef far():\n    return 10\n",
    );
    let adder = adder.replace("10", "11");
    let deleter = deleter.replace("10", "12");
    for (o, t) in [(&adder, &deleter), (&deleter, &adder)] {
        match merge("a.py", &base, o, t) {
            MergeOutcome::Conflict { conflicts, merged } => {
                assert_eq!(conflicts, 2, "{merged}");
                assert!(!merged.split("<<<<<<<").next().unwrap().contains("@one"));
            }
            clean => panic!("{clean:?}"),
        }
    }
}

#[test]
fn definitions_with_their_own_decorator_still_merge() {
    let size = "def size():\n    return 1\n";
    let base = format!("import x\n\n\n@one\n{size}\n\ndef last():\n    return 9\n");
    let without = base.replace("@one\n", "");
    let new = "@one\ndef added():\n    return 2\n\n\n";
    // (what, ours, theirs, merged)
    let cases = [
        (
            "ours' new function has its own, size keeps its",
            base.replace("@one\n", &format!("{new}@one\n")),
            without.clone(),
            without.replace(size, &format!("{new}{size}")),
        ),
        (
            "both deleted it, ours added one with it elsewhere",
            without.replace("def last", &format!("{new}def last")),
            without.clone(),
            without.replace("def last", &format!("{new}def last")),
        ),
    ];
    for (what, ours, theirs, want) in cases {
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            assert_eq!(
                merge("a.py", &base, o, t),
                MergeOutcome::Clean(want.clone()),
                "{what}"
            );
        }
    }
}
