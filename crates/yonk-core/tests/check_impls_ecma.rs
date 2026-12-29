//! A TypeScript class one side adds that lacks the interface member the other
//! side adds: git merges it clean and it no longer compiles (bead yonk-gnoo9).
use std::cell::Cell;
use yonk_core::checks::{
    check, check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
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

/// One file of a merge: its path, its base, the side blamed and the other.
type Versions<'a> = (&'a str, &'a str, &'a str, &'a str);

/// Git-merges each file and asserts the findings of [`check_merge`], as (path,
/// symbol, message after the side's name), in both side orders and with the
/// files in both orders. Every text, merged ones too, must parse, or a control
/// could pass for the wrong reason.
fn assert_merge(name: &str, files: &[Versions], want: &[(&str, &str, &str)]) {
    assert_parses(name, files);
    assert_merge_unparsed(name, files, want);
}

/// [`assert_merge`] for files that need not parse.
fn assert_merge_unparsed(name: &str, files: &[Versions], want: &[(&str, &str, &str)]) {
    for swap in [false, true] {
        let (side, label) = match swap {
            false => (MergeSide::Ours, "ours"),
            true => (MergeSide::Theirs, "theirs"),
        };
        let sides: Vec<_> = files
            .iter()
            .map(|&(path, base, a, b)| {
                let (ours, theirs) = if swap { (b, a) } else { (a, b) };
                let merged = git_merge(name, base, ours, theirs);
                (path, base, ours, theirs, merged)
            })
            .collect();
        let mut versions: Vec<_> = sides
            .iter()
            .map(|(path, base, ours, theirs, merged)| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        let want: Vec<_> = want
            .iter()
            .map(|(path, symbol, rest)| {
                let message = format!("{label} {rest}");
                (Some(path.to_string()), symbol.to_string(), message)
            })
            .collect();
        for _ in 0..2 {
            let mut found = check_merge(&versions);
            found.retain(|f| f.kind == FindingKind::MissingField);
            assert!(found.iter().all(|f| f.side == Some(side)), "{name}");
            let got: Vec<_> = found
                .into_iter()
                .map(|f| (f.path, f.symbol, f.message))
                .collect();
            assert_eq!(got, want, "{name}, {side:?}");
            versions.reverse();
        }
    }
}

fn assert_parses(name: &str, files: &[Versions]) {
    for (path, base, a, b) in files {
        let lang = Language::from_path(std::path::Path::new(path)).expect("a language");
        let merged = [git_merge(name, base, a, b), git_merge(name, base, b, a)];
        for text in [base, a, b, &*merged[0], &*merged[1]] {
            let parsed = yonk_core::parse::parse_entities(lang, text);
            assert!(parsed.is_ok(), "{name}: {path} doesn't parse\n{text}");
        }
    }
}

fn across(iface: &str, file: &str) -> String {
    format!(
        "added required member `b` to `{iface}` ({file}), but class `T`, which implements it, \
         lacks it in the merge"
    )
}

const IMPORT: &str = "import { I } from './i';\n";
/// The interface's file: one side adds `b`.
const I_FILE: Versions = ("src/i.ts", BASE, WITH_B, BASE);

/// A new file at `path` on the other side.
fn new_file<'a>(path: &'a str, text: &'a str) -> Versions<'a> {
    (path, "", "", text)
}

#[test]
fn interface_in_another_file() {
    let local = |export: &str, member: &str| {
        format!("interface I {{\n  a(): void;\n{member}}}\n{PAD}{export}\n")
    };
    let class = |import: &str, name: &str| {
        format!("{import}\nexport class T implements {name} {{\n  a() {{}}\n}}\n")
    };
    // Interface file, its export (`""`: declared with it), class file, import,
    // name in the class.
    #[rustfmt::skip]
    let table = [
        ("named", "src/i.ts", "", "src/t.ts", "import { I } from './i';", "I"),
        ("type import", "src/i.ts", "", "src/t.ts", "import type { I } from './i';", "I"),
        ("type specifier", "src/i.ts", "", "src/t.ts", "import { type I } from './i';", "I"),
        ("renamed", "src/i.ts", "", "src/t.ts", "import { I as K } from './i';", "K"),
        ("generic", "src/i.ts", "", "src/t.ts", "import { I } from './i';", "I<string>"),
        ("beside others", "src/i.ts", "", "src/t.ts", "import d, { z, I } from './i';", "I"),
        ("default", "src/i.ts", "export default I;", "src/t.ts", "import K from './i';", "K"),
        ("named default", "src/i.ts", "export { I as default };", "src/t.ts",
            "import { default as K } from './i';", "K"),
        ("export clause", "src/i.ts", "export { I };", "src/t.ts", "import { I } from './i';", "I"),
        ("type export", "src/i.ts", "export type { I };", "src/t.ts", "import { I } from './i';",
            "I"),
        ("export renames", "src/i.ts", "export { I as J };", "src/t.ts",
            "import { J } from './i';", "J"),
        ("js extension", "src/i.ts", "", "src/t.ts", "import { I } from './i.js';", "I"),
        ("other directory", "src/t/i.ts", "", "src/c/t.ts", "import { I } from '../t/i';", "I"),
        ("index", "src/i/index.ts", "", "src/t.ts", "import { I } from './i';", "I"),
        ("own index", "src/index.ts", "", "src/t.ts", "import { I } from '.';", "I"),
        ("tsx class", "src/i.ts", "", "src/t.tsx", "import { I } from './i';", "I"),
    ];
    for (name, i_path, export, t_path, import, used) in table {
        let (before, after) = match export {
            "" => (BASE.to_string(), WITH_B.to_string()),
            _ => (local(export, ""), local(export, "  b(): void;\n")),
        };
        let class = class(import, used);
        let files = [
            (i_path, &*before, &*after, &*before),
            new_file(t_path, &class),
        ];
        assert_merge(name, &files, &[(t_path, "I", &across("I", i_path))]);
    }

    let default = |text: &str| text.replace("export", "export default");
    let (before, after) = (default(BASE), default(WITH_B));
    let class = class("import I from './i';", "I");
    let files = [
        ("src/i.ts", &*before, &*after, &*before),
        new_file("src/t.ts", &class),
    ];
    let want = across("I", "src/i.ts");
    assert_merge("default declaration", &files, &[("src/t.ts", "I", &want)]);
}

#[test]
fn implements_added_in_another_file() {
    let old = format!("{IMPORT}{PAD}\nclass T {{\n  a() {{}}\n}}\n");
    let new = old.replace("class T", "class T implements I");
    let files = [I_FILE, ("src/t.ts", &old, &old, &new)];
    let want = across("I", "src/i.ts");
    assert_merge("old class", &files, &[("src/t.ts", "I", &want)]);
}

#[test]
fn base_in_another_file() {
    let want = across("I", "src/i.ts");
    let want = [("src/t.ts", "I", &*want)];
    let base_class = "export class B {\n  a() {}\n}\n";
    let class =
        format!("{IMPORT}import {{ B }} from './b';\nclass T extends B implements I {{}}\n");

    // Three files: the interface, the base class and the class.
    let files = [
        I_FILE,
        new_file("src/b.ts", base_class),
        new_file("src/t.ts", &class),
    ];
    assert_merge("base class", &files, &want);

    // The interface's base gains the member; the interface's own file only
    // gets a comment.
    let i = "import { J } from './j';\nexport interface I extends J {}\n";
    let i_after = format!("{i}// Later.\n");
    let (j, j_after) = (BASE.replace('I', "J"), WITH_B.replace('I', "J"));
    let class = format!("{IMPORT}{CLASS}");
    let files = [
        ("src/j.ts", &*j, &*j_after, &*j),
        ("src/i.ts", i, &*i_after, i),
        new_file("src/t.ts", &class),
    ];
    assert_merge("base interface", &files, &want);

    // The interface sits beside the class, only the base class is imported.
    let (before, after) = (file(BASE, ""), file(WITH_B, ""));
    let import = "import { B } from './b';\n";
    let added = file(
        &format!("{import}{BASE}"),
        "class T extends B implements I {}\n",
    );
    let files = [
        ("src/t.ts", &*before, &*after, &*added),
        new_file("src/b.ts", base_class),
    ];
    assert_merge("own interface", &files, &[("src/t.ts", "I", LACKS_B)]);
}

#[test]
fn correct_merges_across_files() {
    let head = format!("{IMPORT}import {{ B }} from './b';\n");
    let derived = format!("{head}class T extends B implements I {{\n  a() {{}}\n}}\n");
    let two_up = "import { C } from './c';\nexport class B extends C {}\n";
    let has_b = |name: &str| format!("export class {name} {{\n  b() {{}}\n}}\n");
    let (b, c) = (has_b("B"), has_b("C"));
    let optional = WITH_B.replace("b()", "b?()");
    let class = |before: &str| format!("{IMPORT}{before}class T implements I {{\n  a() {{}}\n}}\n");
    let plain = class("");
    let abstract_class = class("abstract ");
    let ignored = class("// @ts-ignore\n");
    let nocheck = format!("// @ts-nocheck\n{plain}");
    #[rustfmt::skip]
    let table: &[(&str, &[Versions])] = &[
        ("base class has it", &[I_FILE, new_file("src/b.ts", &b), new_file("src/t.ts", &derived)]),
        ("two up has it", &[I_FILE, new_file("src/c.ts", &c), new_file("src/b.ts", two_up),
            new_file("src/t.ts", &derived)]),
        ("optional", &[("src/i.ts", BASE, &optional, BASE), new_file("src/t.ts", &plain)]),
        ("abstract", &[I_FILE, new_file("src/t.ts", &abstract_class)]),
        ("ts-ignore", &[I_FILE, new_file("src/t.ts", &ignored)]),
        ("ts-nocheck", &[I_FILE, new_file("src/t.ts", &nocheck)]),
    ];
    for (name, files) in table {
        assert_merge(name, files, &[]);
    }
}

#[test]
fn unknown_across_files() {
    let class = |import: &str, name: &str| {
        format!("{import}\nclass T implements {name} {{\n  a() {{}}\n}}\n")
    };
    let plain = class(IMPORT, "I");
    let package = class("import { I } from 'i';", "I");
    let alias = class("import { I } from '@/i';", "I");
    let barrel = class("import { I } from './barrel';", "I");
    let namespace = class("import * as ns from './i';", "ns.I");
    let required = class("import ns = require('./i');", "ns.I");
    let other = class("import { I } from './other';", "I");
    let unbound = class("", "I");
    let twice = class("import { I } from './i';\nimport { I } from './j';", "I");
    let missing_base = class("import { I } from './i';\nimport { B } from './b';", "I")
        .replace("class T", "class T extends B");
    let hidden = [BASE, WITH_B].map(|text| text.replace("export ", ""));
    let double = [BASE, WITH_B].map(|text| format!("export interface I {{\n  z?: X;\n}}\n{text}"));
    let augmentation =
        "import './i';\ndeclare module './i' {\n  interface I {\n    c?: X;\n  }\n}\n";
    let class_augmentation =
        "import './t';\ndeclare module './t' {\n  interface T {\n    b(): void;\n  }\n}\n";
    let unrelated = "export interface I {\n  a(): void;\n}\n";
    let t = |text| new_file("src/t.ts", text);
    #[rustfmt::skip]
    let table: &[(&str, &[Versions])] = &[
        ("not in the merge", &[("src/k.ts", BASE, WITH_B, BASE), t(&plain)]),
        ("package", &[I_FILE, t(&package)]),
        ("path alias", &[I_FILE, t(&alias)]),
        ("barrel", &[I_FILE, new_file("src/barrel.ts", "export { I } from './i';\n"), t(&barrel)]),
        ("star barrel", &[I_FILE, new_file("src/barrel.ts", "export * from './i';\n"), t(&barrel)]),
        ("namespace import", &[I_FILE, t(&namespace)]),
        ("required", &[I_FILE, t(&required)]),
        ("not exported", &[("src/i.ts", &hidden[0], &hidden[1], &hidden[0]), t(&plain)]),
        ("same name elsewhere", &[I_FILE, new_file("src/other.ts", unrelated), t(&other)]),
        ("not imported", &[I_FILE, t(&unbound)]),
        ("imported twice", &[I_FILE, t(&twice)]),
        ("two homes", &[I_FILE, ("src/i/index.ts", BASE, WITH_B, BASE), t(&plain)]),
        ("declared twice", &[("src/i.ts", &double[0], &double[1], &double[0]), t(&plain)]),
        ("augmented", &[I_FILE, new_file("src/x.ts", augmentation), t(&plain)]),
        ("augmented class", &[I_FILE, new_file("src/x.ts", class_augmentation), t(&plain)]),
        ("base class not in the merge", &[I_FILE, t(&missing_base)]),
    ];
    for (name, files) in table {
        assert_merge(name, files, &[]);
    }
}

/// A file that can't be analyzed may declare more of the interface.
#[test]
fn unparseable_files() {
    let class = format!("{IMPORT}{CLASS}");
    let t = new_file("src/t.ts", &class);
    let broken = [BASE, WITH_B].map(|text| format!("{text}}}}} (\n"));
    let i = ("src/i.ts", &*broken[0], &*broken[1], &*broken[0]);
    assert_merge_unparsed("interface file", &[i, t], &[]);

    let other = new_file("src/x.ts", "declare module './i' { interface I { }}} (\n");
    assert_merge_unparsed("other file", &[I_FILE, t, other], &[]);

    // Another name that only starts like it doesn't hide the finding.
    let other = new_file("src/x.ts", "interface Item { }}} (\n");
    let want = across("I", "src/i.ts");
    let want = [("src/t.ts", "I", &*want)];
    assert_merge_unparsed("longer name", &[I_FILE, t, other], &want);

    // It may add to a base class, whose name the class's file only extends.
    let text = format!("{IMPORT}import {{ B }} from './b';\nclass T extends B implements I {{}}\n");
    let t = new_file("src/t.ts", &text);
    let b = new_file("src/b.ts", "export class B {\n  a() {}\n}\n");
    assert_merge_unparsed("base class", &[I_FILE, b, t], &want);
    for head in ["declare module './b'", "declare global"] {
        let broken = format!("{head} {{ interface B {{ b(): void }} }}}} (\n");
        let other = new_file("src/x.ts", &broken);
        assert_merge_unparsed(head, &[I_FILE, b, t, other], &[]);
    }
}

/// Script files share one scope, and `declare global` adds to it.
#[test]
fn global_declarations_merge() {
    let hidden = [BASE, WITH_B].map(|text| file(&text.replace("export ", ""), ""));
    let added = format!("{}\n{}", hidden[0], CLASS.replace("export ", ""));
    let script = ("src/t.ts", &*hidden[0], &*hidden[1], &*added);
    let want = [("src/t.ts", "I", LACKS_B)];
    assert_merge("alone", &[script], &want);

    let t = "interface T {\n  b(): void;\n}\n";
    let module = format!("export {{}};\n{t}");
    let global = format!("export {{}};\ndeclare global {{\n{t}}}\n");
    for (name, text, want) in [
        ("another script", t, &[][..]),
        ("declare global", &global, &[]),
        // A module's own `T` is another type.
        ("module", &module, &want),
    ] {
        assert_merge(name, &[script, new_file("src/x.ts", text)], want);
    }
}

/// An unknown import is no reason to doubt an interface of the class's file.
#[test]
fn unknown_import_beside_an_own_interface() {
    let text = |iface: &str, listed: &str| {
        let class = format!("class T implements {listed} {{\n  a() {{}}\n}}\n");
        file(&format!("import {{ Ext }} from './ext';\n{iface}"), &class)
    };
    let (base, a, b) = (text(BASE, "Ext"), text(WITH_B, "Ext"), text(BASE, "Ext, I"));
    let other = new_file("src/z.ts", "export const z = 1;\n");
    let files = [("src/t.ts", &*base, &*a, &*b), other];
    assert_merge("own interface", &files, &[("src/t.ts", "I", LACKS_B)]);
}

/// So is a default or renamed import that only looks like it could be `I`.
#[test]
fn renamed_import_beside_an_own_interface() {
    for import in [
        "import K from './ext';",
        "import { I as K } from './ext';",
        "import * as ns from './ext';",
    ] {
        let known = if import.contains("ns") { "ns.I" } else { "K" };
        let text = |iface: &str, listed: &str| {
            let class = format!("class T implements {listed} {{\n  a() {{}}\n}}\n");
            file(&format!("{import}\n{iface}"), &class)
        };
        let both = format!("{known}, I");
        let (base, a, b) = (text(BASE, known), text(WITH_B, known), text(BASE, &both));
        let files = [("src/t.ts", &*base, &*a, &*b)];
        assert_merge(import, &files, &[("src/t.ts", "I", LACKS_B)]);
    }
}

/// A class that lists an alias of `I` was broken before the merge.
#[test]
fn alias_of_the_interface() {
    let class = |listed: &str| format!("class T implements {listed} {{\n  a() {{}}\n}}\n");
    for alias in ["type K = I;\n", "export type K = I;\n"] {
        let own = |iface: &str, listed: &str| file(&format!("{iface}{alias}"), &class(listed));
        let (base, a, b) = (own(BASE, "K"), own(WITH_B, "K"), own(BASE, "I"));
        assert_merge("own file", &[("src/t.ts", &*base, &*a, &*b)], &[]);

        let across = |listed: &str| format!("{IMPORT}{alias}{}", class(listed));
        let (old, new) = (across("K"), across("I"));
        let files = [I_FILE, ("src/t.ts", &*old, &*old, &*new)];
        assert_merge("across files", &files, &[]);
    }
}

/// The member comes with a new base interface, in a file the same side adds.
#[test]
fn new_base_interface() {
    let after = "import { J } from './j';\nexport interface I extends J {\n  a(): void;\n}\n";
    let j = "export interface J {\n  b(): void;\n}\n";
    let class = format!("{IMPORT}{CLASS}");
    let files = [
        ("src/i.ts", BASE, after, BASE),
        ("src/j.ts", "", j, ""),
        new_file("src/t.ts", &class),
    ];
    let want = across("I", "src/i.ts");
    assert_merge("new base", &files, &[("src/t.ts", "I", &want)]);
}

#[test]
fn already_there_across_files() {
    let class = format!("{IMPORT}{PAD}\n{CLASS}");
    let commented = format!("// one\n{class}");
    let i_commented = format!("// two\n{WITH_B}");
    let t = "src/t.ts";
    let renamed = class.replace("class T", "class U");
    let barrel = class.replace("'./i'", "'./barrel'");
    let aliased = class
        .replace("{ I } from './i'", "{ Foo } from './barrel'")
        .replace("implements I", "implements Foo");
    let namespaced = class
        .replace("{ I } from './i'", "* as ns from './barrel'")
        .replace("implements I", "implements ns.Foo");
    let foo = "export { I as Foo } from './i';\n";
    #[rustfmt::skip]
    let table: &[(&str, &[Versions])] = &[
        ("in base", &[("src/i.ts", WITH_B, &i_commented, WITH_B), (t, &class, &class, &commented)]),
        ("one side adds both", &[I_FILE, (t, "", &class, ""),
            new_file("src/z.ts", "export const z = 1;\n")]),
        ("renamed", &[I_FILE, (t, &class, &class, &renamed)]),
        ("moved", &[I_FILE, (t, &class, &class, ""), new_file("src/u.ts", &class)]),
        // The side that adds `b` may already have broken the class.
        ("import changed", &[I_FILE, (t, &barrel, &barrel, &class)]),
        ("aliased barrel", &[I_FILE, ("src/barrel.ts", foo, foo, foo), (t, &aliased, &aliased, &class)]),
        ("aliased namespace", &[I_FILE, (t, &namespaced, &namespaced, &class)]),
        ("moved, was unknown", &[I_FILE, (t, &barrel, &barrel, ""), new_file("src/u.ts", &class)]),
    ];
    for (name, files) in table {
        assert_merge(name, files, &[]);
    }
}

#[test]
fn cycles_across_files_terminate() {
    let cyclic = |member: &str| {
        format!("import {{ J }} from './j';\nexport interface I extends J {{\n  a(): void;\n{member}}}\n")
    };
    let (before, after) = (cyclic(""), cyclic("  b(): void;\n"));
    let j = format!("{IMPORT}export interface J extends I {{}}\n");
    let class = format!("{IMPORT}{CLASS}");
    // The cycle is an error of its own; the members are still known.
    let files = [
        ("src/i.ts", &*before, &*after, &*before),
        ("src/j.ts", &*j, &*j, &*j),
        new_file("src/t.ts", &class),
    ];
    let want = across("I", "src/i.ts");
    assert_merge("interfaces", &files, &[("src/t.ts", "I", &want)]);

    let b = "import { T } from './t';\nexport class B extends T {}\n";
    let t =
        format!("{IMPORT}import {{ B }} from './b';\nexport class T extends B implements I {{}}\n");
    let files = [I_FILE, new_file("src/b.ts", b), new_file("src/t.ts", &t)];
    assert_merge("classes", &files, &[]);

    // Files that only import each other are no cycle of types.
    let i = |text: &str| format!("import {{ T }} from './t';\n{text}");
    let (before, after) = (i(BASE), i(WITH_B));
    let files = [
        ("src/i.ts", &*before, &*after, &*before),
        new_file("src/t.ts", &class),
    ];
    assert_merge("imports", &files, &[("src/t.ts", "I", &want)]);
}

/// A file only one side changed, as `[path, before, after]`, and whether that
/// is the side that adds the member.
type OneSided<'a> = ([&'a str; 3], bool);

