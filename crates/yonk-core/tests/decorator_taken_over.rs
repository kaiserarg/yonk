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

/// `marked` holds `<*>` between a decorator and its definition: each side
/// puts its own text there, once as ours and once as theirs.
fn both_add(path: &str, marked: &str, one: &str, two: &str) -> [MergeOutcome; 2] {
    let [base, one, two] = ["", one, two].map(|text| marked.replace("<*>", text));
    [
        merge(path, &base, &one, &two),
        merge(path, &base, &two, &one),
    ]
}

/// Both sides add a definition right under the same decorator line: it was
/// written over both, and the definition that had it had none. (Ticket
/// bug-yonk-merge-decorator-line-written-twice.)
#[test]
fn a_decorator_both_sides_additions_took_over_conflicts() {
    // (what, path, marked text, one side's addition, the other's, the line)
    let cases = [
        (
            "Python class",
            "a.py",
            "@dataclass\n<*>class A:\n    x: int\n",
            "def one():\n    return 1\n\n\n",
            "def two():\n    return 2\n\n\n",
            "@dataclass",
        ),
        (
            "Python method",
            "a.py",
            "class A:\n    x = 1\n\n    @property\n<*>    def size(self):\n        return self.n\n",
            "    def one(self):\n        return 1\n\n",
            "    def two(self):\n        return 2\n\n",
            "@property",
        ),
        (
            "TypeScript method",
            "a.ts",
            "class A {\n  @log\n<*>  size() {\n    return 0;\n  }\n}\n",
            "  one() {\n    return 1;\n  }\n\n",
            "  two() {\n    return 2;\n  }\n\n",
            "@log",
        ),
        (
            "TypeScript class, a decorator over several lines",
            "a.ts",
            "import { C } from 'c';\n\n@C({\n  selector: 'x',\n})\n<*>class Size {\n  b = 0;\n}\n",
            "class One {\n  a = 1;\n}\n\n",
            "class Two {\n  c = 2;\n}\n\n",
            "selector: 'x',",
        ),
        (
            "Java",
            "BoxTest.java",
            "class BoxTest {\n    @Test\n<*>    void size() {\n        new Box().size();\n    }\n}\n",
            "    void one() {\n        new Box().one();\n    }\n\n",
            "    void two() {\n        new Box().two();\n    }\n\n",
            "@Test",
        ),
        (
            "Rust struct",
            "a.rs",
            "use a::B;\n\n#[derive(Debug)]\n<*>struct Size {\n    n: usize,\n}\n",
            "struct One {\n    a: B,\n}\n\n",
            "struct Two {\n    b: B,\n}\n\n",
            "#[derive(Debug)]",
        ),
        (
            "Rust function",
            "a.rs",
            "mod tests {\n    use super::*;\n\n    #[test]\n<*>    fn size() {\n        assert_eq!(0, zero());\n    }\n}\n",
            "    fn one() {\n        assert_eq!(1, a());\n    }\n\n",
            "    fn two() {\n        assert_eq!(2, b());\n    }\n\n",
            "#[test]",
        ),
        (
            "C#",
            "A.cs",
            "class A {\n    [Fact]\n<*>    public void Size() {\n        Zero();\n    }\n}\n",
            "    public void One() {\n        A();\n    }\n\n",
            "    public void Two() {\n        B();\n    }\n\n",
            "[Fact]",
        ),
        (
            "one side adds two definitions, the second in both",
            "a.py",
            "import x\n\n\n@one\n<*>def size():\n    return 0\n",
            "def added():\n    return 1\n\n\ndef both():\n    return 2\n\n\n",
            "def both():\n    return 2\n\n\n",
            "@one",
        ),
        (
            "two kinds of definition",
            "a.py",
            "import x\n\n\n@one\n<*>def size():\n    return 0\n",
            "class Added:\n    def go(self):\n        return 1\n\n\n",
            "def added():\n    return 2\n\n\n",
            "@one",
        ),
    ];
    for (what, path, marked, one, two, line) in cases {
        for merged in both_add(path, marked, one, two) {
            let MergeOutcome::Conflict { merged, .. } = merged else {
                panic!("{what}: clean\n{merged:?}");
            };
            assert_eq!(merged.matches(line).count(), 1, "{what}\n{merged}");
        }
    }
}

#[test]
fn the_same_definition_added_under_a_decorator_by_both_sides_stays_clean() {
    let marked = "import x\n\n\n@one\n<*>def size():\n    return 0\n";
    let added = "def added():\n    return 1\n\n\n";
    for merged in both_add("a.py", marked, added, added) {
        assert_eq!(merged, MergeOutcome::Clean(marked.replace("<*>", added)));
    }
}

