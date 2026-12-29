//! A TypeScript type that one side makes require more type arguments, and a use
//! with the old number of them that the other side adds: git merges it clean
//! and it no longer compiles (bead yonk-1lp83.99).
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that changes the type, and
/// that of the side that adds the use.
type File<'a> = (&'a str, [&'a str; 3]);

const BOX: &str = "export interface Box {\n  v: number;\n}\n";
const BOX_T: &str = "export interface Box<T> {\n  v: T;\n}\n";
const M: &str = "export type M<T> = { v: T };\n";
const M_U: &str = "export type M<T, U> = { v: T; w: U };\n";
const C: &str = "export class Box {\n  v = 1;\n}\n";
const C_T: &str = "export class Box<T> {\n  v = 1;\n}\n";
const U: &str = "export const U = 0;\n";
const PAD: &str = "\nfunction pad() {\n  one();\n  two();\n}\n\n";

/// What the finding says of one use on line 3 of a type that now needs one
/// type argument (`{}` is the other side).
const ONE: &str = "made `Box` require 1 type argument, but {} added a use with 0 at line 3";

/// Git's clean merge of `files`, checked with the type changed by `side`.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
    let merged: Vec<(&str, [&str; 3], String)> = files
        .iter()
        .map(|(path, [base, changes, uses])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (*changes, *uses),
                MergeSide::Theirs => (*uses, *changes),
            };
            let merged = merge_lines(base, ours, theirs, &Labels::default());
            assert!(merged.is_clean(), "{name}: conflicts\n{}", merged.text);
            // Without this a silent case could pass by accident.
            let lang = Language::from_path(std::path::Path::new(path)).unwrap();
            for text in [*base, ours, theirs, &merged.text] {
                assert!(parse_entities(lang, text).is_ok(), "{name}\n{text}");
            }
            (*path, [*base, ours, theirs], merged.text)
        })
        .collect();
    let versions: Vec<FileVersions> = merged
        .iter()
        .map(|(path, [base, ours, theirs], merged)| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    check_merge(&versions)
}

/// Exactly one finding of any kind in both side orders, in `path` and with
/// `rest` after the side's name.
fn assert_found(name: &str, files: &[File], path: &str, symbol: &str, rest: &str) {
    for (side, label, other) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(side),
            message: format!("{label} {}", rest.replace("{}", other)),
        };
        assert_eq!(findings(name, files, side), [want], "{name}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(name, files, side), [], "{name}");
    }
}

/// `u.ts` with `import` as line 1 and `code` from line 3.
fn user(import: &str, code: &str) -> String {
    format!("{import}\n\n{code}\n")
}

const IMPORT: &str = "import { Box } from \"./a\";";

#[test]
fn bead_cases() {
    let u = user(IMPORT, "export function f(b: Box) {\n  return b.v;\n}");
    let files = [("a.ts", [BOX, BOX_T, BOX]), ("u.ts", [U, U, &u])];
    assert_found("ts-made-generic", &files, "u.ts", "Box", ONE);

    let u = user(
        "import { M } from \"./a\";",
        "export function f(b: M<string>) {\n  return b.v;\n}",
    );
    let files = [("a.ts", [M, M_U, M]), ("u.ts", [U, U, &u])];
    let want = "made `M` require 2 type arguments, but {} added a use with 1 at line 3";
    assert_found("ts-generic-arity", &files, "u.ts", "M", want);
}

#[test]
fn every_place_for_a_type_is_reported() {
    for code in [
        "export let b: Box[];",
        "export let b: Promise<Box>;",
        "export let b: { [k in keyof Box]: string };",
        "export type B<T> = T extends infer V extends Box ? V : never;",
        "export interface D extends Box {}",
        "export class D implements Box {\n  v = 1;\n}",
        "f<Box>();",
        "export const b = {} as Box;",
        "export const b = <Box>{};",
        "export function f(x: any): x is Box {\n  return true;\n}",
    ] {
        let u = user(IMPORT, code);
        let files = [("a.ts", [BOX, BOX_T, BOX]), ("u.ts", ["", "", &u])];
        assert_found(code, &files, "u.ts", "Box", ONE);
    }
}

#[test]
fn every_declaration_is_reported() {
    let aliased = ["export type Box = { v: 1 };\n", "export type Box<T> = { v: T };\n"];
    let abstract_ = [C, C_T].map(|c| c.replace("class", "abstract class"));
    let declared = [BOX, BOX_T].map(|c| c.replace("export", "export declare"));
    let default = BOX_T.replace("<T>", "<T = string>");
    for (name, base, changed, code) in [
        ("class", C, C_T, "export let b: Box;"),
        ("extends class", C, C_T, "export class D extends Box {}"),
        ("abstract", &abstract_[0], &abstract_[1], "export class D extends Box {}"),
        ("alias", aliased[0], aliased[1], "export let b: Box;"),
        ("declare", &declared[0], &declared[1], "export let b: Box;"),
        ("dropped default", &default, BOX_T, "export let b: Box;"),
    ] {
        let u = user(IMPORT, code);
        let files = [("a.ts", [base, changed, base]), ("u.ts", ["", "", &u])];
        assert_found(name, &files, "u.ts", "Box", ONE);
    }
}

