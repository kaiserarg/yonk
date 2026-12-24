//! A Java method or constructor whose parameters one side changed, and a
//! call to it that the other side wrote for the old ones (bead yonk-k5sjq).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// One side replaces `old` (the `{P}` of `class`) by `new`; the other puts
/// `call` in the place of each `{C}`, which is empty before.
#[derive(Clone, Copy)]
struct Case<'a> {
    name: &'a str,
    class: &'a str,
    old: &'a str,
    new: &'a str,
    call: &'a str,
    /// More files (path, text), with `{C}` too. The call is in the last file.
    others: &'a [(&'a str, &'a str)],
    /// The name a finding reports.
    symbol: &'a str,
}

/// The first case of the bead.
const METHOD: Case = Case {
    name: "",
    class: "class X {\n    int k({P}) {\n        return 1;\n    }\n\n    void pad1() {\n        one();\n        two();\n    }\n\n    void pad2() {\n        three();\n    }\n{C}}\n",
    old: "int a",
    new: "int a, int b",
    call: "\n    int h() {\n        return k(1);\n    }\n",
    others: &[],
    symbol: "k",
};

/// The second case of the bead.
const CTOR: Case = Case {
    name: "",
    class: "class X {\n    X({P}) {}\n\n    void pad1() {\n        one();\n        two();\n    }\n{C}}\n",
    old: "int a",
    new: "int a, int b",
    call: "\n    X h() {\n        return new X(1);\n    }\n",
    others: &[],
    symbol: "X",
};

/// A class `K` in package `p`, called from another file.
const OTHER_FILE: Case = Case {
    class: "package p;\n\npublic class K {\n    public K({P}) {}\n    public static int k({P}) { return 1; }\n}\n",
    call: "Object h = new K(1);",
    symbol: "K",
    ..CTOR
};

/// A superclass `B`, and a subclass whose constructor calls `super(..)`.
const SUPER: Case = Case {
    class: "class B {\n    B({P}) {}\n}\n{C}",
    call: "\nclass Y extends B {\n    Y() {\n        super(1);\n    }\n}\n",
    symbol: "B",
    ..CTOR
};

/// A superclass `B` in package `p`, extended in another file.
const SUPER_FILE: Case = Case {
    class: "package p;\n\npublic class B {\n    public B({P}) {}\n}\n",
    ..SUPER
};

const PATH: &str = "X.java";

fn assert_parses(name: &str, path: &str, src: &str) {
    let lang = Language::from_path(Path::new(path)).expect("a known language");
    let parsed = parse_entities(lang, src);
    assert!(parsed.is_ok(), "{name}: {path}: {parsed:?}\n{src}");
}

/// A file: its path, and its text in base, with the parameters changed, with
/// the call added, and with both.
type Versions<'a> = (&'a str, [String; 4]);

fn versions<'a>(case: &Case<'a>) -> Vec<Versions<'a>> {
    let mut files = vec![(PATH, case.class)];
    files.extend(case.others);
    files
        .into_iter()
        .map(|(path, text)| {
            let fill = |params: &str, call: &str| text.replace("{P}", params).replace("{C}", call);
            let texts = [
                fill(case.old, ""),
                fill(case.new, ""),
                fill(case.old, case.call),
                fill(case.new, case.call),
            ];
            (path, texts)
        })
        .collect()
}

/// The arity findings, as (path, symbol, side, message), when `side` changed
/// the parameters.
fn check(files: &[Versions], side: MergeSide) -> Vec<(String, String, MergeSide, String)> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, [base, params, call, merged])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (params, call),
                MergeSide::Theirs => (call, params),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
        .into_iter()
        .filter(|f| f.kind == FindingKind::ArityMismatch)
        .map(|f| {
            let side = f.side.expect("the changing side");
            (f.path.expect("a path"), f.symbol, side, f.message)
        })
        .collect()
}

