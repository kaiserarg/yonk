//! A Rust module one side makes private, and a path through it that the other
//! side adds to an integration test of the package, `tests/*.rs`:
//! `m::a::f()` (bead yonk-1lp83.275).
use std::cell::RefCell;
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that narrows the
/// module, on the side that adds the use, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    narrowed: String,
    using: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, narrowed: &str, using: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(narrowed, using);
    assert_eq!(merged, merge(using, narrowed), "{path}");
    File {
        path,
        base: base.into(),
        narrowed: narrowed.into(),
        using: using.into(),
        merged,
    }
}

/// A file no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

const MANIFEST: &str =
    "[package]\nname = \"m\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const LIB: &str = "pub mod a;\n";
const PRIVATE: &str = "mod a;\npub use a::f;\n";
const EMPTY: &str = "#[test]\nfn t() {}\n";
const TEST: &str = "tests/t.rs";

/// A merge, and the files it did not change.
#[derive(Clone)]
struct Case {
    files: Vec<File>,
    unchanged: Vec<(&'static str, String)>,
}

/// The files the merge did not change, as `yonk check` gives them: `None` for
/// one that the merge did change. Notes what is read.
struct Repo<'a> {
    case: &'a Case,
    read: RefCell<Vec<String>>,
}

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.read.borrow_mut().extend(paths.iter().cloned());
        let text = |path: &String| {
            if self.case.files.iter().any(|f| f.path == path) {
                return None;
            }
            let mut all = self.case.unchanged.iter();
            all.find(|(p, _)| p == path).map(|(_, text)| text.clone())
        };
        paths.iter().map(text).collect()
    }
}

/// A test with `items` before a function with `statement` as its body.
fn test(items: &str, statement: &str) -> String {
    format!("{items}#[test]\nfn t() {{\n    {statement}\n}}\n")
}

fn lib_made_private() -> File {
    file("src/lib.rs", LIB, PRIVATE, LIB)
}

/// `files`, with the bead's `Cargo.toml` unchanged.
fn case(files: Vec<File>) -> Case {
    Case {
        files,
        unchanged: vec![("Cargo.toml", MANIFEST.into())],
    }
}

/// `pub mod a` made private, and `using` as the new text of the test.
fn used(using: &str) -> Case {
    case(vec![lib_made_private(), file(TEST, EMPTY, EMPTY, using)])
}

/// The bead's case.
fn bead() -> Case {
    used(&test("", "assert_eq!(m::a::f(), 1);"))
}

/// The bead's case with another `Cargo.toml`.
fn manifest(text: &str) -> Case {
    Case {
        unchanged: vec![("Cargo.toml", text.into())],
        ..bead()
    }
}

/// `f` with the versions of every file when `side` narrows the module.
fn with_versions<T>(files: &[File], side: MergeSide, f: impl Fn(&[FileVersions]) -> T) -> T {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.narrowed, &f.using),
                MergeSide::Theirs => (&f.using, &f.narrowed),
            };
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged: &f.merged,
            }
        })
        .collect();
    f(&versions)
}

/// Every finding, of any kind, and the paths read from the repository.
fn checked(case: &Case, side: MergeSide) -> (Vec<Finding>, Vec<String>) {
    let repo = Repo {
        case,
        read: RefCell::default(),
    };
    let found = with_versions(&case.files, side, |v| check_merge_in(v, &repo));
    (found, repo.read.into_inner())
}

fn manifests_read(case: &Case, side: MergeSide) -> usize {
    let read = checked(case, side).1;
    read.iter().filter(|p| p.ends_with("Cargo.toml")).count()
}

