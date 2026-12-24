//! One side deletes a method, the other adds a call to it on `self` or
//! `this` in the same class: git's line merge is clean and the call reaches
//! nothing (bead yonk-6xidi).
use std::path::Path;
use yonk_core::checks::{check, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{merge_files, Language, MergeOptions, MergeOutcome};

/// One language's file: a class `K` with methods `n`, `m` and `r`.
struct Lang {
    path: &'static str,
    base: &'static str,
    /// The method one side deletes, as `base` has it.
    n: &'static str,
    /// The end of `r`; the other side adds its method after it.
    end: &'static str,
}

const PY: Lang = Lang {
    path: "x.py",
    base: "class K:\n    def n(self):\n        return 1\n\n    def m(self):\n        a = 2\n        b = 3\n        return a + b\n\n    def r(self):\n        return 4\n\n\nLAST = 1\n",
    n: "    def n(self):\n        return 1\n\n",
    end: "        return 4\n",
};

const TS: Lang = Lang {
    path: "x.ts",
    base: "class K {\n  k() {\n    return 1;\n  }\n\n  m() {\n    const a = 2;\n    const b = 3;\n    return a + b;\n  }\n\n  r() {\n    return 4;\n  }\n}\n\nconst last = 1;\n",
    n: "  k() {\n    return 1;\n  }\n\n",
    end: "    return 4;\n  }\n",
};

const JS: Lang = Lang { path: "x.js", ..TS };

const RS: Lang = Lang {
    path: "x.rs",
    base: "struct K;\n\nimpl K {\n    fn k(&self) -> u8 {\n        1\n    }\n\n    fn m(&self) -> u8 {\n        let a = 2;\n        let b = 3;\n        a + b\n    }\n\n    fn r(&self) -> u8 {\n        4\n    }\n}\n\nconst LAST: u8 = 1;\n",
    n: "    fn k(&self) -> u8 {\n        1\n    }\n\n",
    end: "        4\n    }\n",
};

const JAVA: Lang = Lang {
    path: "x.java",
    base: "class K {\n    int k() {\n        return 1;\n    }\n\n    int m() {\n        int a = 2;\n        int b = 3;\n        return a + b;\n    }\n\n    int r() {\n        return 4;\n    }\n}\n\nclass Last {}\n",
    n: "    int k() {\n        return 1;\n    }\n\n",
    end: "        return 4;\n    }\n",
};

/// [`JAVA`] with `r` in a class `In` nested in `K`; the other side adds its
/// method to `In`.
const JAVA_IN: Lang = Lang {
    base: "class K {\n    int k() {\n        return 1;\n    }\n\n    int m() {\n        int a = 2;\n        int b = 3;\n        return a + b;\n    }\n\n    class In {\n        int r() {\n            return 4;\n        }\n    }\n}\n\nclass Last {}\n",
    end: "            return 4;\n        }\n",
    ..JAVA
};

struct Case {
    what: &'static str,
    lang: Lang,
    /// Replacements that make this case's base from `lang.base`.
    base: &'static [(&'static str, &'static str)],
    /// Replacements the removing side makes besides dropping `n`.
    removed: &'static [(&'static str, &'static str)],
    /// The method the other side adds after `r`.
    added: &'static str,
}

fn case(what: &'static str, lang: Lang, added: &'static str) -> Case {
    Case {
        what,
        lang,
        base: &[],
        removed: &[],
        added,
    }
}

/// `case` with a changed base.
fn with(
    what: &'static str,
    lang: Lang,
    base: &'static [(&'static str, &'static str)],
    added: &'static str,
) -> Case {
    Case {
        base,
        ..case(what, lang, added)
    }
}

fn edit(text: &str, edits: &[(&str, &str)], what: &str) -> String {
    edits.iter().fold(text.to_string(), |text, (from, to)| {
        assert_eq!(text.matches(from).count(), 1, "{what}: {from:?} in\n{text}");
        text.replace(from, to)
    })
}

impl Case {
    /// The base, the removing side and the adding side.
    fn versions(&self) -> [String; 3] {
        let Case { what, lang, .. } = self;
        let base = edit(lang.base, self.base, what);
        let removed = edit(&edit(&base, &[(lang.n, "")], what), self.removed, what);
        let after = format!("{}\n{}", lang.end, self.added);
        let added = edit(&base, &[(lang.end, &after)], what);
        [base, removed, added]
    }
}

/// Merge in both side orders. Git's merge must be clean; the merge must
/// conflict and show the deleted method, or equal git's text.
fn judge(case: &Case, conflicts: bool) {
    judge_versions(case, case.versions(), conflicts);
}

/// [`judge`] on the base, the removing side and the adding side given.
fn judge_versions(case: &Case, [base, removed, added]: [String; 3], conflicts: bool) {
    let Case { what, lang, .. } = case;
    for (ours, theirs) in [(&removed, &added), (&added, &removed)] {
        let git = merge_lines(&base, ours, theirs, &Labels::default());
        assert_eq!(git.conflicts, 0, "{what}: git conflicts:\n{}", git.text);
        let path = Path::new(lang.path);
        match merge_files(path, &base, ours, theirs, &MergeOptions::default()).unwrap() {
            MergeOutcome::Clean(text) => {
                assert!(!conflicts, "{what}: merged clean:\n{text}");
                assert_eq!(text, git.text, "{what}");
            }
            MergeOutcome::Conflict { merged, .. } => {
                assert!(conflicts, "{what}: conflicts:\n{merged}");
                assert!(merged.contains(lang.n.trim_end()), "{what}:\n{merged}");
                assert!(merged.contains(case.added), "{what}:\n{merged}");
            }
        }
    }
}

const PY_P: &str = "    def p(self):\n        return self.n()\n";
const TS_P: &str = "  p() {\n    return this.k();\n  }\n";
const RS_P: &str = "    fn p(&self) -> u8 {\n        self.k()\n    }\n";
const JAVA_P: &str = "    int p() {\n        return k();\n    }\n";

#[test]
fn a_new_call_to_a_deleted_method_conflicts() {
    for case in [
        case("python", PY, PY_P),
        case("typescript", TS, TS_P),
        case("javascript", JS, TS_P),
        case("rust", RS, RS_P),
        case("java", JAVA, JAVA_P),
    ] {
        judge(&case, true);
    }
}

#[test]
fn other_uses_on_the_own_receiver_conflict() {
    for case in [
        case(
            "py: cls",
            PY,
            "    @classmethod\n    def p(cls):\n        return cls.n(1)\n",
        ),
        case(
            "py: a parameter of that name",
            PY,
            "    def p(self, n):\n        return self.n() + n\n",
        ),
        case(
            "py: an f-string in a nested function",
            PY,
            "    def p(self):\n        def q(x):\n            return f\"{self.n()}\"\n        return q\n",
        ),
        with(
            "py: object is no base",
            PY,
            &[("class K:", "class K(object):")],
            PY_P,
        ),
        case(
            "ts: an arrow function",
            TS,
            "  p(xs) {\n    return xs.map((x) => this.k(x));\n  }\n",
        ),
        with(
            "ts: implements is no base",
            TS,
            &[("class K {", "class K implements I {")],
            TS_P,
        ),
        case(
            "rs: Self",
            RS,
            "    fn p(&self) -> u8 {\n        Self::k(self)\n    }\n",
        ),
        case(
            "rs: a path",
            RS,
            "    fn p(xs: &[K]) -> Vec<u8> {\n        xs.iter().map(Self::k).collect()\n    }\n",
        ),
        case(
            "rs: a macro's argument",
            RS,
            "    fn p(&self) {\n        println!(\"{}\", self.k());\n    }\n",
        ),
        with(
            "rs: a generic type",
            RS,
            &[("struct K;", "struct K<T>(T);"), ("impl K {", "impl<T> K<T> {")],
            RS_P,
        ),
        with(
            "rs: an unrelated derive",
            RS,
            &[("struct K;", "#[derive(Debug, Clone)]\nstruct K;")],
            RS_P,
        ),
        case(
            "java: this",
            JAVA,
            "    int p() {\n        return this.k();\n    }\n",
        ),
        case(
            "java: a method reference",
            JAVA,
            "    void p() {\n        run(this::k);\n    }\n",
        ),
    ] {
        judge(&case, true);
    }
}

/// The removing side renamed the method where it stood.
#[test]
fn a_new_call_to_a_renamed_method_conflicts() {
    const BODY: &str = "        total = 0\n        for x in self.items:\n            total += x.price\n        return total\n";
    let file = |name: &str, added: &str| {
        format!("class K:\n    def {name}(self):\n{BODY}\n    def m(self):\n        a = 2\n        return a\n\n    def r(self):\n        return 4\n{added}")
    };
    let (base, renamed) = (file("n", ""), file("total", ""));
    let added = file("n", &format!("\n{PY_P}"));
    for (ours, theirs) in [(&renamed, &added), (&added, &renamed)] {
        let git = merge_lines(&base, ours, theirs, &Labels::default());
        assert_eq!(git.conflicts, 0, "{}", git.text);
        let options = MergeOptions::default();
        let out = merge_files(Path::new("x.py"), &base, ours, theirs, &options).unwrap();
        assert!(out.conflicts() > 0, "{}", out.text());
        assert!(out.text().contains("def n(self)"), "{}", out.text());
        assert!(out.text().contains("def total(self)"), "{}", out.text());
    }
}

#[test]
fn a_class_that_may_inherit_the_method_stays_clean() {
    for case in [
        with("py", PY, &[("class K:", "class K(B):")], PY_P),
        with("ts", TS, &[("class K {", "class K extends B {")], TS_P),
        with("js", JS, &[("class K {", "class K extends B {")], TS_P),
        with(
            "rs",
            RS,
            &[("struct K;\n", "struct K;\n\nimpl Tr for K {}\n")],
            RS_P,
        ),
        with(
            "rs: a blanket impl",
            RS,
            &[("struct K;\n", "struct K;\n\nimpl<T> Tr for T {}\n")],
            RS_P,
        ),
        with(
            "java",
            JAVA,
            &[("class K {", "class K extends B {")],
            JAVA_P,
        ),
        with(
            "java: implements",
            JAVA,
            &[("class K {", "class K implements B {")],
            JAVA_P,
        ),
    ] {
        judge(&case, false);
    }
}

/// The other class's method doesn't answer `self.n()`: the check of Python's
/// attributes sees that `K` lost it.
#[test]
fn another_python_class_with_the_method_conflicts() {
    let case = with(
        "py",
        PY,
        &[(
            "LAST = 1\n",
            "class L:\n    def n(self, x):\n        return x\n",
        )],
        PY_P,
    );
    judge(&case, true);
}

#[test]
fn another_class_with_the_method_stays_clean() {
    for case in [
        with(
            "ts",
            TS,
            &[(
                "const last = 1;\n",
                "class L {\n  k(x) {\n    return x;\n  }\n}\n",
            )],
            TS_P,
        ),
        with(
            "rs",
            RS,
            &[(
                "const LAST: u8 = 1;\n",
                "struct L;\n\nimpl L {\n    fn k(x: u8) -> u8 {\n        x\n    }\n}\n",
            )],
            RS_P,
        ),
        with(
            "java",
            JAVA,
            &[(
                "class Last {}\n",
                "class Last {\n    int k(int x) {\n        return x;\n    }\n}\n",
            )],
            JAVA_P,
        ),
    ] {
        judge(&case, false);
    }
}

#[test]
fn a_call_on_another_receiver_stays_clean() {
    for case in [
        case(
            "py",
            PY,
            "    def p(self, other):\n        return other.n()\n",
        ),
        case(
            "py: a member's member",
            PY,
            "    def p(self):\n        return self.a.n() + myself.n()\n",
        ),
        case("ts", TS, "  p(other) {\n    return other.k();\n  }\n"),
        case(
            "ts: a function's own this",
            TS,
            "  p() {\n    return function () {\n      return this.k();\n    };\n  }\n",
        ),
        case(
            "ts: an object's method",
            TS,
            "  p() {\n    return { q() { return this.k(); } };\n  }\n",
        ),
        case(
            "rs",
            RS,
            "    fn p(&self, other: &J) -> u8 {\n        other.k()\n    }\n",
        ),
        case(
            "rs: in a macro",
            RS,
            "    fn p(&self) {\n        println!(\"{}\", self.a.k());\n    }\n",
        ),
        case(
            "java",
            JAVA,
            "    int p(J other) {\n        return other.k();\n    }\n",
        ),
        case(
            "java: an anonymous class",
            JAVA,
            "    J p() {\n        return new J() {\n            int q() { return k(); }\n        };\n    }\n",
        ),
    ] {
        judge(&case, false);
    }
}

const JAVA_IN_P: &str = "        int p() {\n            return k();\n        }\n";

/// A bare call reaches the methods of the classes around its own (bead
/// yonk-tcw0s).
#[test]
fn a_bare_java_call_from_a_nested_class_conflicts() {
    for case in [
        case("in a nested class", JAVA_IN, JAVA_IN_P),
        with(
            "in a static nested class",
            JAVA_IN,
            &[("    class In {", "    static class In {")],
            JAVA_IN_P,
        ),
        case(
            "in a lambda",
            JAVA_IN,
            "        F p() {\n            return () -> k();\n        }\n",
        ),
        case(
            "in a new nested class",
            JAVA,
            "    class In {\n        int p() {\n            return k();\n        }\n    }\n",
        ),
        case(
            "two levels down",
            JAVA_IN,
            "        class Deep {\n            int p() {\n                return k();\n            }\n        }\n",
        ),
        case(
            "in a local class",
            JAVA,
            "    int p() {\n        class In {\n            int q() {\n                return k();\n            }\n        }\n        return new In().q();\n    }\n",
        ),
        case(
            "in a nested enum",
            JAVA,
            "    enum In {\n        A, B;\n\n        int p() {\n            return k();\n        }\n    }\n",
        ),
    ] {
        judge(&case, true);
    }
}

#[test]
fn a_nested_java_class_with_its_own_method_stays_clean() {
    for case in [
        with(
            "a nested class with a base",
            JAVA_IN,
            &[("class In {", "class In extends B {")],
            JAVA_IN_P,
        ),
        with(
            "a nested class with an interface",
            JAVA_IN,
            &[("class In {", "class In implements B {")],
            JAVA_IN_P,
        ),
        case(
            "a nested record's accessor",
            JAVA,
            "    record In(int k) {\n        int p() {\n            return k();\n        }\n    }\n",
        ),
        case(
            "a method two levels down",
            JAVA_IN,
            "        class Deep {\n            int k(int x) {\n                return x;\n            }\n\n            int p() {\n                return k(1);\n            }\n        }\n",
        ),
        case(
            "a nested enum's method",
            JAVA,
            "    enum In {\n        A, B;\n\n        int k(int x) {\n            return x;\n        }\n\n        int p() {\n            return k(1);\n        }\n    }\n",
        ),
        case(
            "this",
            JAVA_IN,
            "        int p() {\n            return this.k();\n        }\n",
        ),
        case(
            "a method reference",
            JAVA_IN,
            "        F p() {\n            return this::k;\n        }\n",
        ),
        case(
            "an anonymous class",
            JAVA_IN,
            "        J p() {\n            return new J() {\n                int q() { return k(); }\n            };\n        }\n",
        ),
        with(
            "an outer class with a base",
            JAVA_IN,
            &[("class K {", "class K extends B {")],
            JAVA_IN_P,
        ),
        with(
            "a static import",
            JAVA_IN,
            &[("class K {", "import static a.B.k;\n\nclass K {")],
            JAVA_IN_P,
        ),
        Case {
            removed: &[(
                "        return a + b;\n    }\n\n",
                "        return a + b;\n    }\n\n    int k() {\n        return 1;\n    }\n\n",
            )],
            ..case("a moved method", JAVA_IN, JAVA_IN_P)
        },
    ] {
        judge(&case, false);
    }
}

#[test]
fn a_method_moved_within_the_class_stays_clean() {
    const PY_M: &str = "        return a + b\n\n";
    const TS_M: &str = "    return a + b;\n  }\n\n";
    const RS_M: &str = "        a + b\n    }\n\n";
    const JAVA_M: &str = "        return a + b;\n    }\n\n";
    for case in [
        Case {
            removed: &[(
                PY_M,
                "        return a + b\n\n    def n(self):\n        return 1\n\n",
            )],
            ..case("py", PY, PY_P)
        },
        Case {
            removed: &[(
                TS_M,
                "    return a + b;\n  }\n\n  k() {\n    return 1;\n  }\n\n",
            )],
            ..case("ts", TS, TS_P)
        },
        Case {
            removed: &[(
                RS_M,
                "        a + b\n    }\n\n    fn k(&self) -> u8 {\n        1\n    }\n\n",
            )],
            ..case("rs", RS, RS_P)
        },
        Case {
            removed: &[(
                JAVA_M,
                "        return a + b;\n    }\n\n    int k() {\n        return 1;\n    }\n\n",
            )],
            ..case("java", JAVA, JAVA_P)
        },
    ] {
        judge(&case, false);
    }
}

#[test]
fn a_member_from_elsewhere_stays_clean() {
    for case in [
        with(
            "py: __getattr__",
            PY,
            &[(
                "class K:\n",
                "class K:\n    def __getattr__(self, name):\n        return name\n\n",
            )],
            PY_P,
        ),
        with(
            "py: an instance attribute",
            PY,
            &[(
                "class K:\n",
                "class K:\n    def __init__(self, f):\n        self.n = f\n\n",
            )],
            PY_P,
        ),
        with(
            "py: setattr",
            PY,
            &[("LAST = 1\n", "setattr(K, \"n\", len)\n")],
            PY_P,
        ),
        with(
            "py: a decorator",
            PY,
            &[("class K:", "@reg\nclass K:")],
            PY_P,
        ),
        Case {
            removed: &[("return a + b", "return a + b + self.n()")],
            ..case("py: the remover still uses it", PY, PY_P)
        },
        with(
            "ts: a parameter property",
            TS,
            &[(
                "class K {\n",
                "class K {\n  constructor(private k: () => number) {}\n\n",
            )],
            TS_P,
        ),
        with(
            "ts: a merged interface",
            TS,
            &[("const last = 1;\n", "interface K {\n  x: number;\n}\n")],
            TS_P,
        ),
        with(
            "ts: the prototype",
            TS,
            &[("const last = 1;\n", "K.prototype.k = f;\n")],
            TS_P,
        ),
        with(
            "java: a static import",
            JAVA,
            &[("class K {", "import static a.B.*;\n\nclass K {")],
            JAVA_P,
        ),
        with(
            "rs: a macro in the impl",
            RS,
            &[("impl K {\n", "impl K {\n    methods!();\n\n")],
            RS_P,
        ),
    ] {
        judge(&case, false);
    }
}

/// Names each class, record or derive has without declaring them.
#[test]
fn a_name_the_language_supplies_stays_clean() {
    let ts = Lang {
        n: "  toString() {\n    return 1;\n  }\n\n",
        ..TS
    };
    let java = Lang {
        n: "    int hashCode() {\n        return 1;\n    }\n\n",
        ..JAVA
    };
    let rs = Lang {
        n: "    fn clone(&self) -> u8 {\n        1\n    }\n\n",
        ..RS
    };
    for case in [
        with(
            "ts: toString",
            ts,
            &[("  k() {", "  toString() {")],
            "  p() {\n    return this.toString();\n  }\n",
        ),
        with(
            "java: hashCode",
            java,
            &[("int k()", "int hashCode()")],
            "    int p() {\n        return hashCode();\n    }\n",
        ),
        with(
            "java: a record's accessor",
            JAVA,
            &[("class K {", "record K(int k) {")],
            JAVA_P,
        ),
        with(
            "rs: a derived clone",
            rs,
            &[
                ("fn k(", "fn clone("),
                ("struct K;", "#[derive(Debug, Clone)]\nstruct K;"),
            ],
            "    fn p(&self) -> K {\n        self.clone()\n    }\n",
        ),
    ] {
        judge(&case, false);
    }
}

#[test]
fn a_field_a_comment_or_a_string_is_no_use() {
    for case in [
        with(
            "rs: a field",
            RS,
            &[("struct K;", "struct K { k: u8 }")],
            "    fn p(&self) -> u8 {\n        self.k\n    }\n",
        ),
        case(
            "py",
            PY,
            "    def p(self):\n        # self.n()\n        return \"self.n()\"\n",
        ),
        case(
            "ts",
            TS,
            "  p() {\n    // this.k()\n    return \"this.k()\";\n  }\n",
        ),
        case(
            "java",
            JAVA,
            "    String p() {\n        // k()\n        return \"k()\";\n    }\n",
        ),
    ] {
        judge(&case, false);
    }
}

/// The removing side imports the deleted method's name: a plain binding is
/// no member.
#[test]
fn an_import_of_the_name_is_no_member() {
    for case in [
        Case {
            removed: &[
                ("class K:\n", "from m import n\n\n\nclass K:\n"),
                ("return a + b", "return a + b + n()"),
            ],
            ..case("py", PY, PY_P)
        },
        Case {
            removed: &[
                ("class K {\n", "import { k } from './m';\n\nclass K {\n"),
                ("return a + b", "return a + b + k()"),
            ],
            ..case("ts", TS, TS_P)
        },
        Case {
            removed: &[
                ("struct K;\n", "use m::k;\n\nstruct K;\n"),
                ("        a + b\n", "        a + b + k()\n"),
            ],
            ..case("rs", RS, RS_P)
        },
        with(
            "java: a type's import",
            JAVA,
            &[("class K {", "import a.k.C;\n\nclass K {")],
            JAVA_P,
        ),
    ] {
        judge(&case, true);
    }
}

/// Members of an object or a type inside the class are not the class's own.
#[test]
fn a_nested_member_is_not_the_class_s() {
    for case in [
        with(
            "ts: an index signature in a field's type",
            TS,
            &[(
                "class K {\n",
                "class K {\n  private c: { [key: string]: number } = {};\n\n",
            )],
            TS_P,
        ),
        with(
            "ts: an object literal's method",
            TS,
            &[("const a = 2;", "const a = { k() { return 2; } };")],
            TS_P,
        ),
    ] {
        judge(&case, true);
    }
}

#[test]
fn a_type_in_another_file() {
    const NO_TYPE: (&str, &str) = ("struct K;\n\n", "");
    judge(&with("rs: k", RS, &[NO_TYPE], RS_P), true);
    // `K` may derive Clone where it is declared.
    let rs = Lang {
        n: "    fn clone(&self) -> u8 {\n        1\n    }\n\n",
        ..RS
    };
    judge(
        &with(
            "rs: clone",
            rs,
            &[NO_TYPE, ("fn k(", "fn clone(")],
            "    fn p(&self) -> K {\n        self.clone()\n    }\n",
        ),
        false,
    );
}

#[test]
fn a_member_the_class_gets_unseen_stays_clean() {
    for case in [
        with(
            "ts: the class's own index signature",
            TS,
            &[("class K {\n", "class K {\n  [key: string]: any;\n\n")],
            TS_P,
        ),
        with(
            "js: a mixin",
            JS,
            &[("const last = 1;", "applyMixins(K, [B]);")],
            TS_P,
        ),
        with(
            "java: a static import of the name",
            JAVA,
            &[("class K {", "import static a.B.k;\n\nclass K {")],
            JAVA_P,
        ),
    ] {
        judge(&case, false);
    }
}

/// The class's `k` as the private method `#k` or the private field `#x`, and
/// the edit that makes the base from [`TS`] or [`JS`].
const TO_PRIVATE: (&str, &str) = ("  k() {", "  #k() {");
const TO_FIELD: (&str, &str) = ("  k() {\n    return 1;\n  }\n", "  #x = 1;\n");
const PRIVATE_N: &str = "  #k() {\n    return 1;\n  }\n\n";
const PRIVATE_P: &str = "  p() {\n    return this.#k();\n  }\n";
const FIELD_P: &str = "  p() {\n    return this.#x;\n  }\n";
const BOTH: (&str, &str) = (
    "  k() {\n    return 1;\n  }\n",
    "  k() {\n    return 1;\n  }\n\n  #k() {\n    return 1;\n  }\n",
);

/// `lang` with `n` as the deleted member.
fn deleting(lang: Lang, n: &'static str) -> Lang {
    Lang { n, ..lang }
}

/// A JavaScript private name is declared by its class or not at all: a use
/// left without its declaration is a syntax error (bead yonk-qkl9n).
#[test]
fn a_new_use_of_a_deleted_private_member_conflicts() {
    for lang in [TS, JS] {
        let method = || deleting(Lang { ..lang }, PRIVATE_N);
        let field = || deleting(Lang { ..lang }, "  #x = 1;\n\n");
        for case in [
            with("a call", method(), &[TO_PRIVATE], PRIVATE_P),
            with("a field's read", field(), &[TO_FIELD], FIELD_P),
            with(
                "a field's write",
                field(),
                &[TO_FIELD],
                "  p() {\n    this.#x = 2;\n  }\n",
            ),
            with(
                "a base class has no part in it",
                method(),
                &[TO_PRIVATE, ("class K {", "class K extends B {")],
                PRIVATE_P,
            ),
            with(
                "another receiver",
                method(),
                &[TO_PRIVATE],
                "  p(other) {\n    return other.#k();\n  }\n",
            ),
            with(
                "a brand check",
                method(),
                &[TO_PRIVATE],
                "  p(other) {\n    return #k in other;\n  }\n",
            ),
            with(
                "a function's own this",
                method(),
                &[TO_PRIVATE],
                "  p() {\n    return function () {\n      return this.#k();\n    };\n  }\n",
            ),
            with(
                "an inner class without it",
                method(),
                &[TO_PRIVATE],
                "  p() {\n    return class {\n      q(o) { return o.#k(); }\n    };\n  }\n",
            ),
            with(
                "a static method",
                deleting(Lang { ..lang }, "  static #k() {\n    return 1;\n  }\n\n"),
                &[("  k() {", "  static #k() {")],
                "  p() {\n    return K.#k();\n  }\n",
            ),
            with(
                "a getter",
                deleting(Lang { ..lang }, "  get #k() {\n    return 1;\n  }\n\n"),
                &[("  k() {", "  get #k() {")],
                "  p() {\n    return this.#k;\n  }\n",
            ),
        ] {
            judge(&case, true);
        }
    }
}

/// The two edits touch, so git conflicts too.
#[test]
fn a_deleted_private_method_next_to_the_new_call_conflicts() {
    const BASE: &str =
        "class C {\n  keep() {\n    return 1;\n  }\n\n  #k() {\n    return 2;\n  }\n}\n";
    const K: &str = "\n  #k() {\n    return 2;\n  }\n";
    let removed = BASE.replace(K, "");
    let added = BASE.replace(
        K,
        &format!("{K}\n  added() {{\n    return this.#k();\n  }}\n"),
    );
    for path in ["x.js", "x.ts"] {
        for (ours, theirs) in [(&removed, &added), (&added, &removed)] {
            let options = MergeOptions::default();
            let out = merge_files(Path::new(path), BASE, ours, theirs, &options).unwrap();
            assert!(out.conflicts() > 0, "{path}: merged clean:\n{}", out.text());
        }
    }
}

/// `#k` and `k` are different members of one class.
fn private_and_public(lang: &Lang) -> [Case; 2] {
    [
        with(
            "deletes #k, calls k",
            deleting(Lang { ..*lang }, "  #k() {\n    return 1;\n  }\n\n"),
            &[BOTH],
            TS_P,
        ),
        with(
            "deletes k, calls #k",
            deleting(Lang { ..*lang }, "  k() {\n    return 1;\n  }\n\n"),
            &[BOTH],
            PRIVATE_P,
        ),
    ]
}

#[test]
fn a_private_name_the_class_still_has_stays_clean() {
    for lang in [TS, JS] {
        for case in private_and_public(&lang) {
            judge(&case, false);
        }
        let method = || deleting(Lang { ..lang }, PRIVATE_N);
        for case in [
            Case {
                removed: &[(
                    "    return a + b;\n  }\n\n",
                    "    return a + b;\n  }\n\n  #k() {\n    return 1;\n  }\n\n",
                )],
                ..with("moved", method(), &[TO_PRIVATE], PRIVATE_P)
            },
            with(
                "an inner class's own",
                method(),
                &[TO_PRIVATE],
                "  p() {\n    return class {\n      #k() { return 2; }\n      q() { return this.#k(); }\n    };\n  }\n",
            ),
            with(
                "a comment and a string",
                method(),
                &[TO_PRIVATE],
                "  p() {\n    // this.#k()\n    return \"this.#k()\";\n  }\n",
            ),
        ] {
            judge(&case, false);
        }
    }
}

/// Another class `L` that declares the same private name.
const L_METHOD: (&str, &str) = (
    "const last = 1;",
    "class L {\n  #k() {\n    return 9;\n  }\n}\n\nconst last = 1;",
);
const L_FIELD: (&str, &str) = (
    "const last = 1;",
    "class L {\n  #x = 9;\n}\n\nconst last = 1;",
);

/// Only the classes around a use can declare its private name, so another
/// class that does changes nothing (bead yonk-5jx1g).
#[test]
fn another_class_with_the_private_name_still_conflicts() {
    for lang in [TS, JS] {
        let method = || deleting(Lang { ..lang }, PRIVATE_N);
        let field = deleting(Lang { ..lang }, "  #x = 1;\n\n");
        for case in [
            with("L: a call", method(), &[TO_PRIVATE, L_METHOD], PRIVATE_P),
            with("L: a field's read", field, &[TO_FIELD, L_FIELD], FIELD_P),
            with(
                "L: another receiver",
                method(),
                &[TO_PRIVATE, L_METHOD],
                "  p(other) {\n    return other.#k();\n  }\n",
            ),
            with(
                "L: a brand check",
                method(),
                &[TO_PRIVATE, L_METHOD],
                "  p(other) {\n    return #k in other;\n  }\n",
            ),
            with(
                "a second K in another scope",
                method(),
                &[
                    TO_PRIVATE,
                    (
                        "const last = 1;",
                        "function f() {\n  class K {\n    #k() {\n      return 9;\n    }\n  }\n  return K;\n}\n",
                    ),
                ],
                PRIVATE_P,
            ),
        ] {
            judge(&case, true);
        }
    }
}

#[test]
fn a_private_name_a_class_around_the_use_has_stays_clean() {
    /// `L`, after `K`, with the method one side deletes.
    const L_N: &str = "  #k() {\n    return 9;\n  }\n";
    for lang in [TS, JS] {
        for case in [
            with(
                "an inner class's own, beside L",
                deleting(Lang { ..lang }, PRIVATE_N),
                &[TO_PRIVATE, L_METHOD],
                "  p() {\n    return class {\n      #k() { return 2; }\n      q() { return this.#k(); }\n    };\n  }\n",
            ),
            with(
                "only L's is deleted",
                deleting(Lang { ..lang }, L_N),
                &[TO_PRIVATE, L_METHOD],
                PRIVATE_P,
            ),
            with(
                "an outer class's",
                deleting(Lang { ..lang }, PRIVATE_N),
                &[
                    TO_PRIVATE,
                    (
                        "class K {",
                        "class O {\n  #k() {\n    return 9;\n  }\n\n  static I = class K {",
                    ),
                    ("const last = 1;", "}\n\nconst last = 1;"),
                ],
                PRIVATE_P,
            ),
        ] {
            judge(&case, false);
        }
    }
}

/// `yonk check` on the text git merged clean.
#[test]
fn check_reports_a_deleted_private_member() {
    let broken = |case: &Case, removed_by: MergeSide| {
        let [base, removed, added] = case.versions();
        let (ours, theirs) = match removed_by {
            MergeSide::Ours => (&removed, &added),
            MergeSide::Theirs => (&added, &removed),
        };
        let git = merge_lines(&base, ours, theirs, &Labels::default());
        assert_eq!(git.conflicts, 0, "{}: {}", case.what, git.text);
        let lang = Language::from_path(Path::new(case.lang.path)).unwrap();
        check(lang, &base, ours, theirs, &git.text)
            .into_iter()
            .filter(|f| f.kind == FindingKind::BrokenReference)
            .map(|f| (f.symbol, f.side))
            .collect::<Vec<_>>()
    };
    for lang in [TS, JS] {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let method = deleting(Lang { ..lang }, PRIVATE_N);
            let method = with("method", method, &[TO_PRIVATE], PRIVATE_P);
            assert_eq!(broken(&method, side), [("#k".to_string(), Some(side))]);
            let beside = deleting(Lang { ..lang }, PRIVATE_N);
            let beside = with("beside L", beside, &[TO_PRIVATE, L_METHOD], PRIVATE_P);
            assert_eq!(broken(&beside, side), [("#k".to_string(), Some(side))]);
            let field = deleting(Lang { ..lang }, "  #x = 1;\n\n");
            let field = with("field", field, &[TO_FIELD], FIELD_P);
            assert_eq!(broken(&field, side), [("#x".to_string(), Some(side))]);
            for case in private_and_public(&lang) {
                assert_eq!(broken(&case, side), [], "{}", case.what);
            }
        }
    }
}

