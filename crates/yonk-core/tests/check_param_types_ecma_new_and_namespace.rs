//! A TypeScript `new K('x')` or `a.f('x')` (after `import * as a`) one side
//! adds with a literal of a parameter's old type, which the other side changed
//! (bead yonk-1lp83.347). Every case runs in both side orders.
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, base, the version of the side that changes the
/// parameter (`x`) and the version of the side that adds a call (`y`).
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const K: &str = "export class K {
  constructor(readonly n: string) {}
}
";
const F: &str = "export function f(n: string): string {
  return n;
}
";
const F_NUMBER: &str = "export function f(n: number): string {
  return String(n);
}
";
const NO_USE: &str = "export const u = 0;\n";
const CTOR: &str = "X changed parameter 1 of the constructor of `K` from `string` to `number`, but Y added `new K('x')`";
const CALL: &str = "X changed parameter 1 of `f` from `string` to `number`, but Y added `a.f('x')`";

/// The merge's tree beyond its own files.
struct Repo<'a>(&'a [(&'a str, &'a str)]);

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.0.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// The findings, with `x` as ours and then as theirs; with the unchanged files
/// `repo`, if any.
fn both_orders(name: &str, files: &[File], repo: Option<&Repo>) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let texts: Vec<[String; 4]> = files
            .iter()
            .map(|&(path, base, x, y)| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (x, y),
                    MergeSide::Theirs => (y, x),
                };
                let merged = merge_lines(base, ours, theirs, &Labels::default());
                assert!(merged.is_clean(), "{name}: {}", merged.text);
                let all = [base.into(), ours.into(), theirs.into(), merged.text];
                for text in &all {
                    let parsed = parse_entities(Language::TypeScript, text);
                    assert!(parsed.is_ok(), "{name} {path}: {parsed:?}\n{text}");
                }
                all
            })
            .collect();
        let versions: Vec<FileVersions> = files
            .iter()
            .zip(&texts)
            .map(|(file, [base, ours, theirs, merged])| FileVersions {
                path: file.0,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        let mut found = match repo {
            Some(repo) => check_merge_in(&versions, repo),
            None => check_merge(&versions),
        };
        // The advice to review an entity both sides edited is not a break.
        found.retain(|f| f.kind != FindingKind::BothEdited);
        (side, found)
    })
}

/// Exactly one finding, for `symbol` on `path`, with `message` (X and Y are
/// the sides).
fn assert_reported(name: &str, files: &[File], path: &str, symbol: &str, message: &str) {
    for (side, found) in both_orders(name, files, None) {
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = message.replacen('X', x, 1).replacen('Y', y, 1);
        assert_eq!(found.len(), 1, "{name}: {found:?}");
        let f = &found[0];
        assert_eq!(f.message, want, "{name}");
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::MissingField, "{name}");
        assert_eq!(f.side, Some(side), "{name}");
        assert_eq!(f.path.as_deref(), Some(path), "{name}");
        assert_eq!(f.symbol, symbol, "{name}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (_, found) in both_orders(name, files, None) {
        assert!(found.is_empty(), "{name}: {found:?}");
    }
}

/// `n: string` made `n: number`.
fn to_number(base: &str) -> String {
    let x = base.replace("n: string", "n: number");
    assert_ne!(base, x);
    x
}

/// `a.ts` changed by x, and `u.ts` added to by y.
fn added<'a>(base: &'a str, x: &'a str, user: &'a str) -> [File<'a>; 2] {
    [("a.ts", base, x, base), ("u.ts", NO_USE, NO_USE, user)]
}

/// A user of `K` that ends with `code`.
fn by_name(code: &str) -> String {
    format!("import {{ K }} from './a';\n\n{code}\n")
}

/// A user of the namespace `a` that ends with `code`.
fn by_space(code: &str) -> String {
    format!("import * as a from './a';\n\n{code}\n")
}

/// `K` and `f` with these parameters.
fn takes(parameters: &str) -> [String; 2] {
    [
        format!("export class K {{\n  constructor({parameters}) {{}}\n}}\n"),
        format!("export function f({parameters}) {{\n  return 1;\n}}\n"),
    ]
}

#[test]
fn the_beads_cases_are_reported() {
    let base = "import { K } from './a';\n\nexport type Z = K;\n";
    let y = format!("{base}\nexport const k = new K('x');\n");
    let files = [("a.ts", K, &*to_number(K), K), ("b.ts", base, base, &*y)];
    assert_reported("ts-param-ctor", &files, "b.ts", "K", CTOR);

    let base = "import * as a from './a';\n\nexport const z = a;\n";
    let y = format!("{base}\nexport const k = a.f('x');\n");
    let files = [("a.ts", F, F_NUMBER, F), ("b.ts", base, base, &*y)];
    assert_reported("ts-param-namespace", &files, "b.ts", "f", CALL);
}

