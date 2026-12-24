//! One side deletes a top-level TS/JS definition, the other adds an identifier
//! with its name: a member, key, attribute or a name the file binds itself is
//! no use of it, everything that may be is (bead yonk-1lp83.36). Every case
//! runs in both side orders.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

const DEF: &str = "export const slug = 1;\nexport const other = 2;\n";
const KEEP: &str = "export const keep = 1;\n";

/// A file of the merge: its path, and its text in base, on the side that
/// deletes, and on the side that adds.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

/// The findings of a merge in which every file was changed by one side only.
fn findings(files: &[File], remover: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&(path, base, removing, adding)| {
            let (ours, theirs) = match remover {
                MergeSide::Ours => (removing, adding),
                MergeSide::Theirs => (adding, removing),
            };
            let merged = if removing == base { adding } else { removing };
            assert!(removing == base || adding == base, "{path}");
            let lang = Language::from_path(Path::new(path)).unwrap();
            for text in [base, removing, adding] {
                let parsed = parse_entities(lang, text);
                assert!(parsed.is_ok(), "{path}: {parsed:?}\n{text}");
            }
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

/// The merge has a broken reference to `symbol` in each of `paths`, blamed on
/// the deleting side, and nothing else.
#[track_caller]
fn assert_broken(files: &[File], symbol: &str, paths: &[&str]) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(files, side);
        let got: Vec<_> = found
            .iter()
            .map(|f| (f.kind, f.path.as_deref(), f.symbol.as_str(), f.side))
            .collect();
        let want: Vec<_> = paths
            .iter()
            .map(|p| (FindingKind::BrokenReference, Some(*p), symbol, Some(side)))
            .collect();
        assert_eq!(got, want, "deleted by {side:?}\n{files:#?}\n{found:#?}");
    }
}

/// `def.ts` without its first line, the definition.
fn without_first_line(def: &str) -> &str {
    def.split_once('\n').unwrap().1
}

/// `code` added to `path`, while the first line of `def`, which defines
/// `symbol`, is deleted from `def.ts`.
#[track_caller]
fn assert_added(def: &str, symbol: &str, path: &str, code: &str, reported: bool) {
    let adding = format!("{KEEP}{code}\n");
    let files = [
        ("def.ts", def, without_first_line(def), def),
        (path, KEEP, KEEP, adding.as_str()),
    ];
    let paths: &[&str] = if reported { &[path] } else { &[] };
    assert_broken(&files, symbol, paths);
}

#[track_caller]
fn assert_foreign(path: &str, code: &str) {
    assert_added(DEF, "slug", path, code, false);
}

#[track_caller]
fn assert_use(path: &str, code: &str) {
    assert_added(DEF, "slug", path, code, true);
}

#[test]
fn the_false_alarms_of_the_bead_are_gone() {
    for code in [
        "export function f(a: { slug: number }) { return a.slug; }",
        "export function g(a: any) { const { slug: s } = a; return s; }",
        "export interface F { slug: string }",
        "export const meta = { slug: \"form\" };",
    ] {
        assert_foreign("use.ts", code);
        assert_foreign("use.tsx", code);
    }
    for code in [
        "export function f(a) { return a.slug; }",
        "export function g(a) { const { slug: s } = a; return s; }",
        "export const meta = { slug: \"form\" };",
    ] {
        assert_foreign("use.js", code);
    }
    let jsx = "export function Form() { return <button slug>go</button>; }";
    assert_foreign("use.tsx", jsx);
    assert_foreign("use.jsx", jsx);
}

#[test]
fn members_and_labels_are_no_use() {
    for code in [
        // Not at the top level, where the member would define the name.
        "export function f() { return class { slug = 1; }; }",
        "export function f() { return class { slug() { return this.slug; } }; }",
        "export function f() { abstract class C { abstract slug(): void; } }",
        "export interface F { slug(): void; readonly b?: { slug: string } }",
        "export type T = [slug: string];",
        "export type T = { [slug: string]: number };",
        "export type T = Post['x'] & a.slug;",
        "export const k = { a: { slug: 1, get b() { return 2; } } };",
        "export const k = { slug() {}, b: 1 };",
        "export const k = a?.b!.slug + (a as any).slug + a.b().slug;",
        "export const k = window.location.slug;",
        "export { keep as slug };",
    ] {
        assert_foreign("use.ts", code);
    }
    for code in [
        "export const k = <slug>go</slug>;",
        "export const k = <a x:slug=\"1\" />;",
        "export const k = <keep.slug />;",
    ] {
        assert_foreign("use.tsx", code);
    }
    // The variable, not a tag.
    assert_use("use.tsx", "export const k = <slug.b />;");
}