fn assert_parses(name: &str, files: &[File]) {
    let rust = Language::from_path(Path::new("x.rs")).unwrap();
    for f in files.iter().filter(|f| f.path.ends_with(".rs")) {
        for src in [&f.base, &f.narrowed, &f.using, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in the test at `path`, for a use of `through`, in both
/// side orders.
fn assert_found_in(name: &str, case: &Case, path: &str, through: &str) {
    assert_parses(name, &case.files);
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            kind: FindingKind::BrokenReference,
            symbol: "a".into(),
            side: Some(side),
            message: format!(
                "{s} made `mod a` private to its crate, but {o} added a use of `{through}` \
                 from outside it"
            ),
        };
        assert_eq!(checked(case, side).0, [want], "{name} ({side:?})");
    }
}

fn assert_found(name: &str, case: &Case) {
    assert_found_in(name, case, TEST, "m::a");
}

fn no_finding(cases: Vec<(&str, Case)>) {
    for (name, case) in cases {
        assert_parses(name, &case.files);
        for side in SIDES {
            assert_eq!(checked(&case, side).0, [], "{name} ({side:?})");
        }
    }
}

// ---------------------------------------------------------------- Found

#[test]
fn the_beads_case_is_reported_once() {
    assert_found("rust-private-mod-tests-dir", &bead());
}

#[test]
fn every_way_to_write_the_path_is_reported() {
    for (items, statement) in [
        ("", "m::a::f();"),
        ("", "::m::a::f();"),
        ("", "let _: m::a::T = m::f();"),
        ("", "println!(\"{}\", m::a::f());"),
        ("use m::a::f;\n\n", "f();"),
        ("use m::a::{f};\n\n", "f();"),
        ("use ::m::a::f;\n\n", "f();"),
        ("use m::a;\n\n", "a::f();"),
        ("use m::a;\n\n", "assert_eq!(a::f(), 1);"),
        ("use m::a::{self};\n\n", "a::f();"),
        ("use m::a as b;\n\n", "b::f();"),
        ("use m;\n\n", "m::a::f();"),
        ("mod inner {\n    pub fn g() {\n        m::a::f();\n    }\n}\n\n", ""),
    ] {
        let text = test(items, statement);
        assert_found(&text, &used(&text));
    }
}

#[test]
fn a_new_test_file_is_reported() {
    let text = test("", "m::a::f();");
    let files = vec![lib_made_private(), file("tests/new.rs", "", "", &text)];
    assert_found_in("new file", &case(files), "tests/new.rs", "m::a");
}

#[test]
fn a_module_limited_to_its_crate_is_reported() {
    let mut limited = bead();
    limited.files[0] = file("src/lib.rs", LIB, "pub(crate) mod a;\npub use a::f;\n", LIB);
    assert_found("pub(crate)", &limited);
}

#[test]
fn a_dash_in_the_package_s_name_is_an_underscore() {
    let mut dashed = used(&test("", "my_lib::a::f();"));
    dashed.unchanged = vec![("Cargo.toml", MANIFEST.replace("\"m\"", "\"my-lib\""))];
    assert_found_in("my-lib", &dashed, TEST, "my_lib::a");
}

#[test]
fn a_package_in_a_directory_has_its_own_manifest() {
    let using = test("", "m::a::f();");
    let member = |test: &'static str| Case {
        files: vec![
            file("crates/x/src/lib.rs", LIB, PRIVATE, LIB),
            file(test, EMPTY, EMPTY, &using),
        ],
        unchanged: vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n".into()),
            ("crates/x/Cargo.toml", MANIFEST.into()),
            ("crates/y/Cargo.toml", MANIFEST.into()),
        ],
    };
    let path = "crates/x/tests/t.rs";
    assert_found_in("member", &member(path), path, "m::a");
    no_finding(vec![
        ("another package's test", member("crates/y/tests/t.rs")),
        ("below tests", member("crates/x/tests/t/main.rs")),
        ("a benchmark", member("crates/x/benches/t.rs")),
    ]);
}

const X: &str = "pub mod a;\npub fn x() {}\n";

