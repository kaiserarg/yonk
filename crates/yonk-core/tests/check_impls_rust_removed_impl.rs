//! An `impl T for S` that one side removes, and code that needs it which the
//! other side adds: `s.go()`, `w(S)` or `Box::new(S)` as a `Box<dyn T>` (bead
//! yonk-1lp83.399).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that removes the
/// impl, on the side that adds the use, and merged.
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

const LIB: &str = "pub mod a;
pub mod b;
";
const A: &str = "pub trait T {
    fn go(&self) {}
}

pub struct S;

impl T for S {}
";
const IMPL: &str = "\nimpl T for S {}\n";
const OLD: &str = "pub fn z() {}
";
const METHOD: &str = "use crate::a::{S, T};

pub fn z() {}

pub fn y(s: S) {
    s.go()
}
";
const BOUND: &str = "use crate::a::{S, T};

pub fn z() {}

pub fn w(t: impl T) {}

pub fn y() {
    w(S)
}
";
const DYN: &str = "use crate::a::{S, T};

pub fn z() {}

pub fn y() -> Box<dyn T> {
    Box::new(S)
}
";
const GO: &str = "a call of `go` on a value of type `S`";
const W: &str = "a call of `w` with a value of type `S`";
const BOX: &str = "a `Box::new` of a value of type `S` as a `Box<dyn T>`";
/// Each new use and its description.
const USES: [(&str, &str); 3] = [(METHOD, GO), (BOUND, W), (DYN, BOX)];

/// `text` with `old` replaced by `new`, which must change it.
fn swap(text: &str, old: &str, new: &str) -> String {
    assert!(text.contains(old), "{old:?} is not in\n{text}");
    text.replace(old, new)
}

/// The bead's files when `a` loses its impl and `user` becomes `src/b.rs`.
fn used(a: &str, user: &str) -> Vec<File> {
    vec![
        same("src/lib.rs", LIB),
        file("src/a.rs", a, &swap(a, IMPL, ""), a),
        file("src/b.rs", OLD, OLD, user),
    ]
}

/// The bead's files when `src/a.rs` becomes `removing` on one side.
fn removing(removing: &str, user: &str) -> Vec<File> {
    vec![
        same("src/lib.rs", LIB),
        file("src/a.rs", A, removing, A),
        file("src/b.rs", OLD, OLD, user),
    ]
}

/// `files` and one more.
fn with(mut files: Vec<File>, more: File) -> Vec<File> {
    files.push(more);
    files
}

/// Each of [`USES`] in the files that `make` returns for it.
fn each(
    name: &'static str,
    make: impl Fn(&'static str) -> Vec<File>,
) -> Vec<(&'static str, Vec<File>)> {
    USES.map(|(user, _)| (name, make(user))).into()
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.removing, &f.using),
        MergeSide::Theirs => (&f.using, &f.removing),
    }
}

/// Every finding, of any kind, when `side` removes the impl.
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

fn finding(side: MergeSide, what: &str) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some("src/b.rs".into()),
        // `yonk check` exits 2 on any kind but `BothEdited`.
        kind: FindingKind::MissingField,
        symbol: "T".into(),
        side: Some(side),
        message: format!("{s} removed `impl T for S`, but {o} added {what}, which needs it"),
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

/// Exactly one finding, in `src/b.rs`, in both side orders.
fn assert_found(name: &str, files: &[File], what: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let want = finding(side, what);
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
    for (user, what) in USES {
        let files = used(A, user);
        assert_found(user, &files, what);
        assert_eq!(
            findings(&files, MergeSide::Ours)[0].message,
            format!("ours removed `impl T for S`, but theirs added {what}, which needs it")
        );
    }
}

