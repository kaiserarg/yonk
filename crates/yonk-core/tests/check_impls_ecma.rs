//! A TypeScript class one side adds that lacks the interface member the other
//! side adds: git merges it clean and it no longer compiles (bead yonk-gnoo9).
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::Language;

const LANGS: [Language; 2] = [Language::TypeScript, Language::Tsx];

const PAD: &str = "\nfunction pad1() {\n  one();\n  two();\n}\n";
const BASE: &str = "export interface I {\n  a(): void;\n}\n";
const WITH_B: &str = "export interface I {\n  a(): void;\n  b(): void;\n}\n";
const CLASS: &str = "export class T implements I {\n  a() {}\n}\n";

/// `head`, code neither side touches, then `tail`.
fn file(head: &str, tail: &str) -> String {
    let gap = if tail.is_empty() { "" } else { "\n" };
    format!("{head}{PAD}{gap}{tail}")
}

fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    let merged = merge_lines(base, ours, theirs, &Labels::default());
    assert!(merged.is_clean(), "{name}: git conflicts\n{}", merged.text);
    merged.text
}

fn missing(lang: Language, [base, ours, theirs, merged]: [&str; 4]) -> Vec<Finding> {
    let mut found = check(lang, base, ours, theirs, merged);
    found.retain(|f| f.kind == FindingKind::MissingField);
    found
}

/// The findings on git's merged text in both side orders, as (symbol,
/// message after the side's name). `a` must be the side blamed.
fn assert_found(name: &str, [base, a, b]: [&str; 3], want: &[(&str, &str)]) {
    for (ours, theirs, side, label) in [
        (a, b, MergeSide::Ours, "ours"),
        (b, a, MergeSide::Theirs, "theirs"),
    ] {
        let merged = git_merge(name, base, ours, theirs);
        for lang in LANGS {
            // Without this a control could pass because it doesn't parse.
            for text in [base, ours, theirs, &merged] {
                assert!(
                    yonk_core::parse::parse_entities(lang, text).is_ok(),
                    "{name}, {lang:?}: doesn't parse\n{text}"
                );
            }
            let found = missing(lang, [base, ours, theirs, &merged]);
            let got: Vec<_> = found
                .iter()
                .map(|f| (f.symbol.as_str(), f.side, f.message.clone()))
                .collect();
            let want: Vec<_> = want
                .iter()
                .map(|(symbol, rest)| (*symbol, Some(side), format!("{label} {rest}")))
                .collect();
            assert_eq!(got, want, "{name}, {lang:?}\n{merged}");
        }
    }
}

const LACKS_B: &str =
    "added required member `b` to `I`, but class `T`, which implements it, lacks it in the merge";

/// Base and changed interface part, and the part the other side adds.
type Case<'a> = (&'a str, &'a str, &'a str, &'a str);

fn assert_table(table: &[Case], want: &[(&str, &str)]) {
    for (name, before, after, added) in table {
        let versions = [file(before, ""), file(after, ""), file(before, added)];
        assert_found(name, versions.each_ref().map(String::as_str), want);
    }
}

#[test]
fn bead_case() {
    let base =
        "export interface I {\n  a(): void;\n}\n\nfunction pad1() {\n  one();\n  two();\n}\n";
    let ours = base.replace("  a(): void;\n", "  a(): void;\n  b(): void;\n");
    let theirs = format!("{base}\nexport class T implements I {{\n  a() {{}}\n}}\n");
    assert_found("bead", [base, &ours, &theirs], &[("I", LACKS_B)]);

    for (ours, theirs) in [(&ours, &theirs), (&theirs, &ours)] {
        let merged = git_merge("bead", base, ours, theirs);
        let found = check_merge(&[FileVersions {
            path: "x.ts",
            base,
            ours,
            theirs,
            merged: &merged,
        }]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, FindingKind::MissingField);
        assert_eq!(found[0].path.as_deref(), Some("x.ts"));
    }
}