/// Edits that make the top-level class `K` part of a larger unit.
const CONST: (&str, &str) = ("class K {", "const K = class {");
const OPEN: (&str, &str) = ("class K {", "function f() {\n  class K {");
const CLOSE: (&str, &str) = ("const last = 1;", "  return K;\n}\n\nconst last = 1;");
/// A class `L` after `K` in the same function, without `#k`.
const SIBLING: (&str, &str) = ("  return K;", "  class L {\n    z = 1;\n  }\n  return K;");
const HAS_P: &str = "  p(other) {\n    return #k in other;\n  }\n";

/// A class expression or a class in a function is part of a larger unit, so
/// deleting its `#k` deletes no unit of its own (bead yonk-n2pow).
#[test]
fn a_private_member_of_a_class_inside_a_unit_conflicts() {
    for lang in [TS, JS] {
        let method = || deleting(Lang { ..lang }, PRIVATE_N);
        let field = || deleting(Lang { ..lang }, "  #x = 1;\n\n");
        for case in [
            with("const", method(), &[TO_PRIVATE, CONST], PRIVATE_P),
            with("const: field", field(), &[TO_FIELD, CONST], FIELD_P),
            with("const: brand", method(), &[TO_PRIVATE, CONST], HAS_P),
            with("const: L", method(), &[TO_PRIVATE, CONST, L_METHOD], PRIVATE_P),
            with("function", method(), &[TO_PRIVATE, OPEN, CLOSE], PRIVATE_P),
            with("function: field", field(), &[TO_FIELD, OPEN, CLOSE], FIELD_P),
            with("function: brand", method(), &[TO_PRIVATE, OPEN, CLOSE], HAS_P),
            with(
                "function: L",
                method(),
                &[
                    TO_PRIVATE,
                    OPEN,
                    (
                        "const last = 1;",
                        "  return K;\n}\n\nclass L {\n  #k() {\n    return 9;\n  }\n}\n\nconst last = 1;",
                    ),
                ],
                PRIVATE_P,
            ),
            with(
                "a named class expression",
                method(),
                &[TO_PRIVATE, ("class K {", "const K = class J {")],
                PRIVATE_P,
            ),
            with(
                "module.exports",
                method(),
                &[TO_PRIVATE, ("class K {", "module.exports = class {")],
                PRIVATE_P,
            ),
            with(
                "a class in a method",
                method(),
                &[
                    TO_PRIVATE,
                    ("class K {", "class O {\n  make() {\n    return class {"),
                    ("const last = 1;", "  }\n}\n\nconst last = 1;"),
                ],
                PRIVATE_P,
            ),
            with(
                "a static field",
                method(),
                &[
                    TO_PRIVATE,
                    ("class K {", "class O {\n  static I = class {"),
                    ("const last = 1;", "}\n\nconst last = 1;"),
                ],
                PRIVATE_P,
            ),
            Case {
                removed: &[("    z = 1;\n", "    z = 1;\n    #k() {\n      return 1;\n    }\n")],
                ..with(
                    "moved to a sibling class",
                    method(),
                    &[TO_PRIVATE, OPEN, CLOSE, SIBLING],
                    PRIVATE_P,
                )
            },
        ] {
            judge(&case, true);
        }
    }
}