#[test]
fn other_forms_of_a_use_are_reported() {
    for (name, user, what) in [
        ("&S", swap(METHOD, "s: S", "s: &S"), GO),
        ("&mut S", swap(METHOD, "s: S", "s: &mut S"), GO),
        ("mut s", swap(METHOD, "s: S", "mut s: S"), GO),
        ("in a closure", swap(METHOD, "s.go()", "(|| s.go())()"), GO),
        (
            "s used otherwise",
            swap(METHOD, "s.go()", "z2(&s);\n    s.go()"),
            GO,
        ),
        (
            "known attribute",
            swap(METHOD, "pub fn y(s: S)", "#[inline]\npub fn y(s: S)"),
            GO,
        ),
        ("a test", swap(BOUND, "pub fn y", "#[test]\nfn y"), W),
        (
            "second argument",
            swap(&swap(BOUND, "w(t:", "w(n: u8, t:"), "w(S)", "w(1, S)"),
            W,
        ),
        (
            "path",
            swap(BOUND, "    w(S)", "    self::w(crate::a::S)"),
            W,
        ),
        (
            "return",
            swap(DYN, "Box::new(S)", "return Box::new(S);"),
            BOX,
        ),
        (
            "return in a branch",
            swap(DYN, "Box::new(S)", "if true {\n        return Box::new(S);\n    }\n    todo!()"),
            BOX,
        ),
    ] {
        assert_found(name, &used(A, &user), what);
    }
}

#[test]
fn a_tuple_struct_is_reported() {
    let a = swap(A, "struct S;", "struct S(pub u8);");
    for (user, what) in [(BOUND, W), (DYN, BOX)] {
        assert_found(user, &used(&a, &swap(user, "(S)", "(S(1))")), what);
    }
    assert_found("method", &used(&a, METHOD), GO);
}

#[test]
fn an_impl_with_a_body_is_reported_once() {
    let imp = "\nimpl T for S {\n    fn go(&self) {}\n}\n";
    for declared in ["fn go(&self) {}", "fn go(&self);"] {
        let trait_item = format!("pub trait T {{\n    {declared}\n}}\n");
        let base = format!("{trait_item}\npub struct S;\n{imp}");
        for (user, what) in USES {
            let mut files = used(A, user);
            files[1] = file("src/a.rs", &base, &swap(&base, imp, ""), &base);
            assert_parses(declared, &files);
            for side in SIDES {
                let found = findings(&files, side);
                assert_eq!(found, [finding(side, what)], "{declared}\n{user}");
            }
        }
    }
}

#[test]
fn all_uses_in_a_file_are_one_finding() {
    let user = "use crate::a::{S, T};

pub fn z() {}

pub fn w(t: impl T) {}

pub fn x(s: &S) {
    s.go()
}

pub fn y() -> Box<dyn T> {
    w(S);
    Box::new(S)
}
";
    assert_found("all", &used(A, user), GO);
}

#[test]
fn a_function_in_another_file_is_reported() {
    let w = "use crate::a::T;\n\npub fn w(t: impl T) {}\n";
    let user = swap(BOUND, "pub fn w(t: impl T) {}\n\n", "");
    let user = swap(&user, "{S, T};\n", "S;\nuse crate::c::w;\n");
    let files = with(used(A, &user), same("src/c.rs", w));
    assert_found("another file", &files, W);
}

// ---------------------------------------------------------------- Not flagged

#[test]
fn an_impl_that_may_still_be_there_is_not_reported() {
    let gone = swap(A, IMPL, "");
    let below = |text: &str| format!("{gone}\n{text}");
    let moved = "use crate::a::{S, T};\n\nimpl T for S {}\n";
    let mut cases = each("moved to another file", |user| {
        with(removing(&gone, user), file("src/c.rs", "", moved, ""))
    });
    for (name, a) in [
        (
            "moved in the file",
            format!("impl T for S {{}}\n\n{gone}"),
        ),
        ("new derive", swap(&gone, "pub struct", "#[derive(T)]\npub struct")),
        (
            "new derive of std",
            swap(&gone, "pub struct", "#[derive(Debug)]\npub struct"),
        ),
        ("new attribute", swap(&gone, "pub struct", "#[t]\npub struct")),
        ("macro", below("give!(S);\n")),
        ("other macro", below("give_all!();\n")),
        ("blanket impl", below("impl<X> T for X {}\n")),
        (
            "blanket impl with a bound",
            below("impl<X: Copy> T for X {}\n"),
        ),
        ("new marker", below("impl Marker for S {}\n")),
        ("by a cfg", below("#[cfg(unix)]\nimpl T for S {}\n")),
        ("for an alias", below("type R = S;\n\nimpl T for R {}\n")),
        ("include", below("include!(\"x.rs\");\n")),
    ] {
        cases.extend(each(name, |user| removing(&a, user)));
    }
    no_finding(cases);
}