#[test]
fn every_import_is_reported() {
    for (import, ty) in [
        ("import { Box as B } from \"./a\";", "B"),
        ("import type { Box } from \"./a\";", "Box"),
        ("import { type Box } from \"./a\";", "Box"),
        ("import * as a from \"./a\";", "a.Box"),
        ("import { Box } from \"./a.js\";", "Box"),
        ("import { Box } from \"../src/a\";", "Box"),
    ] {
        let u = user(import, &format!("export let b: {ty};"));
        let files = [("src/a.ts", [BOX, BOX_T, BOX]), ("src/u.tsx", ["", "", &u])];
        assert_found(import, &files, "src/u.tsx", "Box", ONE);
    }
    let u = user("import * as a from \"./a\";", "export let b: a.M<string>;");
    let files = [("a.ts", [M, M_U, M]), ("u.ts", ["", "", &u])];
    let want = "made `M` require 2 type arguments, but {} added a use with 1 at line 3";
    assert_found("a.M<string>", &files, "u.ts", "M", want);
}

#[test]
fn check_of_one_file() {
    let [base, ours] = [BOX, BOX_T].map(|b| format!("{b}{PAD}"));
    let added = "let b: Box;\n";
    let [theirs, merged] = [&base, &ours].map(|text| format!("{text}{added}"));
    let found = check(Language::TypeScript, &base, &ours, &theirs, &merged);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].path, None);
    let want = "ours made `Box` require 1 type argument, but theirs added a use with 0 at line 10";
    assert_eq!(found[0].message, want);
    let files = [("a.ts", [base.as_str(), &ours, &theirs])];
    let want = ONE.replace("line 3", "line 10");
    assert_found("one file", &files, "a.ts", "Box", &want);
}

#[test]
fn one_finding_per_file() {
    let u = user(IMPORT, "export let b: Box;\n\nexport let c: Box[];");
    let files = [("a.ts", [BOX, BOX_T, BOX]), ("u.ts", ["", "", &u])];
    let want = "made `Box` require 1 type argument, but {} added uses with fewer at lines 3, 5";
    assert_found("two lines", &files, "u.ts", "Box", want);

    let u = user(IMPORT, "export let b: Box | Box[];");
    let files = [("a.ts", [BOX, BOX_T, BOX]), ("u.ts", ["", "", &u])];
    let want = "made `Box` require 1 type argument, but {} added uses with fewer at line 3";
    assert_found("one line", &files, "u.ts", "Box", want);
}

/// `a.ts` changed from `base` to `changed`, and a new `u.ts`.
fn silent(name: &str, [base, changed]: [&str; 2], import: &str, code: &str) {
    let u = user(import, code);
    let files = [("a.ts", [base, changed, base]), ("u.ts", ["", "", &u])];
    assert_silent(name, &files);
}

#[test]
fn a_default_may_be_left_out() {
    let default = BOX_T.replace("<T>", "<T = string>");
    silent("Box", [BOX, &default], IMPORT, "export let b: Box;");
    let more = M_U.replace("U>", "U = string>");
    let import = "import { M } from \"./a\";";
    silent("M<string>", [M, &more], import, "export let b: M<string>;");
}

#[test]
fn a_value_has_its_arguments_inferred() {
    for code in [
        "export const b = new Box();",
        "export const b = Box.make();",
        "export const b = make(Box);",
        "export let b: typeof Box;",
        "export class D extends mixin(Box) {}",
    ] {
        silent(code, [C, C_T], IMPORT, code);
    }
    let [k, k2] = ["<T>", "<T, U>"].map(|list| C_T.replace("<T>", list));
    let code = "export const b = new Box<string>();";
    silent(code, [&k, &k2], IMPORT, code);
    // An interface is no value, so this must mean something else.
    let code = "export class D extends Box {}";
    silent(code, [BOX, BOX_T], IMPORT, code);
}

