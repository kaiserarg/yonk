//! A method that makes the trait `T` not dyn compatible, which one side adds,
//! and a `dyn T` that the other side adds (bead yonk-1lp83.332).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that adds the method,
/// on the side that adds the use, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    adding: String,
    using: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, adding: &str, using: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(adding, using);
    assert_eq!(merged, merge(using, adding), "{path}");
    File {
        path,
        base: base.into(),
        adding: adding.into(),
        using: using.into(),
        merged,
    }
}

/// A file no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

const MAIN: &str = "mod a;
mod u;
fn main() {}
";
const A: &str = "pub trait T {
    fn n(&self) -> u32;
}
";
const OLD: &str = "pub fn z() {}
";
const EACH: &str = "fn each<F: Fn(u32)>(&self, f: F) {
        f(self.n())
    }";
const MAKE: &str = "fn make() -> u32 {
        1
    }";
const REF: &str = "pub fn g(t: &dyn crate::a::T) -> u32 {
    t.n()
}";
const BOX: &str = "pub fn g(t: Box<dyn crate::a::T>) -> u32 {
    t.n()
}";
const GENERIC: &str = "is generic";
const NO_SELF: &str = "takes no `self`";
const RETURNS: &str = "returns `Self`";

/// `text` with `old` replaced by `new`, which must change it.
fn swap(text: &str, old: &str, new: &str) -> String {
    assert!(text.contains(old), "{old:?} is not in\n{text}");
    text.replace(old, new)
}

/// The trait `a` with `item` as its last one.
fn plus(a: &str, item: &str) -> String {
    let (head, tail) = a.rsplit_once("}\n").unwrap();
    format!("{head}    {item}\n}}\n{tail}")
}

/// The bead's files: `item` is added to the trait `a`, and `user` to `src/u.rs`.
fn on(a: &str, item: &str, user: &str) -> Vec<File> {
    vec![
        same("src/main.rs", MAIN),
        file("src/a.rs", a, &plus(a, item), a),
        file("src/u.rs", OLD, OLD, &format!("{OLD}\n{user}\n")),
    ]
}

fn files(item: &str, user: &str) -> Vec<File> {
    on(A, item, user)
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.adding, &f.using),
        MergeSide::Theirs => (&f.using, &f.adding),
    }
}

/// Every finding, of any kind, when `side` adds the method.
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