#[test]
fn names_the_file_binds_are_no_use() {
    for code in [
        "export function f(slug) { return slug; }",
        "export function f({ slug }) { return { slug }; }",
        "export function f({ slug = 1, ...b }, c = slug) { return slug + c; }",
        "export const f = slug => slug;",
        "export const f = ([slug]) => slug;",
        "export function f(a) { const slug = a.slug; return slug; }",
        "export function f(a) { const { slug } = a; return () => slug; }",
        "export function f(a) { const { b: { slug } } = a; return slug; }",
        "export function f(a) { if (a) { var slug = 1; } return slug; }",
        "export function f(a) { let slug; ({ slug } = a); return slug; }",
        "export function f() { try { f(); } catch (slug) { throw slug; } }",
        "export function f(a) { for (const slug of a) { f(slug); } }",
        "export function f(a) { for (let slug = 0; slug < a; slug++) {} }",
        "export function f() { function slug() { slug(); } return slug; }",
        "export const f = function slug() { return slug; };",
        "import { a as slug } from './a';\nexport const k = slug(1);",
        "import * as slug from './a';\nexport const k = slug;",
        "if (keep) { const { slug } = keep; f(slug); }",
    ] {
        assert_foreign("use.js", code);
        assert_foreign("use.ts", code);
    }
    for code in [
        "export class C { constructor(private slug: string) { f(slug); } }",
        "export function f(slug: any): slug is string { return !!slug; }",
        "export type F = (slug: string) => void;",
    ] {
        assert_foreign("use.ts", code);
    }
}

#[test]
fn uses_of_the_definition_are_reported() {
    for code in [
        "import { slug } from './def';\nexport const k = slug;",
        "import { slug } from './def';",
        "import { slug as s } from './def';\nexport const k = s;",
        "import slug from './slug';",
        "import { default as slug } from './slug';",
        "export { slug } from './def';",
        "export { slug };",
        "export const k = slug;",
        "export const k = { slug };",
        "export const k = { slug: slug };",
        "export const k = { [slug]: 1 };",
        "export const k = slug.b;",
        "export function f(a) { ({ slug } = a); }",
        "export function f(a) { for (slug of a) {} }",
        "export function f(a = slug) { var slug; }",
        "export function f(slug) { return slug; }\nexport const k = slug;",
        "export function f() { { const slug = 1; } return slug; }",
    ] {
        assert_use("use.js", code);
        assert_use("use.ts", code);
    }
}

#[test]
fn members_of_a_module_are_reported() {
    for code in [
        "import * as ns from './def';\nexport const k = ns.slug;",
        "import * as ns from './def';\nexport const { slug: s } = ns;",
        "import * as ns from './def';\nexport function f() { const { slug } = ns; return 1; }",
        "import * as ns from './def';\nconst all = { ...ns };\nexport const k = all.slug;",
        "import * as ns from './def';\nexport const k = vi.mocked(ns).slug;",
        "import def from './def';\nexport const k = def.slug;",
        "export const k = require('./def').slug;",
        "const { slug } = require('./def');",
        "const def = require('./def');\nconst d = def;\nexport const k = d.slug;",
        "export function f() { const slug = require('./slug'); }",
        "export async function f() { return (await import('./def')).slug; }",
        "export async function f() { const d = await import('./def'); return d.slug; }",
        "export async function f() { let d; d = await import('./def'); return d.slug; }",
        "export const k = import('./def').then(m => m.slug);",
        "export const k = import('./def').then(({ slug }) => 1);",
        "export const k = import('./def').then(function (m) { return m.slug; });",
        "const p = import('./def');\nexport const k = p.then(m => m.slug);",
        "vi.mock('./def', () => ({ slug: vi.fn() }));",
        "vi.mock(import('./def'), async (o) => { return { ...(await o()), slug: 1 }; });",
        "jest.mock('./def', () => { const slug = 1; return { slug }; });",
        "mock.module('./def', () => ({ slug() {} }));",
        "exports.slug = 1;",
    ] {
        assert_use("use.js", code);
        assert_use("use.ts", code);
    }
    for code in [
        "import * as ns from './def';\nexport type T = ns.slug;",
        "import * as ns from './def';\nexport type T = typeof ns.slug;",
        "import ns = require('./def');\nexport const k = ns.slug;",
        "export type T = typeof import('./def').slug;",
        "export function f(d: typeof import('./def')) { return d.slug; }",
    ] {
        assert_use("use.ts", code);
    }
    assert_use(
        "use.tsx",
        "import * as ns from './def';\nexport const k = <ns.slug />;",
    );
}

/// What looks like the forms above but is no module.
#[test]
fn members_near_a_module_are_no_use() {
    for code in [
        "import * as React from 'react';\nexport const k = React.useContext(C).slug;",
        "import * as React from 'react';\nexport const F = React.memo(({ slug }) => slug);",
        "import { form } from './def';\nexport const k = form.slug;",
        "import post from './post';\nexport const k = post.slug;",
        "vi.mock('./def', () => ({ other: { slug: 1 } }));",
        "it('works', () => { f({ slug: 1 }); });",
        "export const k = fetchPost().then(({ slug }) => slug);",
    ] {
        assert_foreign("use.js", code);
    }
}

