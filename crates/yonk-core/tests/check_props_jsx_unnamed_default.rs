//! An element of a default export without a name, that one side adds without a
//! prop the other side made required, or with one it removed (bead
//! yonk-1lp83.244). Every case runs in both side orders.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, base, the version of the side that changes the props
/// (`x`) and the version of the side that adds an element (`y`).
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const FN: &str = "export default function (p: { a?: string }) {
  return <p />;
}
";
const FN_A: &str = "export default function (p: { a: string }) {
  return <p />;
}
";
const ARROW: &str = "export default (p: { a?: string }) => <p />;
";
const ARROW_A: &str = "export default (p: { a: string }) => <p />;
";
const U: &str = "export const u = 0;
";
const USE: &str = "import A from './a.js';
export const v = () => <A />;
";
const NEEDS_A: &str =
    "X made `a` a required prop of the default export of `a.tsx`, but Y added `<A>` without it";

/// The findings of this check, with `x` as ours and then as theirs.
fn both_orders(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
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
                    let parsed = parse_entities(Language::Tsx, text);
                    assert!(parsed.is_ok(), "{name} {path}: {parsed:?}\n{text}");
                }
                all
            })
            .collect();
        let paths: Vec<&str> = files.iter().map(|f| f.0).collect();
        (side, run(&paths, &texts))
    })
}