fn versions<'a>(files: &[OneSided<'a>], adding: MergeSide) -> Vec<FileVersions<'a>> {
    files
        .iter()
        .map(|&([path, base, after], adds)| {
            let ours = adds == (adding == MergeSide::Ours);
            FileVersions {
                path,
                base,
                ours: if ours { after } else { base },
                theirs: if ours { base } else { after },
                merged: after,
            }
        })
        .collect()
}

/// The merge's tree beyond its own files, counting the reads.
struct Repo<'a> {
    files: &'a [(&'a str, &'a str)],
    reads: Cell<usize>,
}

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.set(self.reads.get() + 1);
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// Every finding with the unchanged files `repo`, and how often they were read.
fn check_in(files: &[OneSided], repo: &[(&str, &str)], adding: MergeSide) -> (Vec<Finding>, usize) {
    let repo = Repo {
        files: repo,
        reads: Cell::new(0),
    };
    let found = check_merge_in(&versions(files, adding), &repo);
    (found, repo.reads.get())
}

const ENDINGS: [&str; 7] = ["ts", "tsx", "d.ts", "js", "jsx", "mjs", "cjs"];
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];
const INDEX: &str = "export interface I { a(): void }\n";
const INDEX_B: &str = "export interface I { a(): void; b(): void }\n";
const OLD_U: &str = "export const u = 0;\n";