/// `pub mod a` in `src/x.rs` made private, with `lib` as the crate's root.
fn nested(lib: &str) -> Case {
    let using = test("", "m::x::a::f();");
    let mut nested = case(vec![
        file("src/x.rs", X, &X.replace("pub mod", "mod"), X),
        file(TEST, EMPTY, EMPTY, &using),
    ]);
    nested.unchanged.push(("src/lib.rs", lib.into()));
    nested
}

/// `case` with its unchanged `src/lib.rs` as a file of the merge.
fn lib_in_merge(mut case: Case, narrowed: &str, using: &str) -> Case {
    let at = case.unchanged.iter().position(|(p, _)| *p == "src/lib.rs");
    let (path, base) = case.unchanged.remove(at.unwrap());
    case.files.push(file(path, &base, narrowed, using));
    case
}

#[test]
fn a_nested_module_is_reported() {
    let lib = "pub mod x;\n";
    let changed = "pub mod x;\n\npub fn y() {}\n";
    let through = "m::x::a";
    assert_found_in("lib.rs unchanged", &nested(lib), TEST, through);
    let both = lib_in_merge(nested(lib), changed, lib);
    assert_found_in("lib.rs in the merge", &both, TEST, through);

    // Inline modules, and one more file on the way.
    let inline = "pub mod x {\n    pub mod a;\n}\n";
    let files = vec![
        file("src/lib.rs", inline, &inline.replace("    pub ", "    "), inline),
        file(TEST, EMPTY, EMPTY, &test("", "m::x::a::f();")),
    ];
    assert_found_in("inline", &case(files), TEST, through);
    for y in ["src/y.rs", "src/y/mod.rs"] {
        let mut deep = case(vec![
            file("src/y/x.rs", X, &X.replace("pub mod", "mod"), X),
            file(TEST, EMPTY, EMPTY, &test("", "m::y::x::a::f();")),
        ]);
        deep.unchanged.push(("src/lib.rs", "pub mod y;\n".into()));
        let without = deep.clone();
        deep.unchanged.push((y, "pub mod x;\n".into()));
        assert_found_in(y, &deep, TEST, "m::y::x::a");
        no_finding(vec![("no file declares x", without)]);
    }
}

// ---------------------------------------------------------------- Left out

#[test]
fn a_library_without_a_certain_name_is_left_out() {
    let with = |more: &str| manifest(&format!("{MANIFEST}{more}"));
    let mut cases = vec![
        ("lib name", with("\n[lib]\nname = \"n\"\n")),
        ("same lib name", with("\n[lib]\nname = \"m\"\n")),
        ("lib path", with("\n[lib]\npath = \"src/a.rs\"\n")),
        ("proc macro", with("\n[lib]\nproc-macro = true\n")),
        ("quoted", with("\n[ \"lib\" ]\n'name' = \"n\"\n")),
        ("after a list", with("\n[lib]\nx = [\n  [\"a\"]\n]\nname = \"n\"\n")),
        ("no autotests", with("autotests = false\n")),
        ("dependency", with("\n[dependencies]\nm = \"1\"\n")),
        ("dependency table", with("\n[dev-dependencies.m]\npath = \"../m\"\n")),
        ("two names", with("name = \"n\"\n")),
        ("top-level key", manifest(&format!("lib.name = \"n\"\n{MANIFEST}"))),
        ("text block", with("description = \"\"\"\nx\"\"\"\n")),
        ("no package", manifest("[workspace]\nmembers = []\n")),
        ("other name", manifest(&MANIFEST.replace("\"m\"", "\"n\""))),
    ];
    let mut unreadable = bead();
    unreadable.unchanged.clear();
    cases.push(("unreadable", unreadable));
    let renamed = MANIFEST.replace("\"m\"", "\"n\"");
    for (narrowed, using) in [(&*renamed, MANIFEST), (MANIFEST, &*renamed)] {
        let mut changed = bead();
        changed.files.push(file("Cargo.toml", MANIFEST, narrowed, using));
        cases.push(("name changed", changed));
    }
    no_finding(cases);
    for side in SIDES {
        let found = with_versions(&bead().files, side, check_merge);
        assert_eq!(found, [], "no repository ({side:?})");
    }
}

