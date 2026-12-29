//! An element `<N.B />`, with `N` from `import * as N`, that one side adds
//! without a prop the other side made required, or with one it removed (bead
//! yonk-1lp83.137). Every case runs in both side orders.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, base, the version of the side that changes the props
/// (`x`) and the version of the side that adds an element (`y`).
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const A: &str = "export function B(p: { a: number }) {
  return null;
}
";
const A_B: &str = "export function B(p: { a: number; b: number }) {
  return null;
}
";
const U: &str = "export const u = 0;
";
const USE: &str = "import * as N from './a';
export const u = () => <N.B a={1} />;
";
const NEEDS_B: &str = "X made `b` a required prop of `B`, but Y added `<B>` without it";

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

#[test]
fn the_beads_case_is_reported_once() {
    assert_reported("bead", &added(A, A_B, USE), "u.tsx", "B", NEEDS_B);
}

#[test]
fn reported_forms() {
    let import = "import * as N from './a';\n";
    let element = "export const u = () => <N.B a={1} />;\n";
    for (name, y) in [
        (
            "lowercase namespace",
            "import * as ui from './a';\nexport const u = () => <ui.B a={1} />;\n".into(),
        ),
        (
            "body",
            format!("{import}export const u = () => <N.B a={{1}}>x</N.B>;\n"),
        ),
        (
            "beside a default import",
            format!("import d, * as N from './a';\n{element}"),
        ),
        (
            "comment in the import",
            format!("import * /* c */ as N from './a';\n{element}"),
        ),
        (
            "extension",
            format!("import * as N from './a.tsx';\n{element}"),
        ),
        (
            "another member",
            format!("{import}export const o = N.other();\n{element}"),
        ),
        (
            "a type of the module",
            format!("{import}export type P = N.Props;\n{element}"),
        ),
        (
            "handed on",
            format!("{import}export const all = [N.B];\n{element}"),
        ),
        (
            "one of two elements",
            format!("{import}export const u = () => <p><N.B a={{1}} b={{2}} /><N.B a={{1}} /></p>;\n"),
        ),
        (
            "also imported by name",
            format!("{import}import {{ B }} from './a';\nexport const v = <B a={{1}} b={{1}} />;\n{element}"),
        ),
    ] {
        assert_reported(name, &added(A, A_B, &y), "u.tsx", "B", NEEDS_B);
    }
}

#[test]
fn a_removed_prop_is_reported() {
    let y = USE.replace("a={1}", "a={1} b={2}");
    let message = "X removed the prop `b` of `B`, but Y added `<B>` with it";
    assert_reported("removed", &added(A_B, A, &y), "u.tsx", "B", message);
}

#[test]
fn a_default_export_is_the_member_default() {
    let [base, x] = [A, A_B].map(|t| t.replace("export", "export default"));
    let y = USE.replace("N.B", "N.default");
    assert_reported("default", &added(&base, &x, &y), "u.tsx", "B", NEEDS_B);
    // `B` is no member of that module, and `default` none of the other.
    assert_silent("not exported by name", &added(&base, &x, USE));
    assert_silent("no default export", &added(A, A_B, &y));
}

#[test]
fn the_index_of_a_directory_is_followed() {
    let y = USE.replace("./a", "./B");
    let files = [("B/index.tsx", A, A_B, A), ("u.tsx", U, U, &*y)];
    assert_reported("index", &files, "u.tsx", "B", NEEDS_B);
}