#[test]
fn a_namespace_from_a_barrel_file_holds_the_module() {
    let adding =
        format!("{KEEP}import {{ form }} from './barrel';\nexport const k = form.slug;\n");
    let barrel = "export * as form from './def';\n";
    let changed = "export * as form from './def';\nexport const b = 1;\n";
    let files = [
        ("def.ts", DEF, without_first_line(DEF), DEF),
        ("barrel.ts", barrel, barrel, changed),
        ("use.ts", KEEP, KEEP, adding.as_str()),
    ];
    assert_broken(&files, "slug", &["use.ts"]);
}

#[test]
fn types_and_values_are_told_apart() {
    let def = "export type Slug = string;\nexport const other = 2;\n";
    for (code, reported) in [
        ("export function f(Slug: Slug) {}", true),
        ("export function f(a: Slug) {}", true),
        ("export type T = { [Slug in Slug]: 1 };", true),
        ("export type T<A> = A extends infer Slug ? 1 : Slug;", true),
        ("export function f<Slug>(a: Slug): Slug { return a; }", false),
        ("export type T<A> = { [Slug in keyof A]: Slug };", false),
        ("export type T<A> = A extends infer Slug ? Slug : 1;", false),
        ("export function f() { type Slug = 1; let a: Slug; }", false),
        ("export function f() { class Slug {} return Slug; }", false),
        // It may add to the deleted one.
        (
            "declare module './def' { interface Slug { a: 1 } }",
            true,
        ),
    ] {
        assert_added(def, "Slug", "use.ts", code, reported);
    }
}

#[test]
fn only_the_real_uses_are_counted() {
    let adding = format!("{KEEP}export const k = {{ slug: slug }};\n");
    let files = [
        ("def.ts", DEF, without_first_line(DEF), DEF),
        ("use.ts", KEEP, KEEP, adding.as_str()),
    ];
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(&files, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("added 1 use of it"), "{found:?}");
    }
}

/// A foreign use only the deleting side has must not make up for a real one.
#[test]
fn a_foreign_use_of_the_deleting_side_hides_nothing() {
    let base = "export const a = 1;\n\nexport const b = 1;\n\nexport const c = 1;\n";
    let removing = base.replace("a = 1", "a = keep.slug");
    let adding = base.replace("c = 1", "c = slug");
    let merged = removing.replace("c = 1", "c = slug");
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let pick = |removing: &'static str, adding: &'static str| match side {
            MergeSide::Ours => (removing, adding),
            MergeSide::Theirs => (adding, removing),
        };
        let (ours, theirs) = pick(without_first_line(DEF), DEF);
        let def = FileVersions {
            path: "def.ts",
            base: DEF,
            ours,
            theirs,
            merged: without_first_line(DEF),
        };
        let (ours, theirs) = match side {
            MergeSide::Ours => (&removing, &adding),
            MergeSide::Theirs => (&adding, &removing),
        };
        let user = FileVersions {
            path: "use.ts",
            base,
            ours,
            theirs,
            merged: &merged,
        };
        let found = check_merge(&[def, user]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("use.ts"));
        assert_eq!((found[0].symbol.as_str(), found[0].side), ("slug", Some(side)));
    }
}

#[test]
fn a_name_that_was_also_a_member_is_not_filtered() {
    let def = "export function slug() {}\n";
    let class = "export class C {\n  slug() {}\n  other() {}\n}\n";
    let bare_class = "export class C {\n  other() {}\n}\n";
    let adding = format!("{KEEP}export const k = (c) => c.slug();\n");
    let files = [
        ("def.ts", def, "", def),
        ("class.ts", class, bare_class, class),
        ("use.js", KEEP, KEEP, adding.as_str()),
    ];
    assert_broken(&files, "slug", &["use.js"]);
}

/// Merges whose texts may not even parse: nothing here may panic, or take long.
#[test]
fn hostile_texts_do_not_panic() {
    let n = 3000;
    for code in [
        format!("const k = {}slug{};", "(".repeat(n), ")".repeat(n)),
        format!("const k = {}1{};", "{ slug: ".repeat(n), " }".repeat(n)),
        format!("const k = {}slug{};", "[".repeat(n), "]".repeat(n)),
        format!("const k = a{};", ".slug".repeat(n)),
        format!("const {}slug{} = a;", "{ slug: ".repeat(n), " }".repeat(n)),
        format!("{}slug{}", "(slug) => { ".repeat(n), " }".repeat(n)),
        "const { slug = ; function (slug".to_string(),
        "import { slug as } from; export { as slug } from".to_string(),
        "const é = { slug: 'ü' }; // 日本 slug\nf(é.slug, 日本.slug);".to_string(),
        "slug".to_string(),
    ] {
        for path in ["use.ts", "use.tsx", "use.js"] {
            check_merge(&[
                FileVersions {
                    path: "def.ts",
                    base: DEF,
                    ours: without_first_line(DEF),
                    theirs: DEF,
                    merged: without_first_line(DEF),
                },
                FileVersions {
                    path,
                    base: "",
                    ours: "",
                    theirs: &code,
                    merged: &code,
                },
            ]);
        }
    }
}