fn user_of(source: &str) -> String {
    format!("import {{ I }} from '{source}';\nexport class C implements I {{\n  a() {{}}\n}}\n")
}

/// `./i` is `i.ts` before `i/index.ts` (bead yonk-1lp83.65).
#[test]
fn an_unchanged_file_wins_over_the_index() {
    let user = user_of("./i");
    let files = [
        (["src/i/index.ts", INDEX, INDEX_B], true),
        (["src/u.ts", OLD_U, &user], false),
    ];
    for side in SIDES {
        for ending in ENDINGS {
            let path = format!("src/i.{ending}");
            let got = check_in(&files, &[(&path, INDEX)], side);
            assert_eq!(got, (vec![], 1), "{path}, {side:?}");
        }
        let (found, reads) = check_in(&files, &[], side);
        assert_eq!((found.len(), reads), (1, 1), "{side:?}: {found:?}");
        assert_eq!(found[0].kind, FindingKind::MissingField);
        assert_eq!(check_merge(&versions(&files, side)), found, "{side:?}");
    }
}

#[test]
fn the_repository_is_read_only_for_a_finding_on_an_index() {
    let unchanged = [("src/i.ts", INDEX)];
    for (name, home, source, after, want) in [
        ("the index by name", "src/i/index.ts", "./i/index", INDEX_B, 1),
        ("a directory", "src/i/index.ts", "./i/", INDEX_B, 1),
        ("no index file", "src/i.ts", "./i", INDEX_B, 1),
        ("optional member", "src/i/index.ts", "./i",
            "export interface I { a(): void; b?(): void }\n", 0),
        ("a space, never read", "src/i j/index.ts", "./i j", INDEX_B, 0),
    ] {
        let user = user_of(source);
        let files = [
            ([home, INDEX, after], true),
            (["src/u.ts", OLD_U, &user], false),
        ];
        for side in SIDES {
            let (found, reads) = check_in(&files, &unchanged, side);
            assert_eq!((found.len(), reads), (want, 0), "{name}, {side:?}");
        }
    }
}