fn run(paths: &[&str], texts: &[[String; 4]]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = paths
        .iter()
        .zip(texts)
        .map(|(path, [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    let mut found = check_merge(&versions);
    // The advice to review an entity both sides edited is not a break.
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

/// Exactly one finding, on `path`, with `message` (X and Y are the sides).
fn assert_reported(name: &str, files: &[File], path: &str, symbol: &str, message: &str) {
    for (side, found) in both_orders(name, files) {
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
    for (_, found) in both_orders(name, files) {
        let found: Vec<_> = found
            .iter()
            .filter(|f| f.kind == FindingKind::MissingField)
            .collect();
        assert!(found.is_empty(), "{name}: {found:?}");
    }
}

/// `a.tsx` changed by x, and `u.tsx` changed by y.
fn added<'a>(base: &'a str, x: &'a str, user: &'a str) -> [File<'a>; 2] {
    [("a.tsx", base, x, base), ("u.tsx", U, U, user)]
}

/// Reported in `u.tsx` with the usual message.
fn assert_needs_a(name: &str, base: &str, x: &str, user: &str) {
    let files = added(base, x, user);
    assert_reported(name, &files, "u.tsx", "default", NEEDS_A);
}

#[test]
fn the_beads_cases_are_reported_once() {
    assert_needs_a("jsx-default-fn", FN, FN_A, USE);
    assert_needs_a("jsx-default-arrow", ARROW, ARROW_A, USE);
}

/// `@` is what makes the prop optional.
#[test]
fn reported_components() {
    for (name, text) in [
        ("async", "export default async function (p: { a@: string }) {\n  return <p />;\n}\n"),
        ("destructured", "export default ({ a }: { a@: string }) => <p>{a}</p>;\n"),
        ("alias", "type P = { a@: string };\nexport default (p: P) => <p />;\n"),
        (
            "interface",
            "export interface P { a@: string }\nexport default function (p: P) {\n  return <p />;\n}\n",
        ),
        (
            "beside a named component",
            "export function B(p: { z: string }) {\n  return <p />;\n}\nexport default (p: { a@: string }) => <p />;\n",
        ),
    ] {
        let (base, x) = (text.replace('@', "?"), text.replace('@', ""));
        assert_needs_a(name, &base, &x, USE);
    }
}

#[test]
fn reported_imports() {
    let y = "import { default as A } from './a';\nexport const v = () => <A />;\n";
    assert_needs_a("default as", ARROW, ARROW_A, y);
    let y = "import A, { other } from './a';\nexport const v = () => <A>x</A>;\n";
    assert_needs_a("with a body", ARROW, ARROW_A, y);
    let y = "import * as N from './a';\nexport const v = () => <N.default />;\n";
    let message = NEEDS_A.replace("<A>", "<N.default>");
    let files = added(ARROW, ARROW_A, y);
    assert_reported("namespace", &files, "u.tsx", "default", &message);
}

#[test]
fn the_index_of_a_directory_is_followed() {
    let y = USE.replace("./a.js", "./card");
    let files = [
        ("card/index.tsx", ARROW, ARROW_A, ARROW),
        ("u.tsx", U, U, &*y),
    ];
    let message = NEEDS_A.replace("a.tsx", "card/index.tsx");
    assert_reported("index", &files, "u.tsx", "default", &message);
}

#[test]
fn a_removed_prop_is_reported() {
    let x = "export default (p: {}) => <p />;\n";
    let y = USE.replace("<A />", "<A a=\"1\" />");
    let message = "X removed the prop `a` of the default export of `a.tsx`, but Y added `<A>` with it";
    let files = added(ARROW, x, &y);
    assert_reported("removed", &files, "u.tsx", "default", message);
}

/// `@` is what makes the prop optional.
#[test]
fn silent_exports() {
    let arrow = "(p: { a@: string }) => <p />";
    let function = "function (p: { a@: string }) {\n  return <p />;\n}";
    let mut cases = Vec::new();
    for f in [arrow, function] {
        for call in ["memo", "forwardRef", "React.memo", "observer", "connect(s)"] {
            cases.push((format!("{call} {f}"), format!("export default {call}({f});\n")));
        }
        cases.push((format!("cast {f}"), format!("export default ({f}) as any;\n")));
        cases.push((format!("satisfies {f}"), format!("export default ({f}) satisfies F;\n")));
        cases.push((format!("parentheses {f}"), format!("export default ({f});\n")));
    }
    for (name, text) in [
        ("type parameters", "export default function <T>(p: { a@: string }) {\n  return <p />;\n}\n"),
        ("two parameters", "export default (p: { a@: string }, r: any) => <p />;\n"),
        ("default in the pattern", "export default ({ a = '' }: { a@: string }) => <p />;\n"),
        ("imported type", "import { P } from './p';\ntype Q = { a@: string };\nexport default (p: P) => <p />;\n"),
        (
            "second default export",
            "const X = 1;\nexport default (p: { a@: string }) => <p />;\nexport { X as default };\n",
        ),
        (
            "two unnamed default exports",
            "export default (p: { a@: string }) => <p />;\nexport default (p: { a@: string }) => <b />;\n",
        ),
    ] {
        cases.push((name.into(), text.into()));
    }
    for (name, text) in cases {
        let (base, x) = (text.replace('@', "?"), text.replace('@', ""));
        assert_ne!(base, x, "{name}");
        assert_silent(&name, &added(&base, &x, USE));
    }
    let bare = "export default p => <p />;\n";
    assert_silent("no type", &added(bare, "export default p => <b />;\n", USE));
    let more = "export default (p: { a?: string; b?: string }) => <p />;\n";
    assert_silent("the new prop is optional", &added(ARROW, more, USE));
}

/// One version names the function: it can't be matched for certain.
#[test]
fn a_default_export_that_a_version_names_is_silent() {
    let text = |name: &str, a: &str| {
        format!("export default function {name}(\n  // The props.\n  p: {{\n    // The text.\n    {a}: string;\n  }},\n) {{\n  return <p />;\n}}\n")
    };
    let (base, x) = (text("", "a?"), text("", "a"));
    assert_needs_a("control", &base, &x, USE);
    let named = text("Card", "a?");
    let named_x = text("Card", "a");
    assert_silent("x names it", &added(&base, &named_x, USE));
    assert_silent("x drops the name", &added(&named, &x, USE));
    let files = [("a.tsx", &*base, &*x, &*named), ("u.tsx", U, U, USE)];
    assert_silent("y names it", &files);
    let files = [("a.tsx", &*named, &*named_x, &*base), ("u.tsx", U, U, USE)];
    assert_silent("y drops the name", &files);
}

#[test]
fn silent_elements() {
    let import = "import A from './a.js';\n";
    let element = "export const v = () => <A />;\n";
    for (name, y) in [
        ("spread", format!("{import}export const v = (p: any) => <A {{...p}} />;\n")),
        ("passes the prop", format!("{import}export const v = () => <A a=\"1\" />;\n")),
        ("type arguments", format!("{import}export const v = () => <A<string> />;\n")),
        ("native", "import a from './a.js';\nexport const v = () => <a />;\n".into()),
        ("shadowed", format!("{import}export const v = (A: any) => <A />;\n")),
        ("shadowed by a const", format!("{import}export const v = () => {{ const A = other; return <A />; }};\n")),
        ("default props", format!("{import}A.defaultProps = {{ a: '' }};\n{element}")),
        ("type import", format!("import type A from './a.js';\n{element}")),
        ("named import", format!("import {{ A }} from './a.js';\n{element}")),
        ("package", format!("import A from 'a';\n{element}")),
        ("another module", format!("import A from './b/a.js';\n{element}")),
        ("expected error", format!("{import}// @ts-expect-error\n{element}")),
        ("wrapped by the user", format!("{import}const B = wrap(A);\nexport const v = () => <B />;\n")),
        ("not imported", format!("export default 1;\n{element}")),
    ] {
        assert_silent(name, &added(ARROW, ARROW_A, &y));
        assert_silent(name, &added(FN, FN_A, &y));
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_silent() {
    let twice = USE.replace("<A />", "<p><A /><A /></p>");
    for (base, x) in [(FN, FN_A), (ARROW, ARROW_A)] {
        for (name, files) in [
            ("all on x", [("a.tsx", base, x, base), ("u.tsx", U, USE, U)]),
            ("all on y", [("a.tsx", base, base, x), ("u.tsx", U, U, USE)]),
            ("in base", [("a.tsx", x, x, x), ("u.tsx", USE, USE, &*twice)]),
            ("x left a broken element", [("a.tsx", base, x, base), ("u.tsx", USE, USE, &*twice)]),
        ] {
            assert_silent(name, &files);
        }
        let files = [
            ("a.tsx", base, x, base),
            ("v.tsx", "", USE, ""),
            ("u.tsx", U, U, USE),
        ];
        assert_silent("x broke it itself", &files);
    }
}

#[test]
fn no_prefix_of_the_merged_files_panics() {
    let paths = ["a.tsx", "u.tsx"];
    for (base, x) in [(FN, FN_A), (ARROW, ARROW_A)] {
        let home = [base, x, base, x].map(String::from);
        let user = [U, U, USE, USE].map(String::from);
        assert_eq!(run(&paths, &[home.clone(), user.clone()]).len(), 1);
        for end in 0..x.len() {
            let cut = [base, x, base, &x[..end]].map(String::from);
            run(&paths, &[cut, user.clone()]);
        }
        for end in 0..USE.len() {
            let cut = [U, U, USE, &USE[..end]].map(String::from);
            run(&paths, &[home.clone(), cut]);
        }
    }
}