#[test]
fn a_method_that_may_be_another_ones_is_not_reported() {
    let beside = |rest: &str, user: &str| used(&swap(A, IMPL, &format!("{IMPL}\n{rest}")), user);
    let user = |old: &str, new: &str| used(A, &swap(METHOD, old, new));
    no_finding(vec![
        (
            "of S",
            beside("impl S {\n    pub fn go(&self) {}\n}\n", METHOD),
        ),
        (
            "of another trait",
            beside(
                "pub trait U {\n    fn go(&self) {}\n}\n\nimpl U for S {}\n",
                METHOD,
            ),
        ),
        (
            "a macro in S",
            beside("impl S {\n    methods!();\n}\n", METHOD),
        ),
        (
            "Deref",
            beside("impl std::ops::Deref for S {\n    type Target = R;\n}\n", METHOD),
        ),
        ("trait not imported", user("{S, T}", "S")),
        ("another method", user("s.go()", "s.stop()")),
        ("of std", {
            let a = swap(A, "fn go", "fn max");
            used(&a, &swap(METHOD, "s.go", "s.max"))
        }),
        ("no self", {
            used(&swap(A, "go(&self)", "go()"), METHOD)
        }),
        ("another type", user("s: S", "s: R")),
        ("Rc", user("s: S", "s: Rc<S>")),
        ("let", user("s.go()", "let s = r();\n    s.go()")),
        ("closure", user("s.go()", "f(|s| s.go())")),
        (
            "pattern",
            user("s.go()", "if let Some(s) = r() {\n        s.go()\n    }"),
        ),
        ("cfg", user("s.go()", "#[cfg(unix)]\n    s.go();")),
        (
            "match arm",
            user(
                "s.go()",
                "match 1 {\n        #[cfg(unix)]\n        1 => s.go(),\n        _ => {}\n    }",
            ),
        ),
        ("cfg parameter", user("s: S", "#[cfg(unix)] s: S")),
        ("cfg on the function", user("pub fn y", "#[cfg(unix)]\npub fn y")),
    ]);
}

#[test]
fn a_value_that_may_be_something_else_is_not_reported() {
    let bound = |old: &str, new: &str| used(A, &swap(BOUND, old, new));
    let boxed = |old: &str, new: &str| used(A, &swap(DYN, old, new));
    let tuple = swap(A, "struct S;", "struct S(pub u8);");
    no_finding(vec![
        ("local w", bound("    w(S)", "    let w = f();\n    w(S)")),
        ("parameter w", bound("pub fn y()", "pub fn y(w: fn(S))")),
        ("w of another trait", bound("impl T", "impl U")),
        ("two bounds", bound("impl T", "impl T + Send")),
        ("cfg on w", bound("pub fn w", "#[cfg(unix)]\npub fn w")),
        ("two w", {
            let w = "pub fn w(t: u8) {}\n";
            with(used(A, BOUND), same("src/c.rs", w))
        }),
        ("another argument", bound("w(S)", "w(R)")),
        ("in a macro", bound("w(S)", "m!(w(S))")),
        ("tuple constructor", used(&tuple, BOUND)),
        ("tuple constructor in a box", used(&tuple, DYN)),
        ("a constant S", bound("pub fn w", "const S: u8 = 1;\n\npub fn w")),
        (
            "own Box",
            boxed("pub fn z", "pub struct Box<X: ?Sized>(X);\n\npub fn z"),
        ),
        ("another Box", boxed("pub fn z", "use x::Box;\n\npub fn z")),
        ("a box of S", boxed("Box<dyn T>", "Box<S>")),
        ("a box of another trait", boxed("dyn T", "dyn U")),
        (
            "closure",
            boxed("Box::new(S)", "f(|| {\n        return Box::new(S);\n    })"),
        ),
        ("not the result", boxed("Box::new(S)", "Box::new(S);\n    f()")),
    ]);
}