/// Any import between the class and the member can be of another file.
#[test]
fn an_unchanged_file_wins_over_the_index_of_a_base() {
    let base_iface = "import { I } from './i';\nexport interface J extends I { c?: number }\n";
    let base_class = "export class B {\n  a() {}\n}\n";
    let by_iface = "import { J } from './j';\nexport class C implements J {\n  a() {}\n}\n";
    let by_class = "import { I } from './i/index';\nimport { B } from './b';\nexport class C extends B implements I {}\n";
    let home = (["src/i/index.ts", INDEX, INDEX_B], true);
    for (name, middle, user, shadow) in [
        ("interface", ["src/j.ts", base_iface, base_iface], by_iface, "src/i.ts"),
        ("class", ["src/b/index.ts", base_class, base_class], by_class, "src/b.ts"),
    ] {
        let files = [home, (middle, false), (["src/u.ts", OLD_U, user], false)];
        for side in SIDES {
            let got = check_in(&files, &[(shadow, "export {};\n")], side);
            assert_eq!(got, (vec![], 1), "{name}, {side:?}");
            let (found, reads) = check_in(&files, &[], side);
            assert_eq!((found.len(), reads), (1, 1), "{name}, {side:?}: {found:?}");
        }
    }
}

/// Another interface of the class says nothing about this one.
#[test]
fn a_shadowed_other_interface_does_not_hide_the_finding() {
    let user = "import { I } from './i/index';\nimport { K } from './k';\nexport class C implements K, I {\n  a() {}\n}\n";
    let k = "export interface K { a(): void }\n";
    let files = [
        (["src/i/index.ts", INDEX, INDEX_B], true),
        (["src/k/index.ts", k, k], false),
        (["src/u.ts", OLD_U, user], false),
    ];
    for side in SIDES {
        let (found, reads) = check_in(&files, &[("src/k.ts", k)], side);
        assert_eq!((found.len(), reads), (1, 0), "{side:?}: {found:?}");
    }
}
