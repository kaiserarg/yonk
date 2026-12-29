//! Bead yonk-1lp83.317: one side makes a TypeScript property `readonly` and the
//! other adds a write to it on a receiver whose type comes from `import * as a`
//! or a default import. Git merges both cleanly. Every case checks git's own
//! merged text, with the changing side on either side.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    // Git has nothing to decide; most files here change on one side only.
    if ours == base || ours == theirs {
        return theirs.to_string();
    }
    if theirs == base {
        return ours.to_string();
    }
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-readonly-ecma-imports-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    for (name, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        fs::write(dir.join(name), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(output.status.code(), Some(0), "git conflicts:\n{base}");
    String::from_utf8(output.stdout).unwrap()
}

/// One file: base, the side that makes it readonly, the side that writes it.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    making: String,
    using: String,
}

fn file(path: &'static str, base: &str, making: &str, using: &str) -> File {
    File {
        path,
        base: base.to_string(),
        making: making.to_string(),
        using: using.to_string(),
    }
}

/// `u.ts`, which only the writing side changes.
fn user(text: &str) -> File {
    file("u.ts", U, U, text)
}

fn check_files(files: &[File], side: MergeSide) -> Vec<Finding> {
    let sides: Vec<_> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.making, &f.using),
                MergeSide::Theirs => (&f.using, &f.making),
            };
            (ours, theirs, git_merge(&f.base, ours, theirs))
        })
        .collect();
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&sides)
        .map(|(f, (ours, theirs, merged))| FileVersions {
            path: f.path,
            base: &f.base,
            ours,
            theirs,
            merged,
        })
        .collect();
    check_merge(&versions)
}