#[test]
fn an_ordinary_manifest_is_read() {
    for more in [
        "authors = [\n    \"A # B = [\", # name = \"x\"\n    'C',\n]\n",
        "\n[lib]\ncrate-type = [\"cdylib\", \"rlib\"]\ndoctest = false\n",
        "\n[dependencies]\nserde = { version = \"1\", features = [\"derive\"] }\n",
        "\n[target.'cfg(unix)'.dependencies]\nlibc = \"0.2\"\n",
        "\n[[bin]]\nname = \"m\"\npath = \"src/main.rs\"\n",
    ] {
        assert_found(more, &manifest(&format!("{MANIFEST}{more}")));
    }
}

#[test]
fn odd_manifests_do_not_panic() {
    let long = format!("{MANIFEST}description = \"é \\\" ü\" # ñ\n[dependencies]\né = \"1\"\n");
    for end in (0..=long.len()).filter(|end| long.is_char_boundary(*end)) {
        checked(&manifest(&long[..end]), MergeSide::Ours);
    }
    let odd = ["", "=", "[", "[]", "[[", "]", "[package]\nname", "[package]\nname=\"", "\u{feff}"];
    no_finding(odd.into_iter().map(|text| (text, manifest(text))).collect());
}

#[test]
fn a_test_that_binds_the_crate_s_name_otherwise_is_left_out() {
    let call = "m::a::f();";
    no_finding(
        [
            ("mod m", "mod m {\n    pub mod a {\n        pub fn f() {}\n    }\n}\n\n", call),
            ("mod m in a file", "mod m;\n\n", call),
            ("import", "use other as m;\n\n", call),
            ("import of a module", "use other::m;\n\n", call),
            ("glob", "use other::*;\n\n", call),
            // A known miss: what the glob brings in may be called `m`.
            ("glob of the module", "use m::a::*;\n\n", "f();"),
            ("item macro", "other! {}\n\n", call),
            ("extern crate", "extern crate other as m;\n\n", call),
            ("extern crate, ::m", "extern crate other as m;\n\n", "::m::a::f();"),
            ("extern crate as x", "extern crate other as x;\n\n", "x::m::a::f();"),
            ("struct", "struct m;\n\n", call),
            ("import in the function", "", "use other as m;\n    m::a::f();"),
            ("glob in the function", "", "use other::*;\n    m::a::f();"),
            ("another a", "use other::a;\n\n", "a::f();"),
            ("another macro", "", "other!(m::a::f());"),
        ]
        .map(|(name, items, statement)| (name, used(&test(items, statement))))
        .into(),
    );
}

#[test]
fn a_module_that_is_reachable_or_unclear_is_left_out() {
    let lib = |base: &str, narrowed: &str, using: &str| {
        case(vec![
            file("src/lib.rs", base, narrowed, base),
            file(TEST, EMPTY, EMPTY, using),
        ])
    };
    let call = test("", "m::a::f();");
    let import = test("use m::a;\n\n", "a();");
    let cfg = |text: &str| format!("#[cfg(unix)]\n{text}");
    let function = "\npub fn a() {}\n";
    let mut main = bead();
    main.files[0] = file("src/main.rs", LIB, PRIVATE, LIB);
    let mut moved = bead();
    moved.files.push(same("src/z.rs", "#[path = \"q.rs\"]\nmod q;\n"));
    no_finding(vec![
        ("cfg", lib(&cfg(LIB), &cfg(PRIVATE), &call)),
        ("cfg added", lib(LIB, &cfg(PRIVATE), &call)),
        ("still pub", lib(LIB, &format!("{LIB}pub use a::f;\n"), &call)),
        ("re-export", used(&test("", "m::f();"))),
        (
            "function of the same name",
            lib(&format!("{LIB}{function}"), &format!("mod a;\n{function}"), &import),
        ),
        // `a` may be a macro that an unchanged file exports.
        ("import alone", used(&test("use m::a;\n\n", "a!();"))),
        ("main.rs", main),
        ("#[path]", moved),
    ]);
}