fn findings(case: &Case, side: MergeSide) -> Vec<(String, String, MergeSide)> {
    let files = versions(case);
    for (path, texts) in &files {
        for src in texts {
            assert_parses(case.name, path, src);
        }
    }
    check(&files, side)
        .into_iter()
        .map(|(path, symbol, side, _)| (path, symbol, side))
        .collect()
}

fn one_finding(cases: &[Case]) {
    for case in cases {
        let path = case.others.last().map_or(PATH, |o| o.0);
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(
                findings(case, side),
                [(path.to_string(), case.symbol.to_string(), side)],
                "{} ({side:?} changed the parameters)",
                case.name
            );
        }
    }
}

/// No finding, and the call is really there.
fn no_finding(cases: &[Case]) {
    for case in cases {
        let files = versions(case);
        assert!(
            files.iter().any(|(_, t)| t[0] != t[2]) && files.iter().any(|(_, t)| t[0] != t[1]),
            "{}: a side changes nothing",
            case.name
        );
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(
                findings(case, side),
                [],
                "{} ({side:?} changed the parameters)",
                case.name
            );
        }
    }
}

#[rustfmt::skip]
#[test]
fn a_method_call_for_the_old_parameters_is_reported() {
    one_finding(&[
        Case { name: "parameter added", ..METHOD },
        Case { name: "parameter removed", old: "int a, int b", new: "int a", call: "int h() { return k(1, 2); }", ..METHOD },
        Case { name: "last parameter removed", old: "int a", new: "", ..METHOD },
        Case { name: "comments are no arguments or parameters", old: "int a /* one */", new: "int a, /* two */ int b", call: "int h() { return k(/* a */ 1 // x\n); }", ..METHOD },
        Case { name: "a receiver parameter is none", old: "X this, int a", new: "X this, int a, int b", ..METHOD },
        Case { name: "this.k", call: "int h() { return this.k(1); }", ..METHOD },
        Case { name: "X.k", class: "class X {\n    static int k({P}) { return 1; }\n}\n\nclass Y {\n{C}}\n", call: "int h() { return X.k(1); }", ..METHOD },
        Case { name: "overload removed", class: "class X {\n    int k(int a, int b) { return 1; }\n    {P}\n{C}}\n", old: "int k(int a) { return 1; }", new: "", ..METHOD },
        Case { name: "overload changed", class: "class X {\n    int k() { return 0; }\n    int k({P}) { return 1; }\n{C}}\n", ..METHOD },
        Case { name: "varargs narrowed", old: "int... a", new: "int a", call: "int h() { return k(1, 2); }", ..METHOD },
        Case { name: "from an inner class", class: "class X {\n    int k({P}) { return 1; }\n    class In {\n{C}    }\n}\n", ..METHOD },
        Case { name: "from a lambda", call: "Runnable r = () -> k(1);", ..METHOD },
        Case { name: "in an argument of an anonymous class", call: "Object o = new Foo(k(1)) { int z; };", ..METHOD },
        Case { name: "after an anonymous class", call: "Object o = new Foo() { int k() { return 1; } };\n int h() { return k(1); }", ..METHOD },
        Case { name: "inherited from a class in the file", class: "class B {\n    int k({P}) { return 1; }\n}\n\nclass X extends B {\n{C}}\n", ..METHOD },
        Case { name: "inherited through a diamond", class: "interface A {\n    default int k({P}) { return 1; }\n}\ninterface B extends A {}\ninterface C extends A {}\nclass X implements B, C {\n{C}}\n", ..METHOD },
        Case { name: "a local variable k hides no method", call: "int h() {\n int k = 1;\n return k(k);\n }", ..METHOD },
        Case { name: "in an enum", class: "enum X {\n    A, B;\n    int k({P}) { return 1; }\n{C}}\n", ..METHOD },
        Case { name: "in a record", class: "record X(int z) {\n    int k({P}) { return 1; }\n{C}}\n", ..METHOD },
        Case { name: "in an interface", class: "interface X {\n    int k({P});\n{C}}\n", call: "default int h() { return k(1); }", ..METHOD },
        Case { name: "static, from another file of the package", others: &[("Y.java", "package p;\n\nclass Y {\n    {C}\n}\n")], call: "int h = K.k(1);", symbol: "k", ..OTHER_FILE },
        Case { name: "inherited from another file", others: &[("Y.java", "package p;\n\nclass Y extends B {\n    {C}\n}\n")], class: "package p;\n\nclass B {\n    int k({P}) { return 1; }\n}\n", ..METHOD },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_constructor_call_for_the_old_parameters_is_reported() {
    one_finding(&[
        Case { name: "parameter added", ..CTOR },
        Case { name: "parameter removed", old: "int a, int b", new: "int a", call: "X h() { return new X(1, 2); }", ..CTOR },
        Case { name: "type arguments", class: "class X<T> {\n    X({P}) {}\n{C}}\n", call: "Object h() { return new X<>(1); }", ..CTOR },
        Case { name: "anonymous subclass", call: "Object h() { return new X(1) { int z; }; }", ..CTOR },
        Case { name: "implicit constructor replaced", class: "class X {\n    {P}\n{C}}\n", old: "", new: "X(int a) {}", call: "X h() { return new X(); }", ..CTOR },
        Case { name: "this(..)", class: "class X {\n    X({P}) {}\n    X() {{C}}\n}\n", call: " this(1); ", ..CTOR },
        Case { name: "enum constant", class: "enum X {\n    A(1, 2, 3){C};\n    X({P}) {}\n    X(int a, int b, int c) {}\n}\n", old: "int a, int b", new: "int a", call: ", B(1, 2)", ..CTOR },
        Case { name: "record component added", class: "record X({P}) {\n{C}}\n", call: "static X h() { return new X(1); }", ..CTOR },
        Case { name: "record with a compact constructor", class: "record X({P}) {\n    X {}\n{C}}\n", call: "static X h() { return new X(1); }", ..CTOR },
        Case { name: "unknown superclass", class: "class X extends Far {\n    X({P}) {}\n{C}}\n", ..CTOR },
        Case { name: "nested class", class: "class O {\n    static class X {\n        X({P}) {}\n    }\n{C}}\n", ..CTOR },
        Case { name: "same package", others: &[("Y.java", "package p;\n\nclass Y {\n    {C}\n}\n")], ..OTHER_FILE },
        Case { name: "imported", others: &[("Y.java", "package q;\n\nimport p.K;\n\nclass Y {\n    {C}\n}\n")], ..OTHER_FILE },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_super_call_for_the_old_parameters_is_reported() {
    one_finding(&[
        Case { name: "parameter added", ..SUPER },
        Case { name: "parameter removed", old: "int a, int b", new: "int a", call: "class Y extends B { Y() { super(1, 2); } }", ..SUPER },
        Case { name: "implicit constructor replaced", class: "class B {\n    {P}\n}\n{C}", old: "", new: "B(int a) {}", call: "class Y extends B { Y() { super(); } }", ..SUPER },
        Case { name: "type arguments", class: "class B<T> {\n    B({P}) {}\n}\n{C}", call: "class Y extends B<String> { Y() { super(1); } }", ..SUPER },
        Case { name: "unknown interface", call: "class Y extends B implements I { Y() { super(1); } }", ..SUPER },
        Case { name: "the superclass has an unknown superclass", class: "class B extends Far {\n    B({P}) {}\n}\n{C}", ..SUPER },
        Case { name: "nested classes", class: "class O {\n    static class B {\n        B({P}) {}\n    }\n{C}}\n", call: "static class Y extends B { Y() { super(1); } }", ..SUPER },
        Case { name: "with an outer object", call: "class Y extends B { Y(O o) { o.super(1); } }", ..SUPER },
        Case { name: "an existing subclass is updated with it", class: "{P}\n{C}", old: "class B { B(int a) {} }\nclass Z extends B { Z() { super(1); } }", new: "class B { B(int a, int b) {} }\nclass Z extends B { Z() { super(1, 2); } }", ..SUPER },
        Case { name: "same package", others: &[("Y.java", "package p;\n{C}")], ..SUPER_FILE },
        Case { name: "imported", others: &[("Y.java", "package q;\n\nimport p.B;\n{C}")], ..SUPER_FILE },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_super_call_that_fits_or_is_unknown_is_not_reported() {
    no_finding(&[
        Case { name: "another overload takes it", class: "class B {\n    B(String z) {}\n    B({P}) {}\n}\n{C}", ..SUPER },
        Case { name: "varargs added", new: "int a, int... b", ..SUPER },
        Case { name: "only a type changed", new: "long a", ..SUPER },
        Case { name: "another superclass", call: "class Y extends Far { Y() { super(1); } }", ..SUPER },
        Case { name: "qualified superclass", call: "class Y extends a.B { Y() { super(1); } }", ..SUPER },
        Case { name: "qualified superclass and an interface", class: "interface B2 {}\nclass B {\n    B({P}) {}\n}\n{C}", call: "class Y extends a.B implements B2 { Y() { super(1); } }", ..SUPER },
        Case { name: "no superclass", old: "", new: "int a", call: "class Y { Y() { super(); } }", ..SUPER },
        Case { name: "the superclass of the superclass", class: "class B {\n    B({P}) {}\n    B(int a, int b, int c) {}\n}\nclass M extends B {\n    M(int z) { super(1, 2, 3); }\n}\n{C}", call: "class Y extends M { Y() { super(1); } }", ..SUPER },
        Case { name: "Lombok constructor", class: "@lombok.AllArgsConstructor\nclass B {\n    int z;\n    B({P}) {}\n}\n{C}", ..SUPER },
        Case { name: "another package, no import", others: &[("Y.java", "package q;\n{C}")], ..SUPER_FILE },
        Case { name: "a superclass declared twice", class: "class B {\n    B({P}) {}\n}\nclass B {}\n{C}", ..SUPER },
        Case { name: "a nested type of the same name", others: &[("Y.java", "package p;\n{C}")], call: "class Y extends B { static class B { B(int z) {} } Y() { super(1); } }", ..SUPER_FILE },
        Case { name: "a nested type of the same name is changed", class: "package p;\n\nclass Y extends B {\n    static class B {\n        B({P}) {}\n    }\n    Y() {{C}}\n}\n", call: " super(1); ", ..SUPER },
        Case { name: "a super call that never fit", class: "class B {\n    B({P}) {}\n}\nclass Z extends B {\n    Z() { super(1, 2, 3); }\n}\n{C}", ..SUPER },
    ]);
}

#[rustfmt::skip]
#[test]
fn an_unrelated_name_is_not_reported() {
    one_finding(&[Case { name: "control", others: &[("Y.java", "package p;\nclass Y { {C} }\n")], ..OTHER_FILE }]);
    no_finding(&[
        Case { name: "another receiver", call: "int h(Other other) { return other.k(1); }", ..METHOD },
        Case { name: "super.k", call: "int h() { return super.k(1); }", ..METHOD },
        Case { name: "inner class with its own k", class: "class X {\n    int k({P}) { return 1; }\n    class In {\n        int k(int z) { return 2; }\n{C}    }\n}\n", ..METHOD },
        Case { name: "another class with its own k", class: "class X {\n    int k({P}) { return 1; }\n}\nclass Y {\n    int k(int z) { return 2; }\n{C}}\n", ..METHOD },
        Case { name: "a private k of a superclass", class: "class X {\n    int k(int z) { return 1; }\n    static class B {\n        private int k({P}) { return 1; }\n    }\n    class In extends B {\n{C}    }\n}\n", ..METHOD },
        Case { name: "imported from another package", others: &[("Y.java", "package p;\n\nimport q.K;\n\nclass Y {\n    {C}\n}\n")], ..OTHER_FILE },
        Case { name: "same name in another package", others: &[("Y.java", "package q;\n\nclass Y {\n    {C}\n}\n")], ..OTHER_FILE },
        Case { name: "wildcard import", others: &[("Y.java", "package q;\n\nimport p.*;\n\nclass Y {\n    {C}\n}\n")], ..OTHER_FILE },
        Case { name: "no package", others: &[("Y.java", "class Y {\n    {C}\n}\n")], ..OTHER_FILE },
        Case { name: "two types of that name in the package", others: &[("b/K.java", "package p;\nclass K { K(int z) {} }\n"), ("Y.java", "package p;\nclass Y { {C} }\n")], ..OTHER_FILE },
        Case { name: "qualified type", call: "Object h() { return new a.X(1); }", ..CTOR },
        Case { name: "class of another object", call: "Object h(X o) { return o.new X(1); }", ..CTOR },
        Case { name: "nested type out of scope", class: "class O {\n    static class X {\n        X({P}) {}\n    }\n}\nclass Y {\n{C}}\n", ..CTOR },
    ]);
}

#[rustfmt::skip]
#[test]
fn an_uncountable_or_hidden_call_is_not_reported() {
    no_finding(&[
        Case { name: "method reference", call: "F h() { return this::k; }", ..METHOD },
        Case { name: "constructor reference", call: "F h() { return X::new; }", ..CTOR },
        Case { name: "local class", call: "Object h() {\n class X { X(int z) {} }\n return new X(1);\n }", ..CTOR },
        Case { name: "local class, call before it", class: "class O {\n    void m() {\n{C}        class X { X({P}) {} }\n    }\n}\n", call: "new X(1);\n", ..CTOR },
        Case { name: "type parameter", call: "<X> Object h() { return new X(1); }", ..CTOR },
        Case { name: "variable X", class: "class X {\n    static int k({P}) { return 1; }\n}\nclass Y {\n{C}}\n", call: "int h(Other X) { return X.k(1); }", ..METHOD },
        Case { name: "lambda parameter X", class: "class X {\n    static int k({P}) { return 1; }\n}\nclass Y {\n{C}}\n", call: "F f = X -> X.k(1);", ..METHOD },
        Case { name: "pattern variable X", class: "class X {\n    static int k({P}) { return 1; }\n}\nclass Y {\n{C}}\n", call: "boolean h(Object o) { return o instanceof Other X && X.k(1); }", ..METHOD },
        Case { name: "in an anonymous class", call: "Object o = new Foo() {\n int h() { return k(1); }\n };", ..METHOD },
        Case { name: "in the body of an enum constant", class: "enum X {\n    A { {C} };\n    int k({P}) { return 1; }\n}\n", ..METHOD },
    ]);
}

#[test]
fn a_syntax_error_is_not_reported() {
    let case = Case {
        call: "\n    int h() {\n        return k(1;\n    }\n",
        ..METHOD
    };
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(check(&versions(&case), side), [], "{side:?}");
    }
}

#[rustfmt::skip]
#[test]
fn a_call_that_fits_or_may_fit_is_not_reported() {
    no_finding(&[
        Case { name: "another overload takes it", class: "class X {\n    int k(String z) { return 0; }\n    int k({P}) { return 1; }\n{C}}\n", ..METHOD },
        Case { name: "an overload is added", class: "class X {\n    int k(int a) { return 0; }\n    {P}\n{C}}\n", old: "", new: "int k(int a, int b) { return 0; }", ..METHOD },
        Case { name: "a varargs overload takes it", class: "class X {\n    int k(int... z) { return 0; }\n    int k({P}) { return 1; }\n{C}}\n", ..METHOD },
        Case { name: "varargs added", new: "int a, int... b", ..METHOD },
        Case { name: "only a type changed", new: "long a", ..METHOD },
        Case { name: "unknown superclass", class: "class X extends Far {\n    int k({P}) { return 1; }\n{C}}\n", ..METHOD },
        Case { name: "unknown superclass, this.k", class: "class X extends Far {\n    int k({P}) { return 1; }\n{C}}\n", call: "int h() { return this.k(1); }", ..METHOD },
        Case { name: "unknown interface", class: "class X implements Far<X> {\n    int k({P}) { return 1; }\n{C}}\n", ..METHOD },
        Case { name: "unknown superclass of an inner class", class: "class X {\n    int k({P}) { return 1; }\n    class In extends a.Far {\n{C}    }\n}\n", ..METHOD },
        Case { name: "overload in the superclass", class: "class B {\n    int k(int z) { return 0; }\n}\nclass X extends B {\n    int k({P}) { return 1; }\n{C}}\n", ..METHOD },
        Case { name: "a method of Object", class: "class X {\n    void wait({P}) {}\n{C}}\n", call: "void h() { wait(1); }", ..METHOD },
        Case { name: "Lombok constructor", class: "@lombok.AllArgsConstructor\nclass X {\n    int z;\n    X({P}) {}\n{C}}\n", ..CTOR },
        Case { name: "Lombok @Data", class: "@Data\nclass X {\n    final int z;\n    X({P}) {}\n{C}}\n", ..CTOR },
        Case { name: "a call that never fit", class: "class X {\n    int k({P}) { return 1; }\n    int odd() { return k(1, 2, 3); }\n{C}}\n", ..METHOD },
        Case { name: "a type declared twice", class: "class X {\n    X({P}) {}\n{C}}\nclass X {}\n", ..CTOR },
    ]);
}

/// One side changes `k(int a)`, the other adds the overload `k()` and the
/// call: both changed the overload set.
#[test]
fn an_overload_added_with_the_call_is_not_reported() {
    let [base, params, call, merged] = versions(&METHOD).remove(0).1;
    let overload = |text: &str| {
        let with = text.replace("    int h()", "    int k() { return 0; }\n\n    int h()");
        assert_ne!(with, text);
        assert_parses("overload added", PATH, &with);
        with
    };
    let texts = [base, params, overload(&call), overload(&merged)];
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(check(&[(PATH, texts.clone())], side), [], "{side:?}");
    }
}

#[test]
fn both_sides_or_no_side_changing_it_is_not_reported() {
    let [base, params, call, merged] = versions(&METHOD).remove(0).1;
    let changed_too = call.replace("k(int a)", "k(int a, int b, int c)");
    assert_ne!(changed_too, call);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let both = [
            base.clone(),
            params.clone(),
            changed_too.clone(),
            merged.clone(),
        ];
        assert_eq!(check(&[(PATH, both)], side), [], "both, {side:?}");
        let kept_old = [base.clone(), params.clone(), call.clone(), call.clone()];
        assert_eq!(check(&[(PATH, kept_old)], side), [], "kept, {side:?}");
        // The same versions, merged with the change, are reported.
        let control = [&base, &params, &call, &merged].map(Clone::clone);
        assert_eq!(
            check(&[(PATH, control)], side).len(),
            1,
            "control, {side:?}"
        );
    }
}

#[test]
fn the_message_lists_the_accepted_counts() {
    let message = |old: &str, new: &str, class: &str, call: &str| {
        let case = Case {
            class,
            old,
            new,
            call,
            ..METHOD
        };
        let found = check(&versions(&case), MergeSide::Ours);
        assert_eq!(found.len(), 1, "{found:?}");
        found[0].3.clone()
    };
    assert_eq!(
        message("int a", "int a, int b", METHOD.class, METHOD.call),
        "ours changed `k` to take 2 arguments, but theirs added 1 call with 1 argument that \
         the merge kept"
    );
    assert_eq!(
        message("int a", "int a, int b", SUPER.class, SUPER.call),
        "ours changed `B` to take 2 arguments, but theirs added 1 call with 1 argument that \
         the merge kept"
    );
    let overloaded = "class X {\n    int k() { return 0; }\n    int k({P}) { return 1; }\n{C}}\n";
    assert_eq!(
        message(
            "int a",
            "int a, int b, int... c",
            overloaded,
            "int h() { return k(1) + k(2); }"
        ),
        "ours changed `k` to take 0 or at least 2 arguments, but theirs added 2 calls with \
         0 or 1 arguments that the merge kept"
    );
}
