//! The general checks on C#: silent on correct code with the shapes that fool
//! a comparison of names, and still finding the plain breaks.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A merge of one file per entry: path, base, ours, theirs, merged.
type File<'a> = (&'a str, [&'a str; 4]);

fn check(files: &[File]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&(path, [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    // Every version must be read as C#, or silence would prove nothing.
    for (path, texts) in files.iter().filter(|f| f.0.ends_with(".cs")) {
        for text in texts {
            let lang = yonk_core::Language::from_path(std::path::Path::new(path)).unwrap();
            assert_eq!(lang.name(), "csharp");
            assert!(
                yonk_core::parse::parse_entities(lang, text).is_ok(),
                "{path} does not parse:\n{text}"
            );
        }
    }
    check_merge(&versions)
}

/// One file in which each side replaces its own marker: `{O}` is ours', `{T}`
/// theirs'. `ours` and `theirs` are (before, after).
fn sides(text: &str, ours: (&str, &str), theirs: (&str, &str)) -> [String; 4] {
    let make = |o: &str, t: &str| text.replace("{O}", o).replace("{T}", t);
    [
        make(ours.0, theirs.0),
        make(ours.1, theirs.0),
        make(ours.0, theirs.1),
        make(ours.1, theirs.1),
    ]
}

/// [`sides`] of several files, checked together and with the sides swapped.
fn both_ways(
    files: &[(&str, &str)],
    ours: (&str, &str),
    theirs: (&str, &str),
) -> [Vec<Finding>; 2] {
    let texts: Vec<(&str, [String; 4])> = files
        .iter()
        .map(|&(path, text)| (path, sides(text, ours, theirs)))
        .collect();
    let run = |order: [usize; 4]| {
        let files: Vec<File> = texts
            .iter()
            .map(|(path, t)| (*path, order.map(|i| t[i].as_str())))
            .collect();
        check(&files)
    };
    [run([0, 1, 2, 3]), run([0, 2, 1, 3])]
}

#[track_caller]
fn silent(name: &str, files: &[(&str, &str)], ours: (&str, &str), theirs: (&str, &str)) {
    for found in both_ways(files, ours, theirs) {
        assert!(found.is_empty(), "{name}: {found:#?}");
    }
}

/// Exactly one finding, of `kind` about `symbol`, in the file `path`, blamed
/// on the first side if the kind has one.
#[track_caller]
fn finds(
    name: &str,
    files: &[(&str, &str)],
    ours: (&str, &str),
    theirs: (&str, &str),
    (kind, symbol, path): (FindingKind, &str, &str),
) {
    let found = both_ways(files, ours, theirs);
    for (found, side) in found.iter().zip([MergeSide::Ours, MergeSide::Theirs]) {
        let [f] = found.as_slice() else {
            panic!("{name}: want one finding, got {found:#?}");
        };
        assert_eq!((f.kind, f.symbol.as_str()), (kind, symbol), "{name}: {f:?}");
        assert_eq!(f.path.as_deref(), Some(path), "{name}");
        if matches!(
            kind,
            FindingKind::BrokenReference | FindingKind::ArityMismatch
        ) {
            assert_eq!(f.side, Some(side), "{name}");
        }
    }
}

const OLD: &str = "    public void Old() { }\n";

// ---- Removed names -------------------------------------------------------

#[test]
fn a_call_of_a_deleted_method_is_found() {
    for (name, class, call) in [
        ("bare", "public class C", "Old()"),
        ("this", "public class C", "this.Old()"),
        ("new", "public class C", "new C().Old()"),
        ("struct", "public struct C", "this.Old()"),
        ("record", "public record C(int A)", "Old()"),
        ("primary constructor", "public class C(int a)", "Old()"),
    ] {
        let text = format!("namespace N;\n\n{class}\n{{\n{{O}}    public int K;\n{{T}}}}\n");
        let call = format!("    public void New() {{ {call}; }}\n");
        finds(
            name,
            &[("a/C.cs", &text)],
            (OLD, ""),
            ("", &call),
            (FindingKind::BrokenReference, "Old", "a/C.cs"),
        );
    }
}

#[test]
fn a_call_of_a_deleted_method_from_another_file_is_found() {
    let class = "namespace N;\n\npublic class C\n{\n{O}    public int K;\n}\n";
    let statics = "namespace N;\n\npublic static class C\n{\n{O}    public static int K;\n}\n";
    let old_static = "    public static void Old() { }\n";
    let old_args = "    public void Old(string s, long n) { }\n";
    for (name, class, old, member) in [
        ("parameter", class, OLD, "void F(C c) { c.Old(); }"),
        ("nullable", class, OLD, "void F(C? c) { c.Old(); }"),
        ("var", class, OLD, "void F() { var c = new C(); c.Old(); }"),
        ("local", class, OLD, "void F() { C c = Make(); c.Old(); }"),
        (
            "field",
            class,
            OLD,
            "C _c = new C(); void F() { _c.Old(); }",
        ),
        ("property", class, OLD, "C P { get; } void F() => P.Old();"),
        ("static", statics, old_static, "void F() { C.Old(); }"),
        (
            "arguments",
            class,
            old_args,
            "void F(C c, string s) { c.Old(s, 1); }",
        ),
    ] {
        let user = "namespace N;\n\npublic class U\n{\n    public int K;\n{T}}\n";
        let member = format!("    {member}\n");
        finds(
            name,
            &[("a/C.cs", class), ("a/U.cs", user)],
            (old, ""),
            ("", &member),
            (FindingKind::BrokenReference, "Old", "a/U.cs"),
        );
    }
}

#[test]
fn a_read_of_a_deleted_property_is_found() {
    let text = "class C\n{\n{O}    int k;\n}\n\nclass U\n{\n    int k;\n{T}}\n";
    finds(
        "property",
        &[("C.cs", text)],
        ("    public int Size { get; set; }\n", ""),
        ("", "    int F(C c) => c.Size;\n"),
        (FindingKind::BrokenReference, "Size", "C.cs"),
    );
}

/// `class` loses `Old`, the other side adds `member` to it.
#[track_caller]
fn silent_in(name: &str, class: &str, old: &str, member: &str) {
    let text = format!("namespace N;\n\n{class}\n{{\n{{O}}    public int K;\n{{T}}}}\n");
    silent(
        name,
        &[("a/C.cs", &text)],
        (old, ""),
        ("", &format!("    {member}\n")),
    );
}

#[test]
fn a_partial_type_may_have_the_member_in_its_other_half() {
    silent_in(
        "outside the merge",
        "public partial class C",
        OLD,
        "void F() { Old(); }",
    );
    silent_in(
        "this",
        "public partial struct C",
        OLD,
        "void F() { this.Old(); }",
    );
    silent_in(
        "around a nested type",
        "public partial class A { } class C",
        OLD,
        "partial class D { void F() { Old(); } }",
    );
    // The method moves to a file of the merge.
    let class = "partial class C\n{\n{O}    int k;\n{T}}\n";
    let half = ["", "partial class C\n{\n    void Old() { }\n}\n"];
    let [base, ours, theirs, merged] = sides(class, (OLD, ""), ("", "    void F() { Old(); }\n"));
    let found = check(&[
        ("C.cs", [&base, &ours, &theirs, &merged]),
        ("C.Half.cs", [half[0], half[1], half[0], half[1]]),
    ]);
    assert_eq!(found, []);
}

#[test]
fn an_inherited_member_is_no_removed_one() {
    let over = "    public override void Old() { }\n";
    silent_in(
        "override of a removed method",
        "class C : Base",
        over,
        "void F() { Old(); }",
    );
    silent_in(
        "interface",
        "class C : IBase",
        OLD,
        "void F() { this.Old(); }",
    );
    silent_in("base", "class C : Base", over, "void F() { base.Old(); }");
    let text = "class B\n{\n{O}    int k;\n}\n\nclass D : B\n{\n    int k;\n{T}}\n";
    silent(
        "override",
        &[("C.cs", text)],
        ("    public virtual void Old() { }\n", ""),
        ("", "    public override void Old() { }\n"),
    );
}

#[test]
fn an_explicit_implementation_is_another_member() {
    let old = "    public void Dispose() { }\n";
    let text = "class C : IDisposable\n{\n{O}    int k;\n{T}}\n";
    silent(
        "explicit",
        &[("C.cs", text)],
        (old, "    void IDisposable.Dispose() { }\n"),
        ("", "    void F(IDisposable d) { d.Dispose(); }\n"),
    );
}

#[test]
fn names_that_come_from_usings_are_not_removed_ones() {
    let class = "class C\n{\n{O}    int k;\n{T}}\n";
    let max = "    static int Max(int a, int b) => a;\n";
    let call = "    int F() => Max(1, 2);\n";
    let in_file = format!("using static System.Math;\n\n{class}");
    silent("using static", &[("C.cs", &in_file)], (max, ""), ("", call));

    let [base, ours, theirs, merged] = sides(class, (max, ""), ("", call));
    let global = "global using static System.Math;\n";
    let found = check(&[
        ("C.cs", [&base, &ours, &theirs, &merged]),
        ("GlobalUsings.cs", ["", global, "", global]),
    ]);
    assert_eq!(found, []);

    // Ours calls it still, so it comes from a file outside the merge.
    let [base, ours, theirs, merged] =
        sides(class, (max, "    int G() => Max(3, 4);\n"), ("", call));
    assert_eq!(check(&[("C.cs", [&base, &ours, &theirs, &merged])]), []);
}

#[test]
fn a_removed_type_may_come_from_another_namespace() {
    // `File` is System.IO's, by the SDK's implicit usings or a global one.
    let text = "namespace N;\n\n{O}class U\n{\n    int k;\n{T}}\n";
    for ty in [
        "static class File\n{\n    public static bool Exists(string p) => true;\n}\n\n",
        "enum File { A }\n\n",
        "record File(string Name);\n\n",
    ] {
        for member in [
            "    bool F() => File.Exists(\"a\");\n",
            "    [File] void F() { }\n",
            "    string F() => nameof(File);\n",
            "    File F(File f) => new File(\"a\");\n",
        ] {
            silent(ty, &[("C.cs", text)], (ty, ""), ("", member));
        }
    }
    let attribute = "class FooAttribute : Attribute { }\n\n";
    silent(
        "attribute",
        &[("C.cs", text)],
        (attribute, ""),
        ("", "    [Foo] void F() { }\n"),
    );
}

#[test]
fn a_removed_using_is_no_broken_name() {
    let text = "{O}using System;\n\nclass C\n{\n    int k;\n{T}}\n";
    silent(
        "using",
        &[("C.cs", text)],
        (
            "using System.Linq;\nusing Sb = System.Text.StringBuilder;\n",
            "",
        ),
        ("", "    object F(int[] a) => a.Select(x => new Sb());\n"),
    );
}

#[test]
fn a_member_of_something_else_is_not_the_removed_one() {
    for (name, member) in [
        ("extension method", "void F(string s) { s.Old(); }"),
        ("unknown value", "void F() { Make().Old(); }"),
        ("unknown type", "void F(Other o) { o.Old(); }"),
        (
            "two types",
            "void F(C o) { o.Old(); }\n    void G(Other o) { o.Old(); }",
        ),
        ("nameof", "string F() => nameof(Other.Old);"),
        ("initializer", "object F() => new Other { Old = 1 };"),
        ("pattern", "bool F(object o) => o is Other { Old: 1 };"),
        ("named argument", "void F() { Make(Old: 1); }"),
        ("attribute", "[Old] void F() { }"),
        ("local function", "void F() { void Old() { } Old(); }"),
        ("local", "void F(Action Old) { Old(); }"),
        ("lambda", "object F() => Make(Old => Old());"),
        (
            "deconstruction",
            "void F() { var (Old, b) = Make(); Old(); }",
        ),
        (
            "extension of a type",
            "void F(C Other) { }\n    void G() { Other.Old(); }",
        ),
        (
            "inherited by a nested type",
            "class D : Other { void F() { Old(); } }",
        ),
    ] {
        silent_in(name, "public class C", OLD, member);
    }
}

#[test]
fn an_extension_method_that_fits_better_is_not_the_removed_one() {
    let old = "    public void Add(int n) { }\n";
    for (name, member) in [
        ("literal", "void F(C c) { c.Add(\"x\"); }"),
        ("this", "void F() { this.Add(\"x\"); }"),
        ("unknown", "void F(C c) { c.Add(Make()); }"),
        ("variable", "void F(C c, string s) { c.Add(s); }"),
        ("count", "void F(C c) { c.Add(); }"),
    ] {
        silent_in(name, "public class C", old, member);
    }
    // Private members don't take a call from outside.
    let text = "class C\n{\n{O}    int k;\n}\n\nclass U\n{\n    int k;\n{T}}\n";
    silent(
        "private",
        &[("C.cs", text)],
        ("    void Old() { }\n", ""),
        ("", "    void F(C c) { c.Old(); }\n"),
    );
}

#[test]
fn a_record_or_primary_constructor_parameter_is_a_member() {
    // The property becomes a parameter, which declares it again.
    let text = "{O}\n\nclass U\n{\n    int k;\n{T}}\n";
    silent(
        "record",
        &[("C.cs", text)],
        (
            "record R\n{\n    public int Id { get; init; }\n}",
            "record R(int Id)\n{\n}",
        ),
        ("", "    int F(R r) => r.Id;\n"),
    );
    let text = "{O}    int k;\n{T}}\n";
    silent(
        "class",
        &[("C.cs", text)],
        (
            "class C\n{\n    readonly Func<int> log;\n",
            "class C(Func<int> log)\n{\n",
        ),
        ("", "    int F() => log();\n"),
    );
}

#[test]
fn equal_type_names_in_two_namespaces_are_two_types() {
    let class = "namespace N.Data;\n\npublic class C\n{\n{O}    public int K;\n}\n";
    let user = "using N.Data;\n\nnamespace N.Web;\n\nclass U\n{\n    int k;\n{T}}\n";
    // N.Web may have a C of its own, outside the merge.
    silent(
        "outside",
        &[("data/C.cs", class), ("web/U.cs", user)],
        (OLD, ""),
        ("", "    void F(C c) { c.Old(); }\n"),
    );
    let text = "namespace A\n{\n    class C\n    {\n{O}        int k;\n    }\n}\n\nnamespace B\n{\n    class C\n    {\n        int k;\n    }\n\n    class U\n    {\n        int k;\n{T}    }\n}\n";
    silent(
        "inside",
        &[("C.cs", text)],
        (OLD, ""),
        ("", "        void F(C c) { c.Old(); }\n"),
    );
    // Programs of one file each, side by side.
    let class = "class C\n{\n{O}    int k;\n}\n";
    let user = "class U\n{\n    int k;\n{T}}\n";
    silent(
        "no namespace",
        &[("C.cs", class), ("U.cs", user)],
        (OLD, ""),
        ("", "    void F(C c) { c.Old(); }\n"),
    );
}

#[test]
fn a_member_in_an_if_is_not_removed() {
    let conditional =
        "#if NET8_0\n    public void Old() { }\n#else\n    public void Old() { }\n#endif\n";
    let text = "class C\n{\n{O}    int k;\n{T}}\n";
    silent(
        "wrapped",
        &[("C.cs", text)],
        (OLD, conditional),
        ("", "    void F() { Old(); }\n"),
    );
    // Another file of the merge has it in a branch.
    let [base, ours, theirs, merged] =
        sides(text, (OLD, ""), ("", "    void F() { this.Old(); }\n"));
    let ext =
        "static class E\n{\n#if NET8_0\n    public static void Old(this C c) { }\n#endif\n}\n";
    let found = check(&[
        ("C.cs", [&base, &ours, &theirs, &merged]),
        ("E.cs", ["", ext, "", ext]),
    ]);
    assert_eq!(found, []);
}

#[test]
fn an_extension_the_other_side_adds_may_take_the_call() {
    let text = "class C\n{\n{O}    int k;\n{T}}\n";
    let [base, ours, theirs, merged] =
        sides(text, (OLD, ""), ("", "    void F() { this.Old(); }\n"));
    for ext in [
        "static class E\n{\n#if NET8_0\n    public static void Old(this C c) { }\n#endif\n}\n",
        "static class E\n{\n    extension(C c)\n    {\n        public void Old() { }\n    }\n}\n",
    ] {
        let found = check(&[
            ("C.cs", [&base, &ours, &theirs, &merged]),
            ("E.cs", ["", "", ext, ext]),
        ]);
        assert_eq!(found, [], "{ext}");
    }
}

#[test]
fn a_member_of_object_is_always_there() {
    let old = "    public override string ToString() => \"\";\n";
    silent_in(
        "ToString",
        "public class C",
        old,
        "string F() => ToString();",
    );
}

// ---- Definitions added twice ----------------------------------------------

const TWO: &str = "class C\n{\n{O}    int k;\n    int l;\n{T}}\n";

#[test]
fn the_same_method_added_twice_is_found() {
    for (name, one, two, symbol) in [
        ("same", "void F(int a) { }", "void F(int a) { }", "C.F"),
        (
            "other body",
            "void F(int a) { }",
            "void F(int b) { G(); }",
            "C.F",
        ),
        (
            "spacing",
            "void F(Map<int, A> a) { }",
            "void F(Map<int,A> b) { }",
            "C.F",
        ),
        ("property", "int P => 1;", "int P { get; set; }", "C.P"),
        ("field and property", "int P;", "int P => 2;", "C.P"),
        ("constructor", "C(int a) { }", "C(int b) { G(); }", "C.C"),
        ("type", "class D { int a; }", "class D { int a; }", "C.D"),
    ] {
        finds(
            name,
            &[("C.cs", TWO)],
            ("", &format!("    {one}\n")),
            ("", &format!("    {two}\n")),
            (FindingKind::DuplicateDefinition, symbol, "C.cs"),
        );
    }
}

#[test]
fn two_definitions_that_may_stand_side_by_side_are_fine() {
    for (name, one, two) in [
        ("overloads", "void F(int a) { }", "void F(string a) { }"),
        ("by count", "void F() { }", "void F(int a = 0) { }"),
        ("params", "void F(int a) { }", "void F(params int[] a) { }"),
        ("by reference", "void F(int a) { }", "void F(ref int a) { }"),
        ("generic", "void F<T>(int a) { }", "void F(int a) { }"),
        (
            "constraints",
            "void F<T>(T? a) where T : class { }",
            "void F<T>(T? a) where T : struct { }",
        ),
        ("constructors", "C() { }", "static C() { }"),
        ("constructor overloads", "C(int a) { }", "C(string a) { }"),
        (
            "indexers",
            "int this[int i] => i;",
            "int this[string s] => 1;",
        ),
        (
            "operators",
            "public static C operator +(C a, C b) => a;",
            "public static C operator +(C a, int b) => a;",
        ),
        (
            "conversions",
            "public static implicit operator int(C a) => 1;",
            "public static implicit operator string(C a) => \"\";",
        ),
        ("explicit", "void IA.F() { }", "void IB.F() { }"),
        ("explicit and own", "void IA.F() { }", "public void F() { }"),
        (
            "partial method",
            "partial void F();",
            "partial void F() { }",
        ),
        (
            "partial type",
            "partial class D { int a; }",
            "partial class D { int b; }",
        ),
        (
            "generic type",
            "class D { int a; }",
            "class D<T> { int a; }",
        ),
        (
            "regions",
            "#region R\n    int a;\n    #endregion",
            "#region R\n    int b;\n    #endregion",
        ),
        (
            "pragma",
            "#pragma warning disable 1\n    int a;",
            "#pragma warning disable 1\n    int b;",
        ),
    ] {
        silent(
            name,
            &[("C.cs", TWO)],
            ("", &format!("    {one}\n")),
            ("", &format!("    {two}\n")),
        );
    }
}

#[test]
fn types_in_two_namespaces_or_halves_are_no_duplicates() {
    let text = "namespace A\n{\n{O}}\n\nnamespace B\n{\n{T}}\n";
    let ty = "    class C\n    {\n        void F() { }\n    }\n";
    silent("namespaces", &[("C.cs", text)], ("", ty), ("", ty));
    let text = "{O}class K\n{\n    int k;\n}\n\n{T}";
    let half = |f: &str| format!("partial class C\n{{\n    void {f}() {{ }}\n}}\n\n");
    silent(
        "halves",
        &[("C.cs", text)],
        ("", &half("F")),
        ("", &half("G")),
    );
    let block = |f: &str| format!("namespace N\n{{\n    class {f}\n    {{\n    }}\n}}\n\n");
    silent(
        "blocks",
        &[("C.cs", text)],
        ("", &block("F")),
        ("", &block("G")),
    );
    // The two halves in one file still can't both have the member.
    let text = "partial class C\n{\n{O}    int k;\n}\n\npartial class C\n{\n{T}    int l;\n}\n";
    let f = "    void F() { }\n";
    finds(
        "one member in two halves",
        &[("C.cs", text)],
        ("", f),
        ("", f),
        (FindingKind::DuplicateDefinition, "C.F", "C.cs"),
    );
}

#[test]
fn the_same_member_in_two_branches_is_no_duplicate() {
    let text = "class C\n{\n#if NET8_0\n{O}    int a;\n#else\n{T}    int b;\n#endif\n}\n";
    let f = "    void F() { }\n";
    silent("in a type", &[("C.cs", text)], ("", f), ("", f));
    let text = "#if NET8_0\n{O}#else\n{T}#endif\n\nclass K\n{\n    int k;\n}\n";
    let ty = "class C\n{\n    void F() { }\n}\n";
    silent("types", &[("C.cs", text)], ("", ty), ("", ty));
}

// ---- Number of arguments ---------------------------------------------------

/// `C.F` with parameters that ours changes, and a call in `U` that theirs adds.
const CALLED: &str = "namespace N;\n\npublic class C\n{\n    public int F({O}) => 1;\n}\n\npublic class U\n{\n    int k;\n{T}}\n";

#[test]
fn a_call_without_the_new_parameter_is_found() {
    for (name, before, after, member) in [
        ("added", "int a", "int a, int b", "int G(C c) => c.F(1);"),
        ("first", "", "int a", "int G(C c) => c.F();"),
        (
            "removed",
            "int a, int b",
            "int a",
            "int G(C c) => c.F(1, 2);",
        ),
        (
            "after optional",
            "int a",
            "int a, int b, int d = 0",
            "int G(C c) => c.F(1);",
        ),
        (
            "new object",
            "int a",
            "int a, int b",
            "int G() => new C().F(1);",
        ),
    ] {
        finds(
            name,
            &[("C.cs", CALLED)],
            (before, after),
            ("", &format!("    {member}\n")),
            (FindingKind::ArityMismatch, "F", "C.cs"),
        );
    }
}

#[test]
fn a_bare_static_or_constructor_call_without_the_new_parameter_is_found() {
    let bare = "class C\n{\n    int F({O}) => 1;\n    int k;\n{T}}\n";
    let any = "    int G() => F(Make());\n";
    let at = |symbol| (FindingKind::ArityMismatch, symbol, "C.cs");
    let change = ("int a", "int a, string b");
    finds("bare", &[("C.cs", bare)], change, ("", any), at("F"));
    let user = "\nclass U\n{\n    int k;\n{T}}\n";
    let text = format!("static class C\n{{\n    public static int F({{O}}) => 1;\n}}\n{user}");
    let call = "    int G() => C.F(Make());\n";
    finds("static", &[("C.cs", &text)], change, ("", call), at("F"));
    let new = "    object G() => new C(Make());\n";
    let text = format!("class C\n{{\n    public C({{O}}) {{ }}\n}}\n{user}");
    finds(
        "constructor",
        &[("C.cs", &text)],
        change,
        ("", new),
        at("C"),
    );
    let text = format!("class C({{O}})\n{{\n    int k;\n}}\n{user}");
    finds("primary", &[("C.cs", &text)], change, ("", new), at("C"));
    let text = format!("record C({{O}});\n{user}");
    finds("record", &[("C.cs", &text)], change, ("", new), at("C"));
}

#[test]
fn a_call_that_still_fits_is_fine() {
    for (name, before, after, member) in [
        (
            "optional",
            "int a",
            "int a, int b = 0",
            "int G(C c) => c.F(1);",
        ),
        (
            "params",
            "int a",
            "int a, params int[] b",
            "int G(C c) => c.F(1);",
        ),
        (
            "params many",
            "int a, int b",
            "params int[] a",
            "int G(C c) => c.F(1, 2);",
        ),
        (
            "named",
            "int a, int b",
            "int a, int c, int b = 1",
            "int G(C c) => c.F(b: 2, a: 1);",
        ),
        (
            "other type",
            "int a",
            "int a, int b",
            "int G(Other c) => c.F(1);",
        ),
        (
            "unknown value",
            "int a",
            "int a, int b",
            "int G() => Make().F(1);",
        ),
        // `static int F(this C c, string s)` may be outside the merge.
        (
            "extension",
            "int a",
            "int a, int b",
            "int G(C c) => c.F(\"x\");",
        ),
        (
            "two variables",
            "int a",
            "int a, int b",
            "int G(C c) => c.F(1); int H(D c) => 1;",
        ),
        (
            "nameof",
            "int a",
            "int a, int b",
            "string G() => nameof(C.F);",
        ),
        (
            "method group",
            "int a",
            "int a, int b",
            "object G(C c) => Make(c.F);",
        ),
    ] {
        silent(
            name,
            &[("C.cs", CALLED)],
            (before, after),
            ("", &format!("    {member}\n")),
        );
    }
}

#[test]
fn an_overload_may_take_the_call() {
    let text = "class C\n{\n    int F({O}) => 1;\n    int F(string s) => 2;\n    int k;\n{T}}\n";
    let change = ("int a, int b", "int a, int b, int c");
    silent(
        "another",
        &[("C.cs", text)],
        change,
        ("", "    int G() => F(\"a\");\n"),
    );
    // The old form stays beside the new one.
    let text = "class C\n{\n{O}    int k;\n{T}}\n";
    let one = "    int F(int a) => 1;\n";
    let two = "    int F(int a) => 1;\n    int F(int a, int b) => 1;\n";
    silent(
        "added",
        &[("C.cs", text)],
        (one, two),
        ("", "    int G() => F(1);\n"),
    );
}

#[test]
fn an_extension_method_takes_one_argument_less() {
    let text = "static class E\n{\n    public static int F(this C c{O}) => 1;\n}\n\nclass C\n{\n    int k;\n{T}}\n";
    for call in ["this.F()", "new C().F()", "E.F(this)", "F()"] {
        let member = format!("    int G() => {call};\n");
        silent(call, &[("C.cs", text)], ("", ", int a = 0"), ("", &member));
    }
    // The type's own method and an extension of the same name.
    let text = "static class E\n{\n    public static int F(this C c, int a) => 1;\n}\n\nclass C\n{\n    public int F({O}) => 1;\n    int k;\n{T}}\n";
    silent(
        "beside",
        &[("C.cs", text)],
        ("int a", "int a, int b"),
        ("", "    int G() => this.F(1);\n"),
    );
}

#[test]
fn an_overload_outside_of_the_declaration_may_take_the_call() {
    for class in [
        "partial class C",
        "class C : Base",
        "record C(int A) : Base(A)",
    ] {
        let text = format!("{class}\n{{\n    int F({{O}}) => 1;\n    int k;\n{{T}}}}\n");
        silent(
            class,
            &[("C.cs", &text)],
            ("int a", "int a, int b"),
            ("", "    int G() => F(1);\n"),
        );
    }
    // A record can always be copied.
    let text = "record R({O})\n{\n    int k;\n{T}}\n";
    silent(
        "copy",
        &[("C.cs", text)],
        ("int A", "int A, int B"),
        ("", "    R Copy(R r) => new R(r);\n"),
    );
}

#[test]
fn one_method_in_two_branches_has_no_number_of_arguments() {
    let text = "class C\n{\n#if NET8_0\n    int F({O}) => 1;\n#else\n    int F(int a) => 1;\n#endif\n    int k;\n{T}}\n";
    silent(
        "branches",
        &[("C.cs", text)],
        ("int a", "int a, int b"),
        ("", "    int G() => F(1);\n"),
    );
}

#[test]
fn equal_type_names_have_their_own_methods() {
    let text = "namespace A\n{\n    class C\n    {\n        public int F({O}) => 1;\n    }\n}\n\nnamespace B\n{\n    class U\n    {\n        int k;\n{T}    }\n}\n";
    silent(
        "namespaces",
        &[("C.cs", text)],
        ("int a", "int a, int b"),
        ("", "        int G(C c) => c.F(1);\n"),
    );
}

#[test]
fn another_type_of_the_name_has_its_own_methods() {
    for (name, user) in [
        (
            "nested",
            "class U\n{\n    class C { public int F(int a) => 1; }\n{T}}\n",
        ),
        ("type parameter", "class U<C> where C : Other\n{\n{T}}\n"),
    ] {
        let text = format!("class C\n{{\n    public int F({{O}}) => 1;\n}}\n\n{user}");
        silent(
            name,
            &[("C.cs", &text)],
            ("int a", "int a, int b"),
            ("", "    int G(C c) => c.F(1);\n"),
        );
    }
}

#[test]
fn a_call_that_never_fitted_shows_an_extension_outside_the_merge() {
    let text = CALLED.replace("int k;", "int H(C c) => c.F(1, 2, 3);");
    silent(
        "extension",
        &[("C.cs", &text)],
        ("int a", "int a, int b"),
        ("", "    int G(C c) => c.F(1);\n"),
    );
}

// ---- Edits by both sides ---------------------------------------------------

#[test]
fn a_method_both_sides_edited_is_found() {
    let text = "class C\n{\n    int F()\n    {\n        A({O});\n        B();\n        D({T});\n    }\n    int k;\n}\n";
    let edited = |symbol| (FindingKind::BothEdited, symbol, "C.cs");
    finds(
        "method",
        &[("C.cs", text)],
        ("1", "2"),
        ("1", "2"),
        edited("C.F"),
    );
    let text = text.replace("int k;", "int F(int a) => a;");
    finds(
        "overload",
        &[("C.cs", &text)],
        ("1", "2"),
        ("1", "2"),
        edited("C.F"),
    );
}

#[test]
fn edits_of_two_things_are_not_edits_of_one() {
    // Ours adds an overload before the one theirs edits, or edits another.
    let text = "class C\n{\n{O}    int F(string s)\n    {\n        return A({T});\n    }\n}\n";
    for (before, after) in [
        ("", "    int F(int a)\n    {\n        return A(1);\n    }\n"),
        ("    int F(int a) => 1;\n", "    int F(int a) => 2;\n"),
        ("    int F(int a) => 1;\n", ""),
    ] {
        silent(after, &[("C.cs", text)], (before, after), ("1", "2"));
    }
    // Two members of a type that an `#if` keeps whole.
    let text =
        "class C\n{\n#if NET8_0\n    int F() => {O};\n#else\n    int F() => {T};\n#endif\n}\n";
    silent("branches", &[("C.cs", text)], ("1", "2"), ("1", "2"));
    let text = "using System;\n\nA({O});\nB();\nC();\nD({T});\n";
    silent("statements", &[("C.cs", text)], ("1", "2"), ("1", "2"));
}
