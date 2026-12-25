//! A trait one side removes from the derives of a Rust struct, and a use of it
//! the other side adds as `self.p.clone()`, `return p.clone();` or `P::default`
//! as a value (bead yonk-1lp83.167), or as `{:?}`, `==` or a second use by value
//! (bead yonk-1lp83.192).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that removes the
/// derive, on the side that adds the use, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    removing: String,
    using: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, removing: &str, using: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(removing, using);
    assert_eq!(merged, merge(using, removing), "{path}");
    File {
        path,
        base: base.into(),
        removing: removing.into(),
        using: using.into(),
        merged,
    }
}

/// A file no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// A file the using side adds.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

const STRUCT: &str = "#[derive(Clone, Default)]
pub struct P {
    pub n: i32,
}
";
const OLD: &str = "pub fn u() -> i32 {
    0
}
";
const FIELD: &str = "use crate::a::P;

pub struct H {
    pub p: P,
}

impl H {
    pub fn u(&self) -> P {
        self.p.clone()
    }
}
";
const RETURN: &str = "use crate::a::P;

pub fn u(p: &P) -> P {
    return p.clone();
}
";
const VALUE: &str = "use crate::a::P;

pub fn u(p: Option<P>) -> P {
    p.unwrap_or_else(P::default)
}
";
const CLONE: &str = "a call of `.clone()` on a value of type `P`";
const DEFAULT: &str = "`P::default` as a value";
/// Each new use, the trait it needs, and its description.
const USES: [(&str, &str, &str); 3] = [
    (FIELD, "Clone", CLONE),
    (RETURN, "Clone", CLONE),
    (VALUE, "Default", DEFAULT),
];

/// `text` without `t` in its first derive.
fn without(text: &str, t: &str) -> String {
    let other = if t == "Clone" { "Default" } else { "Clone" };
    assert!(text.contains("Clone, Default"), "{text}");
    text.replacen("Clone, Default", other, 1)
}

/// `src/a.rs`: `base`, whose first struct loses `t`.
fn losing(base: &str, t: &str) -> File {
    file("src/a.rs", base, &without(base, t), base)
}

/// The bead's struct, which loses `t`, and `text` in a new `src/u.rs`.
fn used(text: &str, t: &str) -> Vec<File> {
    vec![losing(STRUCT, t), new("src/u.rs", text)]
}

/// `text` with `old` replaced by `new`, which must change it.
fn swap(text: &str, old: &str, new: &str) -> String {
    assert!(text.contains(old), "{old:?} is not in\n{text}");
    text.replace(old, new)
}

/// [`FIELD`] with `old` replaced by `new`.
fn field(old: &str, new: &str) -> Vec<File> {
    used(&swap(FIELD, old, new), "Clone")
}

/// `item` after an import of `P`, which loses `t`.
fn importing(item: &str, t: &str) -> Vec<File> {
    used(&format!("use crate::a::P;\n\n{item}"), t)
}

/// Each of [`USES`], with `rest` below the struct in every version.
fn beside(rest: &str) -> Vec<(&'static str, Vec<File>)> {
    let a = format!("{STRUCT}\n{rest}");
    USES.map(|(user, t, _)| (user, vec![losing(&a, t), new("src/u.rs", user)]))
        .into()
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.removing, &f.using),
        MergeSide::Theirs => (&f.using, &f.removing),
    }
}

/// Every finding, of any kind, when `side` removes the derive.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = sides(f, side);
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged: &f.merged,
            }
        })
        .collect();
    check_merge(&versions)
}

fn finding(side: MergeSide, t: &str, what: &str) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some("src/u.rs".into()),
        // `yonk check` exits 2 on any kind but `BothEdited`.
        kind: FindingKind::BrokenReference,
        symbol: "P".into(),
        side: Some(side),
        message: format!("{s} removed `{t}` from the derives of `P`, but {o} added {what}"),
    }
}

fn rust() -> Language {
    Language::from_path(Path::new("x.rs")).unwrap()
}