#[test]
fn class_forms() {
    let user = by_name("new K('x');");
    for (name, base) in [
        ("one line", "export class K { constructor(n: string) {} }\n"),
        ("export clause", "class K {\n  constructor(n: string) {}\n}\n\nexport { K };\n"),
        ("public", "export class K {\n  public constructor(n: string) {}\n}\n"),
        (
            "own constructor beside extends",
            "class B {}\n\nexport class K extends B {\n  constructor(n: string) {\n    super();\n  }\n}\n",
        ),
        (
            "other members",
            "export class K {\n  static a = 1;\n  constructor(private n: string) {}\n  m(s: string) {}\n}\n",
        ),
    ] {
        assert_reported(name, &added(base, &to_number(base), &user), "u.ts", "K", CTOR);
    }
}

#[test]
fn call_forms() {
    let x = to_number(K);
    let long = "x".repeat(70);
    let aliased = "import { K as L } from './a';\n\nnew L('x');\n";
    for (name, user, quoted) in [
        ("aliased", aliased.to_string(), "new L('x')"),
        ("namespace", by_space("new a.K('x');"), "new a.K('x')"),
        ("long", by_name(&format!("new K('{long}');")), "new K(..)"),
        ("long, namespace", by_space(&format!("new a.K('{long}');")), "new a.K(..)"),
        (
            "beside harmless uses",
            by_name("export const all = [K, { K }];\ntype T = typeof K;\nnew K('x');"),
            "new K('x')",
        ),
    ] {
        let want = CTOR.replace("new K('x')", quoted);
        assert_reported(name, &added(K, &x, &user), "u.ts", "K", &want);
    }
    let default = "import d, * as a from './a';\n\na.f('x');\n";
    for (name, user, quoted) in [
        ("optional", by_space("a?.f('x');"), "a?.f('x')"),
        ("long", by_space(&format!("a.f('{long}');")), "a.f(..)"),
        ("beside a default import", default.to_string(), "a.f('x')"),
        (
            "beside other members",
            by_space("type T = a.T;\ntype G = typeof a.f;\na.g(a.h);\na.f('x');"),
            "a.f('x')",
        ),
    ] {
        let want = CALL.replace("a.f('x')", quoted);
        assert_reported(name, &added(F, F_NUMBER, &user), "u.ts", "f", &want);
    }
}

#[test]
fn a_second_parameter_is_reported() {
    let [k, f] = takes("m: number, n: string");
    let want = CTOR
        .replace("parameter 1", "parameter 2")
        .replace("K('x')", "K(1, 'x')");
    let user = by_name("new K(1, 'x');");
    assert_reported("K", &added(&k, &to_number(&k), &user), "u.ts", "K", &want);
    let want = CALL
        .replace("parameter 1", "parameter 2")
        .replace("f('x')", "f(1, 'x')");
    let user = by_space("a.f(1, 'x');");
    assert_reported("f", &added(&f, &to_number(&f), &user), "u.ts", "f", &want);
}

#[test]
fn a_new_in_the_home_file_is_reported() {
    let base = format!("{K}\nexport const one = 1;\nexport const two = 2;\n");
    let y = format!("{base}export const k = new K('x');\n");
    let files = [("a.ts", &*base, &*to_number(&base), &*y)];
    assert_reported("home", &files, "a.ts", "K", CTOR);
}

#[test]
fn types_that_may_take_the_literal_are_silent() {
    for new in ["string | number", "any", "unknown", "Name", "'x' | number"] {
        let (old, new) = (takes("n: string"), takes(&format!("n: {new}")));
        let users = [by_name("new K('x');"), by_space("a.f('x');")];
        for ((old, new), user) in old.iter().zip(&new).zip(&users) {
            assert_silent(new, &added(old, new, user));
        }
    }
}

#[test]
fn overloads_and_generics_are_silent() {
    for (name, base) in [
        (
            "constructor overloads",
            "export class K {\n  constructor(s: string);\n  constructor(n: string) {}\n}\n",
        ),
        ("generic class", "export class K<T> {\n  constructor(n: string) {}\n}\n"),
    ] {
        for user in [by_name("new K('x');"), by_space("new a.K('x');")] {
            assert_silent(name, &added(base, &to_number(base), &user));
        }
    }
    let user = by_space("a.f('x');");
    let overloads = "export function f(s: string): void;\nexport function f(n: string): void {}\n";
    assert_silent("overloads", &added(overloads, &to_number(overloads), &user));
    let generic = "export function f<T>(n: string): void {}\n";
    assert_silent("generic", &added(generic, &to_number(generic), &user));
}

#[test]
fn unclear_classes_are_silent() {
    for (name, base) in [
        (
            "inherited",
            "class B {\n  constructor(n: string) {}\n}\n\nexport class K extends B {}\n",
        ),
        ("abstract", "export abstract class K {\n  constructor(n: string) {}\n}\n"),
        ("private", "export class K {\n  private constructor(n: string) {}\n}\n"),
        ("protected", "export class K {\n  protected constructor(n: string) {}\n}\n"),
        ("static", "export class K {\n  static constructor(n: string) {}\n}\n"),
        ("quoted", "export class K {\n  'constructor'(n: string) {}\n}\n"),
        ("not exported", "class K {\n  constructor(n: string) {}\n}\n"),
        ("another class", "export class K {}\n\nclass L {\n  constructor(n: string) {}\n}\n"),
    ] {
        for user in [by_name("new K('x');"), by_space("new a.K('x');")] {
            assert_silent(name, &added(base, &to_number(base), &user));
        }
    }
}