#[test]
fn reported() {
    #[rustfmt::skip]
    let table: &[Case] = &[
        ("property", BASE, "export interface I {\n  a(): void;\n  b: string;\n}\n", CLASS),
        ("string key", BASE, "export interface I {\n  a(): void;\n  'b': string;\n}\n", CLASS),
        ("optional made required", "interface I {\n  a(): void;\n  b?(): void;\n}\n",
            "interface I {\n  a(): void;\n  b(): void;\n}\n", CLASS),
        ("generic", "interface I<X> {\n  a(): X;\n}\n",
            "interface I<X> {\n  a(): X;\n  b(): X;\n}\n",
            "class T implements I<string> {\n  a() { return ''; }\n}\n"),
        ("inherited member", "interface J {\n  a(): void;\n}\ninterface I extends J {}\n",
            "interface J {\n  a(): void;\n  b(): void;\n}\ninterface I extends J {}\n", CLASS),
        ("base class lacks it", BASE, WITH_B,
            "class B {\n  a() {}\n}\nclass T extends B implements I {}\n"),
        ("only a static", BASE, WITH_B, "class T implements I {\n  a() {}\n  static b() {}\n}\n"),
        ("only a private name", BASE, WITH_B, "class T implements I {\n  a() {}\n  #b() {}\n}\n"),
        ("plain parameter", BASE, WITH_B,
            "class T implements I {\n  constructor(b: X) {}\n  a() {}\n}\n"),
        ("default export", BASE, WITH_B, "export default class T implements I {\n  a() {}\n}\n"),
        ("other comment", BASE, WITH_B, "// A T.\nclass T implements I {\n  a() {}\n}\n"),
        ("listed twice", BASE, WITH_B, "class T implements I, I {\n  a() {}\n}\n"),
    ];
    assert_table(table, &[("I", LACKS_B)]);
}

#[test]
fn two_members_are_one_finding() {
    let after = "export interface I {\n  a(): void;\n  b(): void;\n  c: string;\n}\n";
    let want = "added required members `b`, `c` to `I`, but class `T`, which implements it, \
                lacks them in the merge";
    assert_table(&[("two", BASE, after, CLASS)], &[("I", want)]);
}

#[test]
fn implements_added_to_an_old_class() {
    let old = "class T {\n  a() {}\n}\n";
    let new = "class T implements I {\n  a() {}\n}\n";
    let versions = [file(BASE, old), file(WITH_B, old), file(BASE, new)];
    let versions = versions.each_ref().map(String::as_str);
    assert_found("implements added", versions, &[("I", LACKS_B)]);
}

#[test]
fn correct_merges() {
    let with = |member: &str| format!("class T implements I {{\n  a() {{}}\n  {member}\n}}\n");
    let members = [
        "b() {}",
        "b = 1;",
        "b = () => {};",
        "get b() { return 1; }",
        "'b'() {}",
        "constructor(public b: X) {}",
        "constructor(readonly b: X) {}",
        "b?() {}",
        "declare b: X;",
    ];
    for member in members {
        assert_table(&[(member, BASE, WITH_B, &with(member))], &[]);
    }
    #[rustfmt::skip]
    let table: &[Case] = &[
        ("optional member", BASE, "export interface I {\n  a(): void;\n  b?(): void;\n}\n", CLASS),
        ("optional property", BASE, "export interface I {\n  a(): void;\n  b?: X;\n}\n", CLASS),
        ("abstract class", BASE, WITH_B, "abstract class T implements I {\n  a() {}\n}\n"),
        ("base class has it", BASE, WITH_B,
            "class B {\n  b() {}\n}\nclass T extends B implements I {\n  a() {}\n}\n"),
        ("base class two up has it", BASE, WITH_B,
            "class C {\n  b() {}\n}\nabstract class B extends C {}\n\
             class T extends B implements I {\n  a() {}\n}\n"),
        ("object member", BASE, "export interface I {\n  a(): void;\n  toString(): string;\n}\n",
            CLASS),
        ("no implements", BASE, WITH_B, "class T {\n  a() {}\n}\n// implements\n"),
        ("other interface", BASE, WITH_B,
            "interface K {\n  a(): void;\n}\nclass T implements K {\n  a() {}\n}\n"),
        ("expected error", BASE, WITH_B,
            "// @ts-expect-error\nexport class T implements I {\n  a() {}\n}\n"),
        ("ignored, then a comment", BASE, WITH_B,
            "// @ts-ignore\n// Later.\nclass T implements I {\n  a() {}\n}\n"),
    ];
    assert_table(table, &[]);
}