/// Exactly one finding, for `K.n` in the file at `path`, in both orders.
fn assert_broken_in(files: &[File], path: &str, write: &str) {
    for side in SIDES {
        let what = &files.last().unwrap().using;
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "({side:?}) {found:?}\n{what}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::MissingField, "{what}");
        assert_eq!(f.symbol, "K.n", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = format!("{x} made `K.n` readonly, but {y} added `{write}`");
        assert_eq!(f.message, want, "{what}");
    }
}

/// No finding in either order, whatever the files hold.
fn assert_none(files: &[File]) {
    for side in SIDES {
        let found = check_files(files, side);
        let what: Vec<_> = files.iter().map(|f| &f.using).collect();
        assert!(found.is_empty(), "({side:?}) {found:?}\n{what:#?}");
    }
}

/// [`assert_none`], and not because a file can't be read.
fn assert_silent(files: &[File]) {
    for f in files {
        let lang = Language::from_path(Path::new(f.path)).unwrap();
        for text in [&f.base, &f.making, &f.using] {
            assert!(parse_entities(lang, text).is_ok(), "{text}");
        }
    }
    assert_none(files);
}

const U: &str = "export const u = 0;\n";

/// `a.ts` that exports the class by name.
const NAMED: (&str, &str) = (
    "export class K { n = 1 }\n",
    "export class K { readonly n = 1 }\n",
);
/// `a.ts` whose default export is the class.
const DEFAULT: (&str, &str) = (
    "export default class K { n = 1 }\n",
    "export default class K { readonly n = 1 }\n",
);

/// `a.ts`, which one side changes.
fn home((before, after): (&str, &str)) -> File {
    file("a.ts", before, after, before)
}

/// A file no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// `a.ts` and the text the other side gives `u.ts`.
fn pair(texts: (&str, &str), text: &str) -> Vec<File> {
    vec![home(texts), user(text)]
}

/// A user of `a.K` with this text after its import.
fn spaced(text: &str) -> Vec<File> {
    pair(NAMED, &format!("import * as a from './a'\n{text}\n"))
}

/// A user of the default import `K` with this text after it.
fn defaulted(text: &str) -> Vec<File> {
    pair(DEFAULT, &format!("import K from './a'\n{text}\n"))
}

const NS_USER: &str = "import * as a from './a'\nexport function f(k: a.K) { k.n = 2 }\n";
const DEFAULT_USER: &str = "import K from './a'\nexport function f(k: K) { k.n = 2 }\n";

/// Each form: its `a.ts` and its user.
const FORMS: [((&str, &str), &str); 2] = [(NAMED, NS_USER), (DEFAULT, DEFAULT_USER)];

#[test]
fn the_smallest_cases_are_reported() {
    for (texts, using) in FORMS {
        let files = [
            home(texts),
            file("u.ts", "export {}\n", "export {}\n", using),
        ];
        assert_broken_in(&files, "u.ts", "k.n = 2");
    }
}

#[test]
fn every_way_to_import_the_namespace_is_reported() {
    for text in [
        "import type * as a from './a'\nexport function f(k: a.K) { k.n = 2 }\n",
        "import * as a from './a'\nexport function f() { const k: a.K = new a.K(); k.n = 2 }\n",
        // The name of a property is no other `a`.
        "import * as a from './a'\nexport function f(k: a.K, o: any) { o.a = 1; k.n = 2 }\n",
        // The class under both names.
        "import * as a from './a'\nimport { K } from './a'\nexport const h = (k: K) => k\nexport function f(k: a.K) { k.n = 2 }\n",
        "import * as a from './a'\nimport * as b from './a'\nexport const h = (k: a.K) => k\nexport function f(k: b.K) { k.n = 2 }\n",
    ] {
        assert_broken_in(&pair(NAMED, text), "u.ts", "k.n = 2");
    }
    let both = (
        "export class K { n = 1 }\nexport default 1\n",
        "export class K { readonly n = 1 }\nexport default 1\n",
    );
    let text = "import D, * as a from './a'\nexport function f(k: a.K) { k.n = D }\n";
    assert_broken_in(&pair(both, text), "u.ts", "k.n = D");
}

#[test]
fn every_way_to_import_the_default_is_reported() {
    for text in [
        "import type K from './a'\nexport function f(k: K) { k.n = 2 }\n",
        "import L from './a'\nexport function f(k: L) { k.n = 2 }\n",
        "import { default as K } from './a'\nexport function f(k: K) { k.n = 2 }\n",
        "import { default as L } from './a'\nexport function f(k: L) { k.n = 2 }\n",
    ] {
        assert_broken_in(&pair(DEFAULT, text), "u.ts", "k.n = 2");
    }
}

#[test]
fn every_way_to_export_the_default_is_reported() {
    for texts in [
        (
            "class K { n = 1 }\nexport default K\n",
            "class K { readonly n = 1 }\nexport default K\n",
        ),
        (
            "export class K { n = 1 }\nexport default K\n",
            "export class K { readonly n = 1 }\nexport default K\n",
        ),
        (
            "export default abstract class K { n = 1 }\n",
            "export default abstract class K { readonly n = 1 }\n",
        ),
        (
            "export default interface K {\n  n: number\n}\n",
            "export default interface K {\n  readonly n: number\n}\n",
        ),
        (
            "export default class K { constructor(public n: number) {} }\n",
            "export default class K { constructor(public readonly n: number) {} }\n",
        ),
    ] {
        // Also where the file never says `K`.
        for text in [
            DEFAULT_USER,
            "import L from './a'\nexport function f(k: L) { k.n = 2 }\n",
        ] {
            assert_broken_in(&pair(texts, text), "u.ts", "k.n = 2");
        }
    }
}

#[test]
fn a_write_to_a_readonly_array_is_reported() {
    let named = (
        "export class K { a: number[] = [] }\n",
        "export class K { a: readonly number[] = [] }\n",
    );
    let default = (
        "export default class K { a: number[] = [] }\n",
        "export default class K { a: readonly number[] = [] }\n",
    );
    for (texts, text) in [
        (
            named,
            "import * as a from './a'\nexport function f(k: a.K) { k.a.push(1) }\n",
        ),
        (
            default,
            "import L from './a'\nexport function f(k: L) { k.a.push(1) }\n",
        ),
    ] {
        let files = pair(texts, text);
        for side in SIDES {
            let found = check_files(&files, side);
            assert_eq!(found.len(), 1, "({side:?}) {found:?}\n{text}");
            assert_eq!(found[0].symbol, "K.a");
            assert_eq!(found[0].side, Some(side));
            assert_eq!(found[0].path.as_deref(), Some("u.ts"));
            assert!(
                found[0].message.ends_with("added `k.a.push(1)`"),
                "{found:?}"
            );
        }
    }
}

#[test]
fn a_default_export_that_is_not_surely_the_class_is_silent() {
    for rest in [
        "export default class M { n = 1 }",
        "function make(k: any): any { return k }\nexport default make(K)",
        "export default new K()",
        "export {}",
        "export { K as default }",
        "export { default } from './b'",
    ] {
        for export in ["", "export "] {
            let before = format!("{export}class K {{ n = 1 }}\n{rest}\n");
            let after = format!("{export}class K {{ readonly n = 1 }}\n{rest}\n");
            assert_silent(&pair((&before, &after), DEFAULT_USER));
        }
    }
    // One side changes which class it is.
    let text = |field: &str, default: &str| {
        format!(
            "class K {{ {field} }}\n\nexport const pad = 1\n\nclass M {{ n = 1 }}\n\nexport default {default}\n"
        )
    };
    let (n, readonly) = ("n = 1", "readonly n = 1");
    for (base, making, using) in [
        (text(n, "K"), text(readonly, "M"), text(n, "K")),
        (text(n, "K"), text(readonly, "K"), text(n, "M")),
        (text(n, "M"), text(readonly, "K"), text(n, "M")),
        (text(n, "M"), text(readonly, "M"), text(n, "K")),
    ] {
        assert_silent(&[file("a.ts", &base, &making, &using), user(DEFAULT_USER)]);
    }
}

#[test]
fn an_import_of_what_is_not_exported_is_silent() {
    // These are errors already.
    let named = "import { K } from './a'\nexport function f(k: K) { k.n = 2 }\n";
    assert_silent(&pair(DEFAULT, named));
    assert_silent(&pair(DEFAULT, NS_USER));
    assert_silent(&pair(NAMED, DEFAULT_USER));
}

#[test]
fn a_shadowed_namespace_is_silent() {
    for text in [
        "export function f(a: any, k: a.K) { k.n = 2 }",
        "export function f(k: a.K) { const a = 1; k.n = 2 }",
        "export function f() { const a = 1; const k: a.K = null!; k.n = 2 }",
        "export function f({ a }: any, k: a.K) { k.n = 2 }",
        "export function f<a>(k: a.K) { k.n = 2 }",
        "namespace M { namespace a { export class K { n = 1 } }\nexport function f(k: a.K) { k.n = 2 } }",
        "namespace N.a { export class K { n = 1 } }\nexport function f(k: a.K) { k.n = 2 }",
        "namespace N.a { export class K { n = 1 }\nexport function f(k: a.K) { k.n = 2 } }",
        // The namespace as a value.
        "export function f(k: a.K) { g(a); k.n = 2 }\ndeclare function g(x: any): void",
    ] {
        assert_silent(&spaced(text));
    }
}

#[test]
fn a_shadowed_default_import_is_silent() {
    for text in [
        "export function f<K extends { n: number }>(k: K) { k.n = 2 }",
        "export function f() { class K { n = 1 }\nconst k: K = new K(); k.n = 2 }",
        "namespace M { interface K { n: number }\nexport function f(k: K) { k.n = 2 } }",
    ] {
        assert_silent(&defaulted(text));
    }
}

#[test]
fn a_barrel_file_or_a_path_alias_is_silent() {
    for (texts, using) in FORMS {
        for source in ["./index", ".", "@/a", "a"] {
            let text = using.replace("'./a'", &format!("'{source}'"));
            for barrel in [
                "export * from './a'\n",
                "export { K } from './a'\n",
                "export { default } from './a'\n",
            ] {
                let mut files = pair(texts, &text);
                // Changed, so that the merge sees it.
                files.push(file(
                    "index.ts",
                    barrel,
                    barrel,
                    &format!("{barrel}export const z = 1\n"),
                ));
                assert_silent(&files);
            }
        }
        // `./a` may be either file.
        let mut files = pair(texts, using);
        files.push(same("a/index.ts", texts.0));
        assert_silent(&files);
    }
}

#[test]
fn a_use_that_was_already_broken_or_is_not_new_is_silent() {
    for (texts, using) in FORMS {
        let (before, after) = texts;
        let u = |base: &str, making: &str, with: &str| {
            vec![home(texts), file("u.ts", base, making, with)]
        };
        // In the base, on both sides, and only on the readonly side.
        assert_silent(&u(using, using, using));
        assert_silent(&u(using, using, &format!("{using}export const z = 1\n")));
        assert_silent(&u(U, using, using));
        assert_silent(&u(U, using, U));
        // It was `readonly` before, or the writing side made it so too.
        assert_silent(&[same("a.ts", after), user(using)]);
        assert_silent(&[file("a.ts", before, after, after), user(using)]);
        // The readonly side has such a write in another file.
        for path in ["c.ts", "d/c.ts"] {
            let theirs = if path == "c.ts" {
                using.to_string()
            } else {
                using.replace("'./a'", "'../a'")
            };
            let mut files = pair(texts, using);
            files.push(file(path, U, &theirs, U));
            assert_silent(&files);
        }
        // Only the import or the annotation is new, not the write.
        let old = using.replace("'./a'", "'./b'");
        assert_silent(&u(&old, &old, using));
        let old = using.replace("k: a.K", "k: any").replace("k: K", "k: any");
        assert_silent(&u(&old, &old, using));
    }
    let mut files = pair(DEFAULT, DEFAULT_USER);
    let other = "import L from './a'\nexport function g(l: L) { l.n = 3 }\n";
    files.push(file("c.ts", U, other, U));
    assert_silent(&files);
}

#[test]
fn an_old_write_under_a_namespace_that_was_unclear_is_silent() {
    let old = "import * as a from './a'\nexport function f(k: a.K) { k.n = 2 }\n\nexport const p = 1\n\nexport const q = [a]\n";
    let new = "import * as a from './a'\nexport function f(k: a.K) { k.n = 2 }\n\nexport const p = 1\n\nexport function g(o: any) { o.n = 1 }\n";
    assert_silent(&[home(NAMED), file("u.ts", old, old, new)]);
}

#[test]
fn the_other_doubts_still_count() {
    for text in [
        "export class L extends a.K {}\nexport function f(k: a.K) { if (k instanceof a.K) { k.n = 2 } }",
        "export function f(k: a.K, l: any) { k = l; k.n = 2 }",
        "export function f(k: a.K) {\n  // @ts-ignore\n  k.n = 2\n}",
        "export function f(k: a.K[]) { k.n = 2 }",
        "export function f(k: a.K | null) { k.n = 2 }",
        "export function f(k: a.L) { k.n = 2 }",
        "export function f(k: a.b.K) { k.n = 2 }",
        "export function f(k: b.K) { k.n = 2 }",
        "export function f(k: a.K) { return k.n === 2 }",
    ] {
        assert_silent(&spaced(text));
        let text = text.replace("a.K", "K").replace("a.L", "L");
        assert_silent(&defaulted(&text));
    }
}

#[test]
fn an_extended_interface_is_silent() {
    let named = (
        "export interface K {\n  n: number\n}\n",
        "export interface K {\n  readonly n: number\n}\n",
    );
    let default = (
        "export default interface K {\n  n: number\n}\n",
        "export default interface K {\n  readonly n: number\n}\n",
    );
    assert_broken_in(&pair(named, NS_USER), "u.ts", "k.n = 2");
    let text = format!("{NS_USER}export interface L extends a.K {{ m: 1 }}\n");
    assert_silent(&pair(named, &text));
    // Also where the class has a name of its own as well.
    let text = "import { K as M } from './a'\nimport * as a from './a'\nexport interface L extends a.K { m: 1 }\nexport function f(k: M) { k.n = 2 }\n";
    assert_silent(&pair(named, text));
    let text = format!("{DEFAULT_USER}export interface L extends K {{ m: 1 }}\n");
    assert_silent(&pair(default, &text));
}