fn assert_parses(name: &str, files: &[File]) {
    let rust = Language::from_path(Path::new("x.rs")).unwrap();
    for f in files {
        for src in [&f.base, &f.adding, &f.using, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, at `path` and `line`, in both side orders.
fn assert_found_at(name: &str, files: &[File], what: (&str, &str), at: (&str, usize)) {
    assert_parses(name, files);
    let (method, reason) = what;
    let (path, line) = at;
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            // `yonk check` exits 2 on any kind but `BothEdited`.
            kind: FindingKind::BrokenReference,
            symbol: "T".into(),
            side: Some(side),
            message: format!(
                "{s} added `T::{method}`, which {reason}, so `T` is not dyn compatible, but {o} \
                 added a use of `dyn T` (line {line})"
            ),
        };
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn assert_found(name: &str, files: &[File], what: (&str, &str), line: usize) {
    assert_found_at(name, files, what, ("src/u.rs", line));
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
    assert_found("rs-dyn-safe", &files(EACH, REF), ("each", GENERIC), 3);
    assert_found("rs-dyn-box", &files(MAKE, BOX), ("make", NO_SELF), 3);
}

#[test]
fn each_kind_of_breaking_method_is_reported() {
    for (item, reason) in [
        ("fn m(&self, f: impl Fn(u32)) {}", GENERIC),
        ("fn m<'a, X>(&'a self, x: X) {}", GENERIC),
        ("fn m<F>(&self, f: F) where F: Fn(u32) {}", GENERIC),
        ("unsafe fn m<F>(&self, f: F) {}", GENERIC),
        ("fn m<F>(self: &Self, f: F) {}", GENERIC),
        ("fn m(this: &Self) {}", NO_SELF),
        ("fn m() -> Self;", NO_SELF),
        ("fn m(&self) -> Self;", RETURNS),
        ("#[inline]\n    fn m() {}", NO_SELF),
        ("/// Docs.\n    #[must_use]\n    fn m() -> u32 { 1 }", NO_SELF),
    ] {
        assert_found(item, &files(item, REF), ("m", reason), 3);
    }
}

#[test]
fn the_first_breaking_method_is_named() {
    let two = format!("fn ok(&self) {{}}\n    {MAKE}\n    {EACH}");
    assert_found("two", &files(&two, REF), ("make", NO_SELF), 3);
}

#[test]
fn each_form_of_a_use_is_reported() {
    for (user, line) in [
        ("use crate::a::T;\n\npub fn g(t: &dyn T) {}", 5),
        ("pub struct S {\n    pub t: Box<dyn crate::a::T>,\n}", 4),
        ("#[derive(Default)]\npub struct S(Vec<Box<dyn crate::a::T>>);", 4),
        ("pub enum E {\n    A(Box<dyn crate::a::T>),\n}", 4),
        ("pub fn g(t: Box<dyn crate::a::T + Send>) {}", 3),
        ("pub fn g() -> Box<dyn crate::a::T> {\n    todo!()\n}", 3),
        ("pub fn g() {\n    let _t: Option<&dyn crate::a::T> = None;\n}", 4),
        ("impl dyn crate::a::T {}", 3),
        ("pub fn g(t: &dyn super::a::T) {}", 3),
        ("pub fn g(t: &dyn crate::a::T, u: &dyn crate::a::T) {}", 3),
        ("mod w {\n    use crate::a::T;\n    pub fn g(t: &dyn T) {}\n}", 5),
    ] {
        assert_found(user, &files(MAKE, user), ("make", NO_SELF), line);
    }
}

#[test]
fn a_trait_with_other_fine_items_is_reported() {
    for a in [
        "pub trait T: Send + 'static {\n    type A;\n    fn n(&self) -> Option<Self::A>;\n}\n",
        "pub trait T: std::fmt::Debug {\n    fn n(self: Box<Self>);\n}\n",
        "#[allow(dead_code)]\npub trait T {\n    fn new() -> Self where Self: Sized;\n}\n",
        "pub trait T {\n    fn n(&self, f: &dyn Fn(u32));\n    fn p(self: std::pin::Pin<&mut Self>);\n}\n",
    ] {
        assert_found(a, &on(a, MAKE, "pub fn g(t: &dyn crate::a::T) {}"), ("make", NO_SELF), 3);
    }
}

#[test]
fn a_trait_and_its_use_in_one_file_are_reported() {
    let base = format!("{A}\n{OLD}\npub fn y() {{}}\n");
    let using = format!("{base}\npub fn g(t: &dyn T) {{}}\n");
    let files = [file("src/a.rs", &base, &swap(&base, "u32;\n", "u32;\n    fn m() {}\n"), &using)];
    assert_found_at("one file", &files, ("m", NO_SELF), ("src/a.rs", 10));
}

#[test]
fn each_file_with_a_new_use_is_one_finding() {
    let mut all = files(MAKE, REF);
    all.push(file("src/v.rs", OLD, OLD, &format!("{OLD}\n{BOX}\n")));
    for side in SIDES {
        let found = findings(&all, side);
        let paths: Vec<_> = found.iter().map(|f| f.path.as_deref().unwrap()).collect();
        assert_eq!(paths, ["src/u.rs", "src/v.rs"]);
    }
}

// ---------------------------------------------------------------- Not flagged

#[test]
fn a_method_that_leaves_the_trait_usable_is_not_reported() {
    no_finding(
        [
            "fn m<F: Fn(u32)>(&self, f: F) where Self: Sized {}",
            "fn m<F>(&self, f: F) where F: Fn(u32), Self: Sized {}",
            "fn m(&self, f: impl Fn(u32)) where Self: Sized {}",
            "fn m() where Self: Sized {}",
            "fn m(&self) -> Self where Self: Sized;",
            "fn m<'a>(&'a self, x: &'a u8) -> &'a u8;",
            "fn m<'a, 'b: 'a>(&'a self, x: &'b u8) -> &'a u8;",
            "fn m(self: Box<Self>);",
            "fn m(&self, f: &dyn Fn(u32)) {}",
        ]
        .map(|item| (item, files(item, REF)))
        .into(),
    );
    let a = "pub trait T {\n    type Item;\n    fn n(&self) -> u32;\n}\n";
    let user = "pub fn g(t: &dyn crate::a::T<Item = u8>) {}";
    let item = "fn m(&self) -> Option<Self::Item>;";
    no_finding(vec![("Self::Item", on(a, item, user))]);
    // The same trait and use with a method that breaks it.
    assert_found("Item", &on(a, MAKE, user), ("make", NO_SELF), 3);
}

#[test]
fn an_unclear_method_is_a_miss() {
    no_finding(
        [
            "fn m(&self) -> Vec<Self>;",
            "fn m(&self) -> &Self;",
            "fn m(&self, other: &Self);",
            "fn m<const N: usize>(&self) {}",
            "async fn m(&self) {}",
            "fn m(&self) -> impl Fn(u32);",
            "fn m() where Self: Clone {}",
            "const C: u32 = 1;",
        ]
        .map(|item| (item, files(item, REF)))
        .into(),
    );
}

#[test]
fn a_trait_that_was_already_broken_is_not_reported() {
    let mut cases = vec![("in base", on(&plus(A, EACH), MAKE, REF))];
    let both = plus(A, MAKE);
    let mut with_use = files(MAKE, REF);
    with_use[1] = file("src/a.rs", A, &both, &both);
    cases.push(("on both sides", with_use));
    let a = "pub trait T {\n    fn n(&self) -> u32;\n\n    fn p(&self) {}\n\n    fn q(&self) {}\n}\n";
    let mut own = on(a, MAKE, REF);
    let with_own = swap(a, "u32;\n", "u32;\n    fn own<X>(&self, x: X) {}\n");
    own[1] = file("src/a.rs", a, &plus(a, MAKE), &with_own);
    cases.push(("another on the side with the use", own));
    let changed = [file("src/a.rs", A, &swap(A, "fn n(&self)", "fn n()"), A)];
    let mut method = files(MAKE, REF);
    method.splice(1..2, changed);
    cases.push(("a changed method is a miss", method));
    no_finding(cases);
}

#[test]
fn a_use_that_was_already_broken_is_not_reported() {
    let old = format!("{OLD}\n{REF}\n");
    let mut cases = Vec::new();
    for (name, v) in [
        ("dyn in base", same("src/u.rs", &old)),
        (
            "another dyn in base",
            file("src/u.rs", &old, &old, &format!("{old}\n{}\n", swap(BOX, "g(", "h("))),
        ),
        (
            "dyn on both sides",
            file("src/u.rs", OLD, &old, &old),
        ),
    ] {
        let mut all = files(MAKE, REF);
        all[2] = v;
        cases.push((name, all));
    }
    for (name, text) in [
        ("dyn on the method's side", "pub fn h(t: &dyn crate::a::T) {}\n"),
        ("dyn Send + T there", "pub fn h(t: &(dyn Send + crate::a::T)) {}\n"),
        ("in a macro there", "pub fn h() {\n    w!(Box<dyn crate::a::T>);\n}\n"),
    ] {
        let mut all = files(MAKE, REF);
        all.push(file("src/v.rs", "", text, ""));
        cases.push((name, all));
    }
    no_finding(cases);
}

#[test]
fn both_changes_on_one_side_are_not_reported() {
    let user = format!("{OLD}\n{REF}\n");
    no_finding(vec![(
        "one side",
        vec![
            same("src/main.rs", MAIN),
            file("src/a.rs", A, &plus(A, MAKE), A),
            file("src/u.rs", OLD, &user, OLD),
        ],
    )]);
}

#[test]
fn an_unclear_trait_is_not_reported() {
    let traits = [
        "#[cfg(unix)]\npub trait T {\n    fn n(&self) -> u32;\n}\n",
        "#[my::attr]\npub trait T {\n    fn n(&self) -> u32;\n}\n",
        "#![cfg(unix)]\npub trait T {\n    fn n(&self) -> u32;\n}\n",
        "pub trait T {\n    m!();\n    fn n(&self) -> u32;\n}\n",
        "pub trait T {\n    const C: u32;\n    fn n(&self) -> u32;\n}\n",
        "pub trait T {\n    type A<'a>;\n    fn n(&self) -> u32;\n}\n",
        "pub trait T: Clone {\n    fn n(&self) -> u32;\n}\n",
        "pub trait T: PartialEq<u32> {\n    fn n(&self) -> u32;\n}\n",
        "pub trait T: AsRef<Self> {\n    fn n(&self) -> u32;\n}\n",
        "pub trait T where Self: Sized {\n    fn n(&self) -> u32;\n}\n",
    ];
    let mut cases: Vec<_> = traits.map(|a| (a, on(a, MAKE, REF))).into();
    for item in [
        "#[cfg(unix)]\n    fn m() {}",
        "#[my::attr]\n    fn m() {}",
        "fn m<#[cfg(unix)] F>(&self) {}",
        "fn m(#[cfg(unix)] x: u32) {}",
    ] {
        cases.push((item, files(item, REF)));
    }
    let mut two = files(MAKE, REF);
    two.push(same("src/b.rs", A));
    cases.push(("two traits", two));
    no_finding(cases);
}

#[test]
fn an_unclear_use_is_not_reported() {
    let users = [
        "#[cfg(unix)]\npub fn g(t: &dyn crate::a::T) {}",
        "#[my::attr]\npub fn g(t: &dyn crate::a::T) {}",
        "#[cfg(test)]\nmod tests {\n    fn g(t: &dyn crate::a::T) {}\n}",
        "#[test]\nfn g() {\n    let _t: Option<&dyn crate::a::T> = None;\n}",
        "pub struct S {\n    #[cfg(unix)]\n    pub t: Box<dyn crate::a::T>,\n}",
        "pub fn g() {\n    #[cfg(unix)]\n    let _t: Option<&dyn crate::a::T> = None;\n}",
        "pub fn g(#[cfg(unix)] t: &dyn crate::a::T) {}",
        "pub fn g() {\n    match 1 {\n        #[cfg(unix)]\n        1 => drop(None::<&dyn crate::a::T>),\n        _ => {}\n    }\n}",
        "pub fn g(t: &dyn other::T) {}",
        "pub fn g(t: &dyn T) {}",
        "use other::T;\n\npub fn g(t: &dyn T) {}",
        "pub type X = dyn crate::a::T;",
        "pub type X = Box<dyn crate::a::T>;",
        "pub fn g(f: impl Fn(&dyn crate::a::T)) {}",
        "pub fn g() {\n    w!(Box<dyn crate::a::T>);\n}",
        "// dyn T",
        "pub const X: &str = \"é dyn T é\";",
    ];
    no_finding(users.map(|u| (u, files(MAKE, u))).into());
}

#[test]
fn a_file_under_a_cfg_is_not_reported() {
    let mut cases = Vec::new();
    for main in [
        swap(MAIN, "mod u;", "#[cfg(unix)]\nmod u;"),
        swap(MAIN, "mod a;", "#[cfg(unix)]\nmod a;"),
        swap(MAIN, "mod u;", "cfg_if! {\n    if #[cfg(unix)] {\n        mod u;\n    }\n}"),
        swap(MAIN, "mod u;", "#[path = \"w.rs\"]\nmod u;"),
    ] {
        let mut all = files(MAKE, REF);
        all[0] = same("src/main.rs", &main);
        cases.push(("cfg on a mod line", all));
    }
    no_finding(cases);
    let mut all = files(MAKE, REF);
    all[0] = same("src/main.rs", &format!("{MAIN}\n#[cfg(test)]\nmod tests;\n"));
    assert_found("another mod", &all, ("make", NO_SELF), 3);
}

#[test]
fn text_beyond_ascii_is_no_problem() {
    let user = "/* é */ pub fn é(ü: &dyn crate::a::T, x: Box<dyn É>) {} // dyn é";
    assert_found("non-ASCII", &files(MAKE, user), ("make", NO_SELF), 3);
}