#[test]
fn unclear_uses_of_a_class_are_silent() {
    let x = to_number(K);
    for code in [
        "new K<string>('x');",
        "new K;",
        "new K();",
        "K('x');",
        "const g = (K: any) => new K('x');",
        "function g() {\n  class K {\n    constructor(o: any) {}\n  }\n  new K('x');\n}",
        "class L extends K {}\nnew K('x');",
        "// @ts-ignore\nnew K('x');",
        "new K('x' as any);",
    ] {
        assert_silent(code, &added(K, &x, &by_name(code)));
    }
    let types = "import type { K } from './a';\n\nnew K('x');\n";
    assert_silent("import type", &added(K, &x, types));
}

#[test]
fn unclear_namespaces_are_silent() {
    for code in [
        "g(a);\na.f('x');",
        "export const o = { a };\na.f('x');",
        "export const o = [a];\na.f('x');",
        "a['g'];\na.f('x');\nexport { a };",
        "const { f } = a;\na.f('x');",
        "const g = (a: any) => a.f('x');",
        "const g = (h: any) => h;\ng(a => a.f('x'));",
        "function g(h: any) {\n  const a = h;\n  a.f('x');\n}",
        "namespace N {\n  namespace a.b {}\n  a.f('x');\n}",
        "declare module './a' {\n  export function f(n: string): string;\n}\na.f('x');",
        "// @ts-ignore\na.f('x');",
        "// @ts-expect-error\na.f('x');",
        "a['f']('x');",
        "a.f<string>('x');",
        "new a.f('x');",
        "a.g.f('x');",
    ] {
        assert_silent(code, &added(F, F_NUMBER, &by_space(code)));
    }
    let nocheck = format!("// @ts-nocheck\n{}", by_space("a.f('x');"));
    assert_silent("nocheck", &added(F, F_NUMBER, &nocheck));
    for import in [
        "import type * as a from './a';",
        "import * as a from './b';",
        "import * as a from 'a';",
        "import a from './a';",
    ] {
        assert_silent(import, &added(F, F_NUMBER, &format!("{import}\n\na.f('x');\n")));
    }
    let hidden = F.replace("export ", "");
    let user = by_space("a.f('x');");
    assert_silent("not exported", &added(&hidden, &to_number(&hidden), &user));
}

#[test]
fn breaks_the_merge_did_not_cause_are_silent() {
    let k = to_number(K);
    let (new, call) = (by_name("new K('x');"), by_space("a.f('x');"));
    for (base, x, user) in [(K, &*k, &*new), (F, F_NUMBER, &*call)] {
        let home = ("a.ts", base, x, base);
        assert_silent("one side", &[home, ("u.ts", NO_USE, user, NO_USE)]);
        assert_silent("in base", &[home, ("u.ts", user, user, user)]);
        let both = [("a.ts", base, x, x), ("u.ts", NO_USE, NO_USE, user)];
        assert_silent("both changed the type", &both);
        let another = [
            home,
            ("b.ts", user, user, user),
            ("u.ts", NO_USE, NO_USE, user),
        ];
        assert_silent("x broke another call", &another);
    }
}

/// An unclear namespace in some file must not hide a call by name.
#[test]
fn an_unclear_namespace_hides_no_other_finding() {
    let want = CALL.replace("a.f(", "f(");
    let user = "import { f } from './a';\n\nf('x');\n";
    for code in ["g(a);\na.f;", "g(a);\na.f(1);", "// @ts-ignore\na.f;"] {
        let other = by_space(code);
        let files = [
            ("a.ts", F, F_NUMBER, F),
            ("t.ts", NO_USE, &*other, NO_USE),
            ("u.ts", NO_USE, NO_USE, user),
        ];
        assert_reported(code, &files, "u.ts", "f", &want);
    }
}

/// `./a` is `a.ts` before `a/index.ts`.
#[test]
fn a_file_that_shadows_the_index_is_silent() {
    let k = to_number(K);
    for (base, x, user) in [
        (F, F_NUMBER, by_space("a.f('x');")),
        (K, &*k, by_space("new a.K('x');")),
        (K, &*k, by_name("new K('x');")),
    ] {
        let files = [
            ("a/index.ts", base, x, base),
            ("u.ts", NO_USE, NO_USE, &*user),
        ];
        let count = |repo: &[(&str, &str)]| {
            both_orders(&user, &files, Some(&Repo(repo))).map(|(_, found)| found.len())
        };
        assert_eq!(count(&[]), [1, 1], "{user}");
        assert_eq!(count(&[("a.ts", base)]), [0, 0], "{user}");
    }
}