#[test]
fn unknown_types() {
    #[rustfmt::skip]
    let table: &[Case] = &[
        ("index signature in the interface", BASE,
            "export interface I {\n  a(): void;\n  b(): void;\n  [k: string]: any;\n}\n", CLASS),
        ("index signature in the class", BASE, WITH_B,
            "class T implements I {\n  a() {}\n  [k: string]: any;\n}\n"),
        ("imported interface", "import { I } from './i';\ninterface K {\n  a(): void;\n}\n",
            "import { I } from './i';\ninterface K {\n  a(): void;\n  b(): void;\n}\n", CLASS),
        ("interface with an imported base",
            "import { J } from './j';\ninterface I extends J {\n  a(): void;\n}\n",
            "import { J } from './j';\ninterface I extends J {\n  a(): void;\n  b(): void;\n}\n",
            CLASS),
        ("imported base class", BASE, WITH_B,
            "import { B } from './b';\nclass T extends B implements I {\n  a() {}\n}\n"),
        ("mixin", BASE, WITH_B,
            "class B {}\nclass T extends mixin(B) implements I {\n  a() {}\n}\n"),
        ("interface declared twice", "interface I {\n  z?: X;\n}\ninterface I {\n  a(): void;\n}\n",
            "interface I {\n  z?: X;\n}\ninterface I {\n  a(): void;\n  b(): void;\n}\n", CLASS),
        ("interface merged with the class", BASE, WITH_B,
            "interface T {\n  b(): void;\n}\nclass T implements I {\n  a() {}\n}\n"),
        ("computed key", BASE, WITH_B, "class T implements I {\n  a() {}\n  [key]() {}\n}\n"),
        ("declared class", BASE, WITH_B, "declare class T implements I {\n  a(): void;\n}\n"),
        ("nested class", BASE, WITH_B,
            "function f() {\n  class T implements I {\n    a() {}\n  }\n}\n"),
        ("cyclic classes", BASE, WITH_B,
            "class B extends T {}\nclass T extends B implements I {\n  a() {}\n}\n"),
    ];
    assert_table(table, &[]);
}

/// A cycle of interfaces is an error of its own, but must end the search.
#[test]
fn cyclic_interfaces_terminate() {
    let cycle = |member: &str| {
        format!("interface J extends I {{}}\ninterface I extends J {{\n  a(): void;\n{member}}}\n")
    };
    let versions = [
        file(&cycle(""), ""),
        file(&cycle("  b(): void;\n"), ""),
        file(
            &cycle(""),
            "class T implements I {\n  a() {}\n  b() {}\n}\n",
        ),
    ];
    let versions = versions.each_ref().map(String::as_str);
    assert_found("cyclic interfaces", versions, &[]);
}

#[test]
fn already_there() {
    let bad = file(WITH_B, CLASS);
    let head = format!("// one\n{bad}");
    let tail = format!("{bad}// two\n");
    assert_found("in base", [&bad, &head, &tail], &[]);

    // One side adds both the member and the class.
    let base = file(BASE, "");
    let other = format!("// two\n{base}");
    assert_found("on one side", [&base, &bad, &other], &[]);

    // One side breaks the class, the other only renames it.
    let base = file(BASE, CLASS);
    let renamed = file(BASE, &CLASS.replace('T', "U"));
    assert_found("renamed", [&base, &bad, &renamed], &[]);
}

#[test]
fn merged_does_not_parse() {
    let base = file(BASE, "");
    let (a, b) = (file(WITH_B, ""), file(BASE, CLASS));
    let clean = git_merge("broken", &base, &a, &b);
    let marked = format!("<<<<<<< ours\n{clean}=======\nx\n>>>>>>> theirs\n");
    for merged in [marked, format!("{clean}}}}} (\n")] {
        for lang in LANGS {
            for (ours, theirs) in [(&a, &b), (&b, &a)] {
                assert_eq!(missing(lang, [&base, ours, theirs, &merged]), []);
            }
        }
    }
}