/// An element that can't be judged, or that fits.
#[test]
fn silent_elements() {
    let import = "import * as N from './a';\n";
    let element = "export const u = () => <N.B a={1} />;\n";
    for (name, y) in [
        ("spread", format!("{import}export const u = (r: any) => <N.B a={{1}} {{...r}} />;\n")),
        ("shadowed by a parameter", format!("{import}export const u = (N: any) => <N.B a={{1}} />;\n")),
        ("shadowed by a bare parameter", format!("{import}export const u = N => <N.B a={{1}} />;\n")),
        ("shadowed by a pattern", format!("{import}export const u = ({{ N }}: any) => <N.B a={{1}} />;\n")),
        ("shadowed by a renaming pattern", format!("{import}export const u = ({{ m: N }}: any) => <N.B a={{1}} />;\n")),
        ("shadowed by a const", format!("{import}export const u = () => {{ const N = other; return <N.B a={{1}} />; }};\n")),
        ("shadowed by a function", format!("{import}export const u = () => {{ function N() {{}} return <N.B a={{1}} />; }};\n")),
        ("shadowed by a class", format!("{import}export const u = () => {{ class N {{}} return <N.B a={{1}} />; }};\n")),
        ("shadowed by a loop", format!("{import}export function u() {{ for (const N of all) {{ f(<N.B a={{1}} />); }} }}\n")),
        ("passes the new prop", format!("{import}export const u = () => <N.B a={{1}} b={{2}} />;\n")),
        ("type arguments", format!("{import}export const u = () => <N.B<string> a={{1}} />;\n")),
        ("default props", format!("{import}N.B.defaultProps = {{ b: 1 }};\n{element}")),
        ("computed member", format!("{import}export const k = N[key];\n{element}")),
        ("namespace spread", format!("{import}export const all = {{ ...N }};\n{element}")),
        ("namespace as a tag", format!("{import}export const u = () => <N a={{1}} />;\n")),
        ("namespace as a tag too", format!("{import}export const v = <N a={{1}} />;\n{element}")),
        ("member of the component", format!("{import}export const u = () => <N.B.C a={{1}} />;\n")),
        ("another component", format!("{import}export const u = () => <N.Other a={{1}} />;\n")),
        ("taken out first", format!("{import}const {{ B }} = N;\nexport const u = () => <B a={{1}} />;\n")),
        ("type import", format!("import type * as N from './a';\n{element}")),
        ("another module", format!("import * as N from './other';\n{element}")),
        ("a package", format!("import * as N from 'a';\n{element}")),
        ("bound twice", format!("{import}import * as N from './other';\n{element}")),
        ("bound twice, once by name", format!("{import}import {{ N }} from './other';\n{element}")),
        ("expected error", format!("{import}// @ts-expect-error\n{element}")),
    ] {
        assert_silent(name, &added(A, A_B, &y));
    }
}

#[test]
fn a_barrel_file_is_silent() {
    let y = USE.replace("./a", "./index");
    let barrel = "export * from './a';\n";
    let old = [
        ("a.tsx", A, A_B, A),
        ("index.tsx", barrel, barrel, barrel),
        ("u.tsx", U, U, &*y),
    ];
    assert_silent("barrel", &old);
    let new = [
        ("a.tsx", A, A_B, A),
        ("index.tsx", "", "", barrel),
        ("u.tsx", U, U, &*y),
    ];
    assert_silent("added barrel", &new);
}

#[test]
fn silent_components() {
    for (name, text) in [
        ("memo", "export const B = memo((p: { a: number@ }) => null);\n"),
        ("forwardRef", "export const B = forwardRef((p: { a: number@ }, ref) => null);\n"),
        ("not exported", "function B(p: { a: number@ }) {\n  return null;\n}\n"),
        (
            "exported under another name",
            "function B(p: { a: number@ }) {\n  return null;\n}\nexport { B as C };\n",
        ),
        ("optional", "export function B(p: { a: number; b?: number@ }) {\n  return null;\n}\n"),
    ] {
        let add = if name == "optional" { "; c?: number" } else { "; b: number" };
        let (base, x) = (text.replace('@', ""), text.replace('@', add));
        assert_silent(name, &added(&base, &x, USE));
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_silent() {
    let twice = USE.replace("<N.B a={1} />", "<p><N.B a={1} /><N.B a={2} /></p>");
    for (name, files) in [
        ("all on x", [("a.tsx", A, A_B, A), ("u.tsx", U, USE, U)]),
        ("all on y", [("a.tsx", A, A, A_B), ("u.tsx", U, U, USE)]),
        ("in base", [("a.tsx", A_B, A_B, A_B), ("u.tsx", USE, USE, &*twice)]),
        ("x left a broken element", [("a.tsx", A, A_B, A), ("u.tsx", USE, USE, &*twice)]),
    ] {
        assert_silent(name, &files);
    }
    let files = [
        ("a.tsx", A, A_B, A),
        ("v.tsx", "", USE, ""),
        ("u.tsx", U, U, USE),
    ];
    assert_silent("x broke it itself", &files);
}

#[test]
fn no_prefix_of_the_merged_file_panics() {
    let home = [A, A_B, A, A_B].map(String::from);
    for end in (0..=USE.len()).filter(|&end| USE.is_char_boundary(end)) {
        let user = [U, U, USE, &USE[..end]].map(String::from);
        let found = run(&["a.tsx", "u.tsx"], &[home.clone(), user]);
        let own = found.iter().any(|f| f.kind == FindingKind::MissingField);
        assert!(!own || end + 3 > USE.len(), "{end}: {found:?}");
        assert!(own || end < USE.len(), "{end}: {found:?}");
    }
}