/// The same when a side also adds a unit, so the merge goes entity by
/// entity instead of taking git's result as it is.
#[test]
fn a_private_member_of_a_class_inside_a_unit_conflicts_beside_an_added_unit() {
    const EXTRA: (&str, &str) = (
        "const last = 1;",
        "const last = 1;\n\nfunction extra() {\n  return 5;\n}",
    );
    for lang in [TS, JS] {
        let method = || deleting(Lang { ..lang }, PRIVATE_N);
        for case in [
            with("const", method(), &[TO_PRIVATE, CONST], PRIVATE_P),
            with("function", method(), &[TO_PRIVATE, OPEN, CLOSE], PRIVATE_P),
        ] {
            let [base, removed, added] = case.versions();
            for (removed, added) in [
                (edit(&removed, &[EXTRA], case.what), added.clone()),
                (removed.clone(), edit(&added, &[EXTRA], case.what)),
            ] {
                for (ours, theirs) in [(&removed, &added), (&added, &removed)] {
                    let git = merge_lines(&base, ours, theirs, &Labels::default());
                    assert_eq!(git.conflicts, 0, "{}: {}", case.what, git.text);
                    let path = Path::new(case.lang.path);
                    let options = MergeOptions::default();
                    match merge_files(path, &base, ours, theirs, &options).unwrap() {
                        MergeOutcome::Clean(text) => panic!("{}: clean:\n{text}", case.what),
                        MergeOutcome::Conflict { merged, conflicts } => {
                            assert!(conflicts > 0);
                            assert!(merged.contains("#k() {"), "{}:\n{merged}", case.what);
                            assert!(merged.contains("function extra()"), "{merged}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_private_name_still_declared_inside_a_unit_stays_clean() {
    for lang in [TS, JS] {
        let method = || deleting(Lang { ..lang }, PRIVATE_N);
        for shape in [&[TO_PRIVATE, CONST][..], &[TO_PRIVATE, OPEN, CLOSE]] {
            for case in [
                Case {
                    removed: &[(
                        "    return a + b;\n  }\n",
                        "    return a + b;\n  }\n\n  #k() {\n    return 1;\n  }\n",
                    )],
                    ..with("moved within the class", method(), shape, PRIVATE_P)
                },
                with(
                    "an inner class's own",
                    method(),
                    shape,
                    "  p() {\n    return class {\n      #k() { return 2; }\n      q() { return this.#k(); }\n    };\n  }\n",
                ),
                with(
                    "a comment and a string",
                    method(),
                    shape,
                    "  p() {\n    // this.#k()\n    return \"this.#k()\";\n  }\n",
                ),
                with("no use", method(), shape, "  p() {\n    return 5;\n  }\n"),
            ] {
                judge(&case, false);
            }
        }
        let outer = with(
            "an outer class's",
            method(),
            &[
                TO_PRIVATE,
                (
                    "class K {",
                    "const O = class {\n  #k() {\n    return 9;\n  }\n\n  static I = class {",
                ),
                ("const last = 1;", "}\n\nconst last = 1;"),
            ],
            PRIVATE_P,
        );
        judge(&outer, false);
    }
}

type Edit = (&'static str, &'static str);

/// The class renamed, in Python, in Rust (two edits) and in the others.
const PY_J: &[Edit] = &[("class K:", "class J:")];
const RS_J: &[Edit] = &[("struct K;", "struct J;"), ("impl K {", "impl J {")];
const K_TO_J: Edit = ("class K {", "class J {");
const J: &[Edit] = &[K_TO_J];

/// One side renames the class and deletes the method; the other calls the
/// method in the class, with unchanged methods between (bead yonk-ww7jc).
#[test]
fn a_new_call_in_a_class_the_remover_renamed_conflicts() {
    for (removed, case) in [
        (PY_J, case("py", PY, PY_P)),
        (J, case("ts", TS, TS_P)),
        (J, case("js", JS, TS_P)),
        (RS_J, case("rs", RS, RS_P)),
        (J, case("java", JAVA, JAVA_P)),
        (
            J,
            with("ts: #k", deleting(TS, PRIVATE_N), &[TO_PRIVATE], PRIVATE_P),
        ),
        (
            J,
            with("js: #k", deleting(JS, PRIVATE_N), &[TO_PRIVATE], PRIVATE_P),
        ),
        // `A` may be matched with `J`.
        (
            &[
                ("class A {\n  z() {\n    return 7;\n  }\n}\n\n", ""),
                ("class K {", "class J {"),
            ],
            with(
                "ts: a class above deleted too",
                TS,
                &[(
                    "class K {",
                    "class A {\n  z() {\n    return 7;\n  }\n}\n\nclass K {",
                )],
                TS_P,
            ),
        ),
    ] {
        judge(&Case { removed, ..case }, true);
    }
}

/// The mirror: the side that adds the call renamed the class. The method
/// deleted is `m`: git itself conflicts when `k`, next to the header, goes.
#[test]
fn a_new_call_in_a_class_the_adder_renamed_conflicts() {
    const PY_M: &str = "    def m(self):\n        a = 2\n        b = 3\n        return a + b\n\n";
    const TS_M: &str = "  m() {\n    const a = 2;\n    const b = 3;\n    return a + b;\n  }\n\n";
    const PRIVATE_M: &str =
        "  #m() {\n    const a = 2;\n    const b = 3;\n    return a + b;\n  }\n\n";
    const RS_M: &str =
        "    fn m(&self) -> u8 {\n        let a = 2;\n        let b = 3;\n        a + b\n    }\n\n";
    const JAVA_M: &str =
        "    int m() {\n        int a = 2;\n        int b = 3;\n        return a + b;\n    }\n\n";
    const TS_CALL: &str = "  p() {\n    return this.m();\n  }\n";
    for (rename, case) in [
        (
            PY_J,
            case(
                "py",
                deleting(PY, PY_M),
                "    def p(self):\n        return self.m()\n",
            ),
        ),
        (J, case("ts", deleting(TS, TS_M), TS_CALL)),
        (J, case("js", deleting(JS, TS_M), TS_CALL)),
        (
            J,
            with(
                "ts: #m",
                deleting(TS, PRIVATE_M),
                &[("  m() {", "  #m() {")],
                "  p() {\n    return this.#m();\n  }\n",
            ),
        ),
        (
            RS_J,
            case(
                "rs",
                deleting(RS, RS_M),
                "    fn p(&self) -> u8 {\n        self.m()\n    }\n",
            ),
        ),
        (
            J,
            case(
                "java",
                deleting(JAVA, JAVA_M),
                "    int p() {\n        return m();\n    }\n",
            ),
        ),
    ] {
        let [base, removed, added] = case.versions();
        let added = edit(&added, rename, case.what);
        judge_versions(&case, [base, removed, added], true);
    }
}

#[test]
fn a_renamed_class_that_still_has_the_method_stays_clean() {
    for (removed, case) in [
        (
            &[("class K(B):", "class J(B):")][..],
            with("py: a base", PY, &[("class K:", "class K(B):")], PY_P),
        ),
        (
            &[("class K extends B {", "class J extends B {")],
            with(
                "ts: a base",
                TS,
                &[("class K {", "class K extends B {")],
                TS_P,
            ),
        ),
        (
            &[(
                "class K:\n",
                "class J:\n    def n(self):\n        return 1\n\n",
            )],
            case("py: kept", PY, PY_P),
        ),
        (
            &[("class K {\n", "class J {\n  k() {\n    return 1;\n  }\n\n")],
            case("ts: kept", TS, TS_P),
        ),
        (
            &[("class K {\n", "class J {\n  k() {\n    return 1;\n  }\n\n")],
            case("js: kept", JS, TS_P),
        ),
        (
            &[
                ("struct K;", "struct J;"),
                (
                    "impl K {\n",
                    "impl J {\n    fn k(&self) -> u8 {\n        1\n    }\n\n",
                ),
            ],
            case("rs: kept", RS, RS_P),
        ),
        (
            &[(
                "class K {\n",
                "class J {\n    int k() {\n        return 1;\n    }\n\n",
            )],
            case("java: kept", JAVA, JAVA_P),
        ),
        (
            &[
                ("class K {", "class J {"),
                (
                    "    return a + b;\n  }\n\n",
                    "    return a + b;\n  }\n\n  k() {\n    return 1;\n  }\n\n",
                ),
            ],
            case("ts: moved below m", TS, TS_P),
        ),
        (
            &[
                ("class K:", "class J:"),
                (
                    "        return a + b\n\n",
                    "        return a + b\n\n    def n(self):\n        return 1\n\n",
                ),
            ],
            case("py: moved below m", PY, PY_P),
        ),
        (
            &[
                ("class K {", "class J {"),
                ("return a + b", "return a + b + this.k()"),
            ],
            case("ts: the remover still uses it", TS, TS_P),
        ),
        (
            &[
                ("class K:", "class J:"),
                ("return a + b", "return a + b + self.n()"),
            ],
            case("py: the remover still uses it", PY, PY_P),
        ),
    ] {
        judge(&Case { removed, ..case }, false);
    }
}

/// The same where the class is part of a larger unit, a class expression or
/// a class in a function, so its `#k` is no unit of its own (bead yonk-n2pow).
#[test]
fn a_renamed_class_inside_a_unit_conflicts() {
    for lang in [TS, JS] {
        let method = || deleting(Lang { ..lang }, PRIVATE_N);
        for case in [
            Case {
                removed: &[("const K = class {", "const J = class {")],
                ..with("const", method(), &[TO_PRIVATE, CONST], PRIVATE_P)
            },
            Case {
                removed: &[("class K {", "class J {")],
                ..with("function", method(), &[TO_PRIVATE, OPEN, CLOSE], PRIVATE_P)
            },
        ] {
            judge(&case, true);
        }
    }
}

/// The deleted method moved, body and all, to a new class: that is no new
/// name for its old class, which one side renamed as well.
#[test]
fn a_method_extracted_from_a_renamed_class_conflicts() {
    // Not `judge`: the added method may share its last lines with `Q`, outside
    // the conflict's markers, so only its call is looked for.
    fn conflicts(case: &Case, [base, removed, added]: [String; 3]) {
        let Case { what, lang, .. } = case;
        let call = case.added.lines().nth(1).unwrap();
        for (ours, theirs) in [(&removed, &added), (&added, &removed)] {
            let git = merge_lines(&base, ours, theirs, &Labels::default());
            assert_eq!(git.conflicts, 0, "{what}: git conflicts:\n{}", git.text);
            let path = Path::new(lang.path);
            match merge_files(path, &base, ours, theirs, &MergeOptions::default()).unwrap() {
                MergeOutcome::Clean(text) => panic!("{what}: merged clean:\n{text}"),
                MergeOutcome::Conflict { merged, .. } => {
                    assert!(merged.contains(lang.n.trim_end()), "{what}:\n{merged}");
                    assert!(merged.contains(call), "{what}:\n{merged}");
                }
            }
        }
    }
    const Q: Edit = (
        "const last = 1;",
        "class Q {\n  #k() {\n    return 1;\n  }\n}\n\nconst last = 1;",
    );
    const Q_FIRST: Edit = (
        "class K {",
        "class Q {\n  #k() {\n    return 1;\n  }\n}\n\nclass J {",
    );
    // Another method moved along with it.
    const H: Edit = (
        "  r() {",
        "  #h(x) {\n    return [x, x * 2, x * 3];\n  }\n\n  r() {",
    );
    const NO_H: Edit = ("  #h(x) {\n    return [x, x * 2, x * 3];\n  }\n\n", "");
    const Q_WITH_H: Edit = (
        "const last = 1;",
        "class Q {\n  #k() {\n    return 1;\n  }\n\n  #h(x) {\n    return [x, x * 2, x * 3];\n  }\n}\n\nconst last = 1;",
    );
    for lang in [TS, JS] {
        let method = || deleting(Lang { ..lang }, PRIVATE_N);
        for case in [
            Case {
                removed: &[K_TO_J, Q],
                ..with("Q below", method(), &[TO_PRIVATE], PRIVATE_P)
            },
            Case {
                removed: &[Q_FIRST],
                ..with("Q above", method(), &[TO_PRIVATE], PRIVATE_P)
            },
            Case {
                removed: &[K_TO_J, NO_H, Q_WITH_H],
                ..with("two methods", method(), &[TO_PRIVATE, H], PRIVATE_P)
            },
        ] {
            conflicts(&case, case.versions());
        }
        // The side that adds the call renamed the class; the other moved `#m`.
        const M: &str = "  #m() {\n    const a = 2;\n    const b = 3;\n    return a + b;\n  }\n\n";
        let case = Case {
            removed: &[(
                "const last = 1;",
                "const last = 1;\n\nclass Q {\n  #m() {\n    const a = 2;\n    const b = 3;\n    return a + b;\n  }\n}",
            )],
            ..with(
                "the adder renames",
                deleting(Lang { ..lang }, M),
                &[("  m() {", "  #m() {")],
                "  p() {\n    return this.#m();\n  }\n",
            )
        };
        let [base, removed, added] = case.versions();
        let added = edit(&added, J, case.what);
        conflicts(&case, [base, removed, added]);
    }
}