#[test]
fn definitions_both_sides_add_above_a_decorator_still_merge() {
    // Each addition has a decorator of its own, equal to the one below it.
    let size = "@one\ndef size():\n    return 0\n";
    let base = format!("import x\n\n\n{size}");
    let new = |name: &str| format!("@one\ndef {name}():\n    return 1\n\n\n");
    let side = |name: &str| base.replace(size, &format!("{}{size}", new(name)));
    let want = base.replace(size, &format!("{}{}{size}", new("a"), new("b")));
    assert_eq!(
        merge("a.py", &base, &side("a"), &side("b")),
        MergeOutcome::Clean(want)
    );
}

/// Both sides delete a definition but not its decorator, which then stands
/// over another definition on each side: it was written over both. (Ticket
/// bug-yonk-merge-a-decorator-of-a-function.)
#[test]
fn a_decorator_of_a_deleted_definition_taken_over_twice_conflicts() {
    let py = "@one\n<*>@two\ndef g(): return 5\n";
    let f = "def f(): return 1\n\n\n";
    let a = "def a():\n    x = 7\n    return x\n\n\n";
    let ts = "class A {\n  @log\n<*>  size() {\n    return 0;\n  }\n}\n";
    let java = "class BoxTest {\n    @Test\n<*>    void size() {\n        new Box().size();\n    }\n}\n";
    // (what, path, marked text, the deleted definition, one side's text in
    // its place, the other's, the line, how often base has it)
    let cases = [
        ("one side only deletes", "a.py", py, f, a, "", "@one", 1),
        (
            "both replace it",
            "a.py",
            py,
            f,
            a,
            "class B:\n    y = 1\n\n\n",
            "@one",
            1,
        ),
        (
            "the next definition has the same decorator",
            "a.py",
            "@one\n<*>@one\ndef g(): return 5\n",
            f,
            a,
            "",
            "@one",
            2,
        ),
        (
            "Python method",
            "a.py",
            "class A:\n    x = 1\n\n    @property\n<*>    def size(self):\n        return self.n\n",
            "    def old(self):\n        return 1\n\n",
            "    def new(self):\n        y = [k for k in self.all]\n        return y\n\n",
            "",
            "@property",
            1,
        ),
        (
            "TypeScript",
            "a.ts",
            ts,
            "  old() {\n    return 1;\n  }\n\n",
            "  fresh(a: string) {\n    for (const c of a) this.add(c);\n  }\n\n",
            "",
            "@log",
            1,
        ),
        (
            "Java",
            "BoxTest.java",
            java,
            "    void old() {\n        one();\n    }\n\n",
            "    void fresh() {\n        for (int i = 0; i < 9; i++) add(i);\n    }\n\n",
            "",
            "@Test",
            1,
        ),
    ];
    for (what, path, marked, old, one, two, line, times) in cases {
        let [base, one, two] = [old, one, two].map(|text| marked.replace("<*>", text));
        for (o, t) in [(&one, &two), (&two, &one)] {
            let MergeOutcome::Conflict { merged, .. } = merge(path, &base, o, t) else {
                panic!("{what}: clean");
            };
            assert_eq!(merged.matches(line).count(), times, "{what}\n{merged}");
        }
    }
}

#[test]
fn a_decorator_of_a_deleted_definition_taken_over_once_stays_clean() {
    let g = "@two\ndef g(): return 5\n";
    let new = "def a():\n    x = 7\n    return x\n\n\n";
    let base = format!("import x\n\n\n@one\ndef f(): return 1\n\n\n{g}");
    let replaced = format!("import x\n\n\n@one\n{new}{g}");
    let only_line = format!("import x\n\n\n@one\n{g}");
    let below = format!("import x\n\n\n{g}\n\n@one\n{}\n", new.trim_end());
    // (what, ours, theirs, merged)
    let cases = [
        ("the same definition", &replaced, &replaced, &replaced),
        ("both only delete it", &only_line, &only_line, &only_line),
        ("one side leaves it alone", &replaced, &base, &replaced),
        (
            "a new one with its own decorator, elsewhere",
            &below,
            &format!("import x\n\n\n{g}"),
            &below,
        ),
    ];
    for (what, ours, theirs, want) in cases {
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            assert_eq!(
                merge("a.py", &base, o, t),
                MergeOutcome::Clean(want.clone()),
                "{what}"
            );
        }
    }
}