#[test]
fn generic_and_doubtful_declarations_are_not_reported() {
    let mut cases = Vec::new();
    for (name, a) in [
        (
            "generic S",
            swap(&swap(A, "S;", "S<X = u8>(X);"), "for S", "for S<u8>"),
        ),
        ("generic S, plain impl", swap(A, "S;", "S<X = u8>(X);")),
        ("generic T", swap(A, "trait T", "trait T<X = u8>")),
        (
            "cfg on the impl",
            swap(A, "\nimpl", "\n#[cfg(unix)]\nimpl"),
        ),
        ("cfg on S", swap(A, "pub struct", "#[cfg(unix)]\npub struct")),
        ("cfg on T", swap(A, "pub trait", "#[cfg(unix)]\npub trait")),
        ("cfg on the file", format!("#![cfg(unix)]\n\n{A}")),
        ("two impls", format!("{A}\n#[cfg(unix)]\nimpl T for S {{}}\n")),
        ("two S", format!("{A}\nmod m {{\n    pub struct S;\n}}\n")),
        ("two T", format!("{A}\nmod m {{\n    pub trait T {{}}\n}}\n")),
    ] {
        let start = a.find("impl T for S").unwrap();
        let len = a[start..].find('\n').unwrap() + 1;
        let mut gone = a.clone();
        gone.replace_range(start..start + len, "");
        let gone = gone.replace("#[cfg(unix)]\n\n", "\n");
        let gone = gone.strip_suffix("#[cfg(unix)]\n").unwrap_or(&gone);
        cases.extend(each(name, |user| {
            vec![
                same("src/lib.rs", LIB),
                file("src/a.rs", &a, gone, &a),
                file("src/b.rs", OLD, OLD, user),
            ]
        }));
    }
    let module = |cfg: &str| {
        let imp = "use crate::a::{S, T};\n\nimpl T for S {}\n";
        let imp = format!("{cfg}mod m {{\n{imp}}}\n");
        file("src/c.rs", &imp, "", &imp)
    };
    let elsewhere = |cfg| {
        move |user: &str| {
            vec![
                same("src/a.rs", &swap(A, IMPL, "")),
                module(cfg),
                file("src/b.rs", OLD, OLD, user),
            ]
        }
    };
    // The same files are reported without the attribute.
    for (user, what) in USES {
        assert_found("in a module", &elsewhere("")(user), what);
    }
    cases.extend(each("cfg on a module", elsewhere("#[cfg(unix)]\n")));
    cases.extend(each("cfg on the mod line", |user| {
        let mut files = used(A, user);
        files[0] = same("src/lib.rs", "#[cfg(unix)]\npub mod a;\npub mod b;\n");
        files
    }));
    cases.extend(each("cfg on the mod line of the types", |user| {
        let imp = "use crate::a::{S, T};\n\nimpl T for S {}\n";
        vec![
            same("src/lib.rs", "#[cfg(unix)]\npub mod a;\npub mod b;\nmod c;\n"),
            same("src/a.rs", &swap(A, IMPL, "")),
            file("src/b.rs", OLD, OLD, user),
            file("src/c.rs", imp, "", imp),
        ]
    }));
    cases.extend(each("a file that can't be parsed", |user| {
        let broken = "fn ( { give!(S) ";
        with(used(A, user), same("src/c.rs", broken))
    }));
    for (name, files) in cases {
        for side in SIDES {
            assert_eq!(findings(&files, side), [], "{name} ({side:?})");
        }
    }
}

#[test]
fn a_use_or_a_removal_alone_is_not_reported() {
    let gone = swap(A, IMPL, "");
    let mut cases = vec![("removal alone", used(A, OLD))];
    cases.extend(each("use alone", |user| {
        vec![same("src/a.rs", A), file("src/b.rs", OLD, OLD, user)]
    }));
    cases.extend(each("use and removal on one side", |user| {
        vec![
            file("src/a.rs", A, &gone, A),
            file("src/b.rs", OLD, user, OLD),
            file("src/c.rs", "", "", "use crate::a::S;\n"),
        ]
    }));
    cases.extend(each("use in base", |user| {
        vec![
            file("src/a.rs", A, &gone, A),
            file("src/b.rs", user, user, &format!("{user}\npub fn n() {{}}\n")),
        ]
    }));
    cases.extend(each("broken on the removing side", |user| {
        let old = "use crate::a::{S, T};\n\npub fn o(s: &S) {\n    s.go()\n}\n";
        with(used(A, user), same("src/c.rs", old))
    }));
    cases.extend(each("never there", |user| {
        vec![same("src/a.rs", &gone), file("src/b.rs", OLD, OLD, user)]
    }));
    no_finding(cases);
}