#[test]
fn a_module_below_one_that_is_not_public_is_left_out() {
    let lib = "pub mod x;\n";
    no_finding(vec![
        ("private", nested("mod x;\n")),
        ("cfg", nested("#[cfg(unix)]\npub mod x;\n")),
        ("twice", nested("pub mod x;\n#[cfg(unix)]\npub mod x;\n")),
        ("another x", nested("mod imp;\npub use imp::x;\n")),
        ("moved", nested("#[path = \"z.rs\"]\npub mod x;\n")),
        ("does not parse", nested("pub mod x;\nfn (\n")),
        ("public in the merge", lib_in_merge(nested("mod x;\n"), lib, "mod x;\n")),
    ]);
    let mut unreadable = nested(lib);
    unreadable.unchanged.pop();
    no_finding(vec![("unreadable", unreadable)]);
    // The same side made `x` private too: only that is reported.
    for side in SIDES {
        let found = checked(&lib_in_merge(nested(lib), "mod x;\n", lib), side).0;
        let symbols: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(symbols, ["x"], "{side:?}");
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    let call = test("", "m::a::f();");
    let more = format!("{call}\n#[test]\nfn u() {{}}\n");
    let lib = lib_made_private;
    let mut narrowing_side_uses = bead();
    narrowing_side_uses.files.push(file("tests/u.rs", "", &call, ""));
    let import = test("use m::a;\n\n", "");
    no_finding(vec![
        ("only narrowed", case(vec![lib(), same(TEST, EMPTY)])),
        ("only used", case(vec![same("src/lib.rs", LIB), file(TEST, EMPTY, EMPTY, &call)])),
        (
            "private in base",
            case(vec![same("src/lib.rs", PRIVATE), file(TEST, EMPTY, EMPTY, &call)]),
        ),
        ("use in base", case(vec![lib(), file(TEST, &call, &call, &more)])),
        (
            "import in base",
            case(vec![lib(), file(TEST, &import, &import, &test("use m::a;\n\n", "a::f();"))]),
        ),
        ("narrowing side uses it", narrowing_side_uses),
        (
            "one side did both",
            case(vec![lib(), file(TEST, EMPTY, &call, EMPTY)]),
        ),
        (
            "both narrowed",
            case(vec![
                file("src/lib.rs", LIB, PRIVATE, PRIVATE),
                file(TEST, EMPTY, EMPTY, &call),
            ]),
        ),
    ]);
}

// ---------------------------------------------------------------- Cost

#[test]
fn the_manifest_is_read_only_when_needed_and_once() {
    let call = test("", "m::a::f();");
    let not_narrowed = case(vec![
        file("src/lib.rs", LIB, &format!("{LIB}pub fn g() {{}}\n"), LIB),
        file(TEST, EMPTY, EMPTY, &call),
    ]);
    let two = "pub mod a;\npub mod b;\n";
    let two = case(vec![
        file("src/lib.rs", two, &two.replace("pub ", ""), two),
        file(TEST, EMPTY, EMPTY, &test("", "m::a::f();\n    m::b::f();")),
    ]);
    for side in SIDES {
        assert_eq!(manifests_read(&not_narrowed, side), 0);
        assert_eq!(manifests_read(&used(&test("", "m::f();")), side), 0);
        assert_eq!(manifests_read(&used(&test("", "a();")), side), 0);
        assert_eq!(manifests_read(&bead(), side), 1);
        assert_eq!(manifests_read(&two, side), 1);
        assert_eq!(checked(&two, side).0.len(), 2);
    }
}