#[test]
fn a_name_declared_twice_is_unclear() {
    let code = "export let b: Box;";
    for (name, more) in [
        ("interface", "export interface Box {\n  w: 1;\n}\n"),
        ("const", "export const Box = 1;\n"),
        ("namespace", "export namespace Box {\n  export const a = 1;\n}\n"),
    ] {
        let [base, changed] = [BOX, BOX_T].map(|b| format!("{b}{PAD}{more}"));
        silent(name, [&base, &changed], IMPORT, code);
    }
    for (name, code) in [
        ("type parameter", "export function f<Box>(b: Box) {}"),
        (
            "local type",
            "export function f() {\n  type Box = 1;\n  let b: Box;\n}",
        ),
    ] {
        silent(name, [BOX, BOX_T], IMPORT, code);
    }
}

#[test]
fn an_import_may_mean_another_type() {
    let code = "export let b: Box;";
    for import in [
        "import { Box } from \"./other\";",
        "import { Box } from \"a\";",
        "import { Box } from \"@/a\";",
        "import { Other as Box } from \"./a\";",
        "import Box from \"./a\";",
        "export const nothing = 0;",
    ] {
        silent(import, [BOX, BOX_T], import, code);
    }
    let space = "import * as a from \"./other\";";
    silent(space, [BOX, BOX_T], space, "export let b: a.Box;");

    let u = user("import { Box } from \"./barrel\";", code);
    let barrel = "export { Box } from \"./a\";\n";
    let files = [
        ("a.ts", [BOX, BOX_T, BOX]),
        ("barrel.ts", [barrel; 3]),
        ("u.ts", ["", "", &u]),
    ];
    assert_silent("barrel", &files);

    // `./a` may be an `a.ts` outside the merge.
    let u = user(IMPORT, code);
    let files = [("a/index.ts", [BOX, BOX_T, BOX]), ("u.ts", ["", "", &u])];
    assert_silent("index", &files);
}

#[test]
fn other_unclear_cases() {
    let code = "export let b: Box;";
    for comment in ["// @ts-ignore", "// @ts-expect-error", "// @ts-nocheck"] {
        silent(comment, [BOX, BOX_T], comment, &user(IMPORT, code));
    }
    let list = |b: &str| format!("{}\nexport {{ Box }};\n", b.replace("export ", ""));
    silent("list", [&list(BOX), &list(BOX_T)], IMPORT, code);
    let default = |b: &str| b.replace("export", "export default");
    silent("default", [&default(C), &default(C_T)], IMPORT, code);

    let u = user(IMPORT, code);
    let augments = "import \"./a\";\ndeclare module \"./a\" {\n  interface Box {\n    w: 1;\n  }\n}\n";
    let files = [
        ("a.ts", [BOX, BOX_T, BOX]),
        ("d.ts", [augments; 3]),
        ("u.ts", ["", "", &u]),
    ];
    assert_silent("declare module", &files);

    let [base, changed] = [BOX, BOX_T].map(|b| format!("{}{PAD}", b.replace("export ", "")));
    let uses = format!("{base}let b: Box;\n");
    assert_silent("script", &[("a.ts", [&base, &changed, &uses])]);

    // JavaScript has no type arguments.
    let js = user(IMPORT, "export class D extends Box {}");
    let files = [("a.ts", [C, C_T, C]), ("u.js", ["", "", &js])];
    assert_silent("js", &files);
}

#[test]
fn a_use_that_was_already_broken() {
    let old = user(IMPORT, "export let b: Box;");
    let more = format!("{old}{PAD}export let c: Box;\n");
    let files = [("a.ts", [BOX, BOX_T, BOX]), ("u.ts", [&old, &old, &more])];
    assert_silent("left unfixed", &files);

    let files = [("a.ts", [BOX, BOX_T, BOX]), ("u.ts", ["", &old, &old])];
    assert_silent("added by both", &files);

    // Wrong in base, where the type has two parameters already.
    let [m2, m3] = ["<T, U>", "<T, U, V>"].map(|list| M.replace("<T>", list));
    let (m2, m3) = (m2.as_str(), m3.as_str());
    let old = user("import { M } from \"./a\";", "export let b: M<string>;");
    let files = [("a.ts", [m2, m3, m2]), ("u.ts", ["", "", &old])];
    assert_silent("wrong on the side that adds it", &files);
    let edited = format!("{old}{PAD}");
    let files = [("a.ts", [m2, m3, m2]), ("u.ts", [&old, &old, &edited])];
    assert_silent("wrong in base", &files);
}

#[test]
fn a_use_that_fits() {
    silent("new count", [M, M_U], "import { M } from \"./a\";", "export let b: M<1, 2>;");
    let fixed = "export let b: Box<string>;";
    silent("fixed", [BOX, BOX_T], IMPORT, fixed);

    // Both sides made the same change, so the use was wrong on its side.
    let u = user(IMPORT, "export let b: Box;");
    let files = [("a.ts", [BOX, BOX_T, BOX_T]), ("u.ts", ["", "", &u])];
    assert_silent("both sides changed the type", &files);
}