fn assert_parses(name: &str, files: &[File]) {
    for f in files {
        for src in [&f.base, &f.removing, &f.using, &f.merged] {
            let parsed = parse_entities(rust(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `src/u.rs`, in both side orders.
fn assert_found(name: &str, files: &[File], t: &str, what: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let want = finding(side, t, what);
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_parses(name, &files);
        for side in SIDES {
            assert_eq!(findings(&files, side), [], "{name} ({side:?})");
        }
    }
}

// ---------------------------------------------------------------- Found

#[test]
fn the_beads_cases_are_reported_once() {
    for (user, t, what) in USES {
        let files = [
            same("src/lib.rs", "pub mod a;\npub mod u;\n"),
            losing(STRUCT, t),
            file("src/u.rs", OLD, OLD, user),
        ];
        assert_found(user, &files, t, what);
        assert_eq!(
            findings(&files, MergeSide::Ours)[0].message,
            format!("ours removed `{t}` from the derives of `P`, but theirs added {what}")
        );
    }
}

#[test]
fn every_clear_clone_of_a_field_is_reported() {
    let module = |text: &str| format!("mod m {{\n{text}}}\n");
    for (name, text) in [
        (
            "let",
            swap(
                FIELD,
                "-> P {\n        self.p.clone()\n",
                "{\n        let r: P = self.p.clone();\n        drop(r);\n",
            ),
        ),
        ("return", swap(FIELD, "self.p.clone()", "return self.p.clone();")),
        ("mutable", swap(FIELD, "&self", "&mut self")),
        ("by value", swap(FIELD, "&self", "self")),
        ("trait impl", swap(FIELD, "impl H", "impl T for H")),
        ("inline module", module(FIELD)),
        ("doc comment", swap(FIELD, "    pub p", "    /// The P.\n    pub p")),
        ("derive on H", swap(FIELD, "pub struct", "#[derive(Debug)]\npub struct")),
        ("raw name", swap(FIELD, "self.p", "self.r#p")),
        ("other fields", swap(FIELD, "    pub p", "    #[skip]\n    n: u8,\n    pub p")),
        (
            "full path",
            "struct H {\n    p: crate::a::P,\n}\n\nimpl H {\n    fn u(&self) -> crate::a::P {\n        self.p.clone()\n    }\n}\n".into(),
        ),
    ] {
        assert_found(name, &used(&text, "Clone"), "Clone", CLONE);
    }
}

#[test]
fn every_clear_return_of_a_clone_is_reported() {
    for (name, item) in [
        ("by value", "fn u(p: P) -> P {\n    return p.clone();\n}\n"),
        ("no semicolon", "fn u(p: &P) -> P {\n    return p.clone()\n}\n"),
        (
            "in an if",
            "fn u(p: &P, b: bool) -> P {\n    if b {\n        return p.clone();\n    }\n    P { n: 1 }\n}\n",
        ),
        (
            "function in a closure",
            "fn f() {\n    g(|| {\n        fn u(p: &P) -> P {\n            return p.clone();\n        }\n    });\n}\n",
        ),
    ] {
        assert_found(name, &importing(item, "Clone"), "Clone", CLONE);
    }
}

#[test]
fn default_in_every_listed_place_is_reported() {
    for (name, item) in [
        (
            "let",
            "fn u() {\n    let f: fn() -> P = P::default;\n    f();\n}\n",
        ),
        ("const", "const F: fn() -> P = P::default;\n"),
        ("static", "static F: fn() -> P = P::default;\n"),
        ("literal", "fn u() -> S {\n    S { f: P::default }\n}\n"),
        ("array", "fn u() -> [fn() -> P; 1] {\n    [P::default]\n}\n"),
        (
            "tuple",
            "fn u() -> (fn() -> P, u8) {\n    (P::default, 1)\n}\n",
        ),
        (
            "reference",
            "fn u() {\n    let f: &dyn Fn() -> P = &P::default;\n}\n",
        ),
        (
            "return",
            "fn u() -> fn() -> P {\n    return P::default;\n}\n",
        ),
    ] {
        assert_found(name, &importing(item, "Default"), "Default", DEFAULT);
    }
    let full = "fn u(p: Option<crate::a::P>) {\n    p.unwrap_or_else(crate::a::P::default);\n}\n";
    assert_found("path", &used(full, "Default"), "Default", DEFAULT);
}

// ---------------------------------------------------------------- Not flagged

#[test]
fn a_field_of_another_type_is_not_reported() {
    no_finding(vec![
        ("&P", field("pub p: P", "pub p: &'static P")),
        ("&P, result too", {
            let text = swap(FIELD, "pub p: P", "pub p: &'static P");
            used(&swap(&text, "-> P", "-> &'static P"), "Clone")
        }),
        ("Rc", field("pub p: P", "pub p: Rc<P>")),
        ("Arc", field("pub p: P", "pub p: Arc<P>")),
        ("Rc, result too", {
            let text = swap(FIELD, "pub p: P", "pub p: Rc<P>");
            used(&swap(&text, "-> P", "-> Rc<P>"), "Clone")
        }),
        ("Option", field("pub p: P", "pub p: Option<P>")),
        ("type parameter", {
            let text = swap(
                FIELD,
                "struct H {\n    pub p: P",
                "struct H<T> {\n    pub p: T",
            );
            used(&swap(&text, "impl H", "impl<T: Clone> H<T>"), "Clone")
        }),
        ("another result", field("-> P", "-> Q")),
        (
            "no result",
            field(
                "-> P {\n        self.p.clone()",
                "{\n        self.p.clone();",
            ),
        ),
    ]);
}

#[test]
fn an_unclear_struct_or_impl_is_not_reported() {
    let twice = format!("{FIELD}\n#[cfg(unix)]\npub struct H;\n");
    let two_fields = "    #[cfg(unix)]\n    pub p: Q,\n    #[cfg(not(unix))]\n    pub p: P";
    let outside = "struct H {\n    p: P,\n}\n\nmod m {\n    use super::H;\n    use crate::a::P;\n\n    impl H {\n        fn u(&self) -> P {\n            self.p.clone()\n        }\n    }\n}\n";
    no_finding(vec![
        ("generic impl", field("impl H", "impl<H> T for H")),
        ("generic struct", field("struct H", "struct H<T = u8>")),
        ("arguments", field("impl H", "impl H<u8>")),
        ("two structs", used(&twice, "Clone")),
        ("field attribute", field("    pub p", "    #[change]\n    pub p")),
        (
            "field attribute, then a comment",
            field("    pub p", "    #[change]\n    // Why.\n    pub p"),
        ),
        ("two fields", field("    pub p: P", two_fields)),
        ("struct attribute", field("pub struct", "#[change]\npub struct")),
        ("struct under cfg", field("pub struct", "#[cfg(unix)]\npub struct")),
        ("Rc<Self>", field("&self", "self: Rc<Self>")),
        ("no such field", field("self.p", "self.q")),
        ("longer", field("self.p", "self.q.p")),
        ("argument", field("clone()", "clone(1)")),
        (
            "tuple field",
            importing(
                "struct H(P);\n\nimpl H {\n    fn u(&self) -> P {\n        self.0.clone()\n    }\n}\n",
                "Clone",
            ),
        ),
        ("struct outside", used(outside, "Clone")),
        (
            "not self",
            importing("struct H {\n    p: P,\n}\n\nfn u(h: &H) -> P {\n    h.p.clone()\n}\n", "Clone"),
        ),
    ]);
}

#[test]
fn a_return_of_something_else_is_not_reported() {
    let clone = |item: &str| importing(item, "Clone");
    no_finding(vec![
        ("reference", clone("fn u(p: &P) -> &P {\n    return p.clone();\n}\n")),
        (
            "closure",
            clone("fn u(p: &P) -> P {\n    f(|| {\n        return p.clone();\n    });\n    P { n: 1 }\n}\n"),
        ),
        (
            "async block",
            clone("fn u(p: &P) -> P {\n    f(async {\n        return p.clone();\n    });\n    P { n: 1 }\n}\n"),
        ),
        (
            "field in a closure",
            field("        self.p.clone()", "        f(|| {\n            return self.p.clone();\n        });\n        P { n: 1 }"),
        ),
        (
            "bound again",
            clone("fn u(p: &P) -> P {\n    let p = make();\n    return p.clone();\n}\n"),
        ),
        ("no result", clone("fn u(p: &P) {\n    return p.clone();\n}\n")),
        ("Rc", clone("fn u(p: Rc<P>) -> Rc<P> {\n    return p.clone();\n}\n")),
    ]);
}

#[test]
fn a_hand_written_impl_is_not_reported() {
    let imps = [
        (
            "Clone",
            "impl Clone for P {\n    fn clone(&self) -> Self {\n        P { n: 1 }\n    }\n}\n",
        ),
        (
            "Default",
            "impl Default for P {\n    fn default() -> Self {\n        P { n: 1 }\n    }\n}\n",
        ),
    ];
    for (user, t, _) in USES {
        let (_, imp) = imps.iter().find(|(of, _)| *of == t).unwrap();
        let own = format!("{}\n{imp}", without(STRUCT, t));
        let third = format!("use crate::a::P;\n\n{imp}");
        no_finding(vec![
            (
                user,
                vec![
                    file("src/a.rs", STRUCT, &own, STRUCT),
                    new("src/u.rs", user),
                ],
            ),
            (
                user,
                [used(user, t), vec![file("src/c.rs", "", &third, "")]].concat(),
            ),
        ]);
    }
}

#[test]
fn a_generic_struct_is_not_reported() {
    let base = "#[derive(Clone, Default)]\npub struct P<T = i32> {\n    pub n: T,\n}\n";
    for (user, t, _) in USES {
        no_finding(vec![(user, vec![losing(base, t), new("src/u.rs", user)])]);
    }
}

#[test]
fn another_function_of_that_name_is_not_reported() {
    for (user, t, _) in USES {
        let function = t.to_lowercase();
        let of_a_trait = format!("pub trait D {{\n    fn {function}(&self) -> P;\n}}\n");
        let inherent = format!(
            "impl P {{\n    pub fn {function}(&self) -> P {{\n        P {{ n: 1 }}\n    }}\n}}\n"
        );
        for rest in [of_a_trait, inherent] {
            let cases = beside(&rest);
            no_finding(cases.into_iter().filter(|(of, _)| *of == user).collect());
        }
    }
}

#[test]
fn a_default_that_is_no_function_is_not_reported() {
    let constant = "impl P {\n    #[allow(non_upper_case_globals)]\n    pub const r#default: fn() -> P = make;\n}\n";
    let variant =
        "#[derive(Clone, Default)]\npub enum P {\n    #[default]\n    A,\n    default,\n}\n";
    let default = |item: &str| importing(item, "Default");
    let (_, value) = beside(constant).pop().unwrap();
    no_finding(vec![
        ("constant", value),
        ("variant", vec![losing(variant, "Default"), new("src/u.rs", VALUE)]),
        (
            "pattern",
            default("fn u(p: P) {\n    match p {\n        P::default => {}\n        _ => {}\n    }\n}\n"),
        ),
        ("longer path", default("fn u() {\n    f(P::default::x);\n}\n")),
        ("import", default("use crate::a::P::default;\n")),
        ("another type", used(&swap(VALUE, "crate::a", "other"), "Default")),
        ("type parameter", used("fn u<P: Default>(p: Option<P>) -> P {\n    p.unwrap_or_else(P::default)\n}\n", "Default")),
    ]);
}

// ---------------------------------------------------------------- Not the merge

#[test]
fn what_the_merge_did_not_break_is_not_reported() {
    for (user, t, _) in USES {
        let gone = without(STRUCT, t);
        let both = file("src/a.rs", STRUCT, &gone, &gone);
        let on_removing = |path| file(path, "", user, "");
        no_finding(vec![
            (
                "all on one side",
                vec![losing(STRUCT, t), on_removing("src/u.rs")],
            ),
            (
                "used there too",
                [used(user, t), vec![on_removing("src/c.rs")]].concat(),
            ),
            (
                "used in base",
                vec![losing(STRUCT, t), same("src/u.rs", user)],
            ),
            (
                "used in base, another added",
                [used(user, t), vec![same("src/c.rs", user)]].concat(),
            ),
            ("both removed it", vec![both, new("src/u.rs", user)]),
            (
                "never derived",
                vec![same("src/a.rs", &gone), new("src/u.rs", user)],
            ),
            (
                "only the use",
                vec![same("src/a.rs", STRUCT), new("src/u.rs", user)],
            ),
            ("only the derive", vec![losing(STRUCT, t)]),
        ]);
    }
}

// ---------------------------------------------------------------- Debug, PartialEq and Copy

const DERIVES: &str = "#[derive(Clone, Copy, Debug, PartialEq)]
pub struct P {
    pub n: i32,
}
";
const DEBUG: &str = "a `{:?}` of a value of type `P`";
const EQ: &str = "a `==` of two values of type `P`";
const COPY: &str = "a second use by value of a value of type `P`";
const DEBUG_USE: &str = "use crate::a::P;

pub fn u(p: &P) {
    println!(\"{:?}\", p);
}
";
const EQ_USE: &str = "use crate::a::P;

pub fn u(p: &P, q: &P) -> bool {
    p == q
}
";
const COPY_USE: &str = "use crate::a::P;

fn t(_p: P) {}

pub fn u(p: P) {
    t(p);
    t(p);
}
";
/// Like [`USES`].
const NEW_USES: [(&str, &str, &str); 3] = [
    (DEBUG_USE, "Debug", DEBUG),
    (EQ_USE, "PartialEq", EQ),
    (COPY_USE, "Copy", COPY),
];

/// `text` without `, t` in its first derive.
fn dropping(text: &str, t: &str) -> String {
    let t = format!(", {t}");
    assert!(text.contains(&t), "{t} is not in\n{text}");
    text.replacen(&t, "", 1)
}

/// `src/a.rs`: `base`, whose first derive loses `t`.
fn drops(base: &str, t: &str) -> File {
    file("src/a.rs", base, &dropping(base, t), base)
}

/// [`DERIVES`], which loses `t`, and `text` in a new `src/u.rs`.
fn with(text: &str, t: &str) -> Vec<File> {
    vec![drops(DERIVES, t), new("src/u.rs", text)]
}

/// [`with`] an import of `P`.
fn item(item: &str, t: &str) -> Vec<File> {
    with(&format!("use crate::a::P;\n\n{item}"), t)
}

/// A function with `parameters` and `body`.
fn body(parameters: &str, body: &str, t: &str) -> Vec<File> {
    item(&format!("fn u({parameters}) {{\n    {body}\n}}\n"), t)
}

#[test]
fn the_beads_smallest_cases_are_reported_once() {
    for (derive, gone, user, t, what) in [
        (
            "#[derive(Debug)]\n",
            "",
            "pub fn u(p: &crate::a::P) { println!(\"{:?}\", p); }\n",
            "Debug",
            DEBUG,
        ),
        (
            "#[derive(PartialEq)]\n",
            "",
            "pub fn u(p: &crate::a::P, q: &crate::a::P) -> bool { p == q }\n",
            "PartialEq",
            EQ,
        ),
        (
            "#[derive(Clone, Copy)]\n",
            "#[derive(Clone)]\n",
            "use crate::a::P;\nfn t(_p: P) {}\npub fn u(p: P) { t(p); t(p); }\n",
            "Copy",
            COPY,
        ),
    ] {
        let [base, gone] = [derive, gone].map(|d| format!("{d}pub struct P;\n"));
        let files = [
            same("src/lib.rs", "pub mod a;\npub mod u;\n"),
            file("src/a.rs", &base, &gone, &base),
            new("src/u.rs", user),
        ];
        assert_found(user, &files, t, what);
    }
}

#[test]
fn every_clear_debug_is_reported() {
    for (parameters, text) in [
        ("p: &P", "print!(\"{:?}\", p);"),
        ("p: &P", "eprint!(\"{:?}\", p);"),
        ("p: &P", "eprintln!(\"{:?}\", p);"),
        ("p: &P", "drop(format!(\"{:?}\", p));"),
        ("p: &P", "drop(format_args!(\"{:?}\", p));"),
        ("p: &P, f: &mut String", "write!(f, \"{:?}\", p).ok();"),
        ("p: &P, f: &mut String", "writeln!(f, \"{:?}\", p).ok();"),
        ("p: &P", "std::println!(\"{:?}\", p);"),
        ("p: &P", "println!(\"{:#?}\", p);"),
        ("p: &P", "println!(\"{0:?}\", p);"),
        ("p: &P", "println!(\"{p:?}\");"),
        ("p: &P", "println!(r#\"{p:?}\"#);"),
        ("p: &P", "println!(\"{x:?}\", x = p);"),
        ("p: &P", "println!(\"{} {:?}\", 1, p);"),
        ("p: &P", "println!(\"{} {:?}\", f(1, 2), p,);"),
        ("p: &P", "println!(\"{{}} {:?}\\n\", p);"),
        ("p: P", "println!(\"{:?}\", &p);"),
        ("p: &mut P", "println!(\"{:?} {:?}\", p, p);"),
        ("", "let p: P = make();\n    println!(\"{:?}\", p);"),
        ("p: P", "f(|| {\n        println!(\"{:?}\", p);\n    });"),
    ] {
        assert_found(text, &body(parameters, text, "Debug"), "Debug", DEBUG);
    }
    let of_enum = "#[derive(Clone, Debug)]\npub enum P {\n    A,\n}\n";
    let files = [drops(of_enum, "Debug"), new("src/u.rs", DEBUG_USE)];
    assert_found("enum", &files, "Debug", DEBUG);
    let tests = "mod m {\n    use super::*;\n    use crate::a::P;\n\n    fn u(p: &P) {\n        println!(\"{:?}\", p);\n    }\n}\n";
    assert_found("super glob", &with(tests, "Debug"), "Debug", DEBUG);
}

#[test]
fn every_clear_comparison_is_reported() {
    let ne = "a `!=` of two values of type `P`";
    for (parameters, text, what) in [
        ("p: &P, q: &P", "f(p != q);", ne),
        ("p: P, q: P", "if p == q {\n        f();\n    }", EQ),
        ("p: &P, q: &mut P", "f(p == q);", EQ),
        ("p: P", "let q: P = make();\n    f(p == q && g());", EQ),
    ] {
        assert_found(
            text,
            &body(parameters, text, "PartialEq"),
            "PartialEq",
            what,
        );
    }
}

#[test]
fn every_clear_second_move_is_reported() {
    for (parameters, text) in [
        ("p: P", "f(p, p);"),
        ("p: P", "f(t(p), p);"),
        ("p: P", "let a = t(p);\n    t(p);"),
        ("p: P", "t(p);\n    g();\n    return t(p);"),
        ("p: P", "return f(p, p);"),
        ("p: P", "x.t(p);\n    S(p).g();"),
        ("", "let p: P = make();\n    t(p);\n    t(p);"),
        ("p: P, c: bool", "if c {\n        t(p);\n        t(p);\n    }"),
        // The two in one branch are not next to each other.
        ("p: P, c: bool", "t(p);\n    if c {\n        t(p);\n    }\n    t(p);"),
    ] {
        assert_found(text, &body(parameters, text, "Copy"), "Copy", COPY);
    }
    // One of the two is old.
    let once = swap(COPY_USE, "    t(p);\n    t(p);\n", "    t(p);\n");
    let files = [
        drops(DERIVES, "Copy"),
        file("src/u.rs", &once, &once, COPY_USE),
    ];
    assert_found("one is old", &files, "Copy", COPY);
}

#[test]
fn a_trait_written_by_hand_is_not_reported() {
    let imps = [
        "impl std::fmt::Debug for P {\n    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {\n        f.write_str(\"P\")\n    }\n}\n",
        "impl PartialEq for P {\n    fn eq(&self, _: &P) -> bool {\n        true\n    }\n}\n",
        "impl Copy for P {}\n",
    ];
    for ((user, t, _), imp) in NEW_USES.into_iter().zip(imps) {
        let own = format!("{}\n{imp}", dropping(DERIVES, t));
        let third = format!("use crate::a::P;\n\n{imp}");
        no_finding(vec![
            (
                user,
                vec![
                    file("src/a.rs", DERIVES, &own, DERIVES),
                    new("src/u.rs", user),
                ],
            ),
            (
                user,
                [with(user, t), vec![file("src/c.rs", "", &third, "")]].concat(),
            ),
        ]);
    }
    // Under another name, in one file or re-exported from another.
    let renamed = [
        (DEBUG_USE, "Debug", imps[0], "std::fmt::Debug"),
        (EQ_USE, "PartialEq", imps[1], "std::cmp::PartialEq"),
        (COPY_USE, "Copy", imps[2], "std::marker::Copy"),
    ];
    for (user, t, imp, path) in renamed {
        let (module, _) = path.rsplit_once("::").unwrap();
        let imp = imp.replace(&format!("{path} for"), &format!("{t} for"));
        let imp = imp.replace(&format!("impl {t} for"), "impl D for");
        assert!(imp.contains("impl D for P"), "{imp}");
        let own = |import: &str| {
            let own = format!("{import}\n\n{}\n{imp}", dropping(DERIVES, t));
            let a = file("src/a.rs", DERIVES, &own, DERIVES);
            vec![a, new("src/u.rs", user)]
        };
        let third = |import: &str| {
            let third = format!("use crate::a::P;\n{import}\n\n{imp}");
            [with(user, t), vec![file("src/c.rs", "", &third, "")]].concat()
        };
        let alias = format!("use {path} as D;");
        let list = format!("use {module}::{{{t} as D}};");
        let exported = file("src/d.rs", "", &format!("pub {alias}\n"), "");
        no_finding(vec![
            (user, own(&alias)),
            (user, own(&list)),
            (user, third(&alias)),
            (user, third(&list)),
            (user, [third("use crate::d::D;"), vec![exported]].concat()),
        ]);
        // Without a name there is nothing to implement it by.
        let unnamed = file("src/c.rs", "", &format!("use {path} as _;\n"), "");
        let files = [with(user, t), vec![unnamed]].concat();
        for side in SIDES {
            assert_eq!(findings(&files, side).len(), 1, "{user} ({side:?})");
        }
    }
    let of_ref = format!("use crate::a::P;\n\n{}", imps[0].replace("for P", "for &P"));
    let derives_eq = DERIVES.replace("PartialEq", "PartialEq, Eq");
    no_finding(vec![
        (
            "impl for &P",
            [
                with(DEBUG_USE, "Debug"),
                vec![file("src/c.rs", "", &of_ref, "")],
            ]
            .concat(),
        ),
        (
            "Eq is still derived",
            vec![drops(&derives_eq, "PartialEq"), new("src/u.rs", EQ_USE)],
        ),
    ]);
}

#[test]
fn a_variable_of_an_unclear_type_is_not_reported() {
    let uses = [
        ("println!(\"{:?}\", p);", "Debug"),
        ("f(p == p);", "PartialEq"),
        ("t(p);\n    t(p);", "Copy"),
    ];
    for (text, t) in uses {
        let local = |before: &str| body("", &format!("{before}\n    {text}"), t);
        let generic = format!("fn u<P: Any>(p: P) {{\n    {text}\n}}\n");
        let cfg = "#[cfg(unix)]\n    p: P, #[cfg(not(unix))] p: Q";
        no_finding(vec![
            ("inferred", local("let p = make();")),
            ("another type", body("p: Q", text, t)),
            ("wrapped", body("p: Option<P>", text, t)),
            ("impl", body("p: impl Any", text, t)),
            ("pattern", body("(p, _): (P, u8)", text, t)),
            (
                "shadowed",
                body("p: P", &format!("let p = make();\n    {text}"), t),
            ),
            (
                "shadowed, both written",
                body("p: P", &format!("let p: Q = make();\n    {text}"), t),
            ),
            (
                "bound in a pattern",
                body(
                    "p: P",
                    &format!("if let Some(p) = make() {{\n    {text}\n    }}"),
                    t,
                ),
            ),
            (
                "closure parameter",
                body("p: P", &format!("f(|p| {{\n    {text}\n    }});"), t),
            ),
            (
                "in another block",
                body("", &format!("{{\n        let p: P = make();\n    }}\n    {text}"), t),
            ),
            (
                "unknown macro",
                body("p: P", &format!("bind!(p);\n    {text}"), t),
            ),
            ("type parameter", with(&generic, t)),
            ("parameter under cfg", body(cfg, text, t)),
            (
                "local under cfg",
                local("#[cfg(unix)]\n    let p: P = make();"),
            ),
            (
                "another crate",
                with(&format!("use other::P;\n\nfn u(p: P) {{\n    {text}\n}}\n"), t),
            ),
        ]);
    }
    let generic = "#[derive(Clone, Copy, Debug, PartialEq)]\npub struct P<T = i32> {\n    pub n: T,\n}\n";
    for (user, t, _) in NEW_USES {
        no_finding(vec![(user, vec![drops(generic, t), new("src/u.rs", user)])]);
    }
}

#[test]
fn a_format_without_debug_of_p_is_not_reported() {
    for (parameters, text) in [
        ("p: &P", "println!(\"{}\", p);"),
        ("p: &P", "println!(\"{{:?}}\");"),
        ("p: &P", "println!(\"{:?} {}\", 1, p);"),
        ("p: &P", "println!(\"{x:?} {}\", p, x = 1);"),
        ("p: &P", "println!(\"{p:?}\", p = 1);"),
        ("p: &P, w: usize", "println!(\"{:1$?}\", p, w);"),
        ("p: &P", "println!(\"{:?}\", p.n);"),
        ("p: &P", "println!(\"{:?}\", f(p));"),
        // The comma in `<..>` separates no arguments.
        ("p: &P", "println!(\"{} {} {:?}\", f::<A, B>(1), p, 2);"),
        ("p: &P", "println!(FORMAT, p);"),
        ("p: &P", "println!();"),
        ("p: &P", "log::println!(\"{:?}\", p);"),
        ("p: &P", "info!(\"{:?}\", p);"),
        ("p: &P", "write!(\"{:?}\", p);"),
        ("p: &P", "#[cfg(unix)]\n    println!(\"{:?}\", p);"),
        (
            "p: &P, n: u8",
            "match n {\n        #[cfg(unix)]\n        1 => println!(\"{:?}\", p),\n        _ => {}\n    }",
        ),
    ] {
        no_finding(vec![(text, body(parameters, text, "Debug"))]);
    }
}

#[test]
fn another_formatting_macro_is_not_reported() {
    let own = "macro_rules! println {\n    ($($t:tt)*) => {};\n}\n";
    let third = |text: &str| [with(DEBUG_USE, "Debug"), vec![same("src/c.rs", text)]].concat();
    no_finding(vec![
        ("own", with(&format!("{own}\n{DEBUG_USE}"), "Debug")),
        ("own, elsewhere", third(own)),
        (
            "imported",
            with(&format!("use defmt::println;\n{DEBUG_USE}"), "Debug"),
        ),
        (
            "glob",
            with(&format!("use defmt::*;\n{DEBUG_USE}"), "Debug"),
        ),
        (
            "glob below",
            with(&format!("{DEBUG_USE}\nuse super::*;\n"), "Debug"),
        ),
        (
            "macro_use crate",
            third("#[macro_use]\nextern crate defmt;\n"),
        ),
        ("macro_use module", third("#[macro_use]\nmod macros;\n")),
    ]);
    for (name, text) in [
        ("std", "#[macro_use]\nextern crate std;\n"),
        ("alloc", "use alloc::{format, vec};\n"),
        ("std glob", "use std::fmt::*;\n"),
    ] {
        assert_found(name, &third(text), "Debug", DEBUG);
    }
    let glob = format!("use std::fmt::*;\n{DEBUG_USE}");
    assert_found("std glob", &with(&glob, "Debug"), "Debug", DEBUG);
}

#[test]
fn a_comparison_of_something_else_is_not_reported() {
    for (parameters, text) in [
        ("p: P, q: Q", "f(p == q);"),
        ("p: &P, q: P", "f(p == q);"),
        ("p: P, q: P", "f(p.n == q.n);"),
        ("p: P, q: P", "f(p < q);"),
        ("p: P", "f(p == make());"),
        ("p: P, q: P", "#[cfg(unix)]\n    f(p == q);"),
    ] {
        no_finding(vec![(text, body(parameters, text, "PartialEq"))]);
    }
}

#[test]
fn a_value_that_is_not_surely_moved_twice_is_not_reported() {
    for (parameters, text) in [
        ("p: P", "t(p);"),
        ("p: P, c: bool", "if c {\n        t(p);\n    } else {\n        t(p);\n    }"),
        (
            "p: P, n: u8",
            "match n {\n        1 => t(p),\n        _ => t(p),\n    }",
        ),
        (
            "p: P, c: bool",
            "if c {\n        t(p);\n        return;\n    }\n    t(p);",
        ),
        ("p: P, c: bool", "t(p);\n    if c {\n        t(p);\n    }"),
        ("p: P", "t(&p);\n    t(&p);"),
        ("p: P", "t(&p);\n    t(p);"),
        ("mut p: P", "t(p);\n    p = make();\n    t(p);"),
        ("p: &P", "t(p);\n    t(p);"),
        ("p: &mut P", "t(p);\n    t(p);"),
        ("p: P", "f(|| t(p));\n    f(|| t(p));"),
        ("p: P, c: bool", "f(c && t(p));\n    f(c || t(p));"),
        (
            "p: P",
            "#[cfg(unix)]\n    t(p);\n    #[cfg(not(unix))]\n    t(p);",
        ),
        ("p: P", "t(p);\n    return;\n    t(p);"),
        ("p: P", "return t(p);\n    t(p);"),
        ("p: P", "t(p);\n    loop {}\n    t(p);"),
        ("p: P", "t(p);\n    std::process::exit(1);\n    t(p);"),
        ("p: P", "t(p);\n    panic!();\n    t(p);"),
        ("p: P", "f(t(p), todo!());\n    t(p);"),
        (
            "p: P",
            "loop {\n        t(p);\n        break;\n        t(p);\n    }",
        ),
        ("p: P", "println!(\"{} {}\", t(p), t(p));"),
        // In two functions.
        ("p: P", "fn v(p: P) {\n        t(p);\n    }\n    t(p);"),
    ] {
        no_finding(vec![(text, body(parameters, text, "Copy"))]);
    }
    let never = "fn fail() -> ! {\n    loop {}\n}\n\nfn u(p: P) {\n    t(p);\n    fail();\n    t(p);\n}\n";
    no_finding(vec![("never returns", item(never, "Copy"))]);
}

#[test]
fn a_new_use_the_merge_did_not_break_is_not_reported() {
    for (user, t, _) in NEW_USES {
        let gone = dropping(DERIVES, t);
        let both = file("src/a.rs", DERIVES, &gone, &gone);
        let on_removing = |path| file(path, "", user, "");
        // Broken on the removing side, but too unclear there to be reported.
        let unclear = format!("{user}\nuse other::*;\n");
        no_finding(vec![
            (
                "all on one side",
                vec![drops(DERIVES, t), on_removing("src/u.rs")],
            ),
            (
                "used there too",
                [with(user, t), vec![on_removing("src/c.rs")]].concat(),
            ),
            (
                "used there too, unclear",
                [with(user, t), vec![same("src/c.rs", &unclear)]].concat(),
            ),
            (
                "used in base",
                vec![drops(DERIVES, t), same("src/u.rs", user)],
            ),
            (
                "used in base, another added",
                [with(user, t), vec![same("src/c.rs", user)]].concat(),
            ),
            ("both removed it", vec![both, new("src/u.rs", user)]),
            (
                "never derived",
                vec![same("src/a.rs", &gone), new("src/u.rs", user)],
            ),
            (
                "only the use",
                vec![same("src/a.rs", DERIVES), new("src/u.rs", user)],
            ),
            ("only the derive", vec![drops(DERIVES, t)]),
        ]);
    }
}
