//! An element that one side adds with a literal that only the old type of the
//! prop takes, after the other side changed that type between `string`,
//! `number` and `boolean` (bead yonk-1lp83.372). Every case runs in both side
//! orders.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, base, the version of the side that changes the type
/// (`x`) and the version of the side that adds an element (`y`).
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const NUMBER: &str = "export function A(props: { x: number }) { return <p />; }\n";
const STRING: &str = "export function A(props: { x: string }) { return <p />; }\n";
const U: &str = "export const z = 1;\n";
const USE: &str = "import { A } from \"./a.js\";
export const v = <A x={1} />;
export const z = 1;
";
const MESSAGE: &str =
    "X changed the type of prop `x` from `number` to `string` in `A`, but Y added `<A>` with a number as `x`";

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

/// `a.tsx` changed by x, and `b.tsx` changed by y.
fn added<'a>(base: &'a str, x: &'a str, user: &'a str) -> [File<'a>; 2] {
    [("a.tsx", base, x, base), ("b.tsx", U, U, user)]
}

/// `USE` with another element.
fn using(element: &str) -> String {
    USE.replace("<A x={1} />", element)
}

/// A component `A` whose prop `x` has the type `ty`.
fn typed(ty: &str) -> String {
    NUMBER.replace("number", ty)
}

fn message(old: &str, new: &str) -> String {
    format!("X changed the type of prop `x` from `{old}` to `{new}` in `A`, but Y added `<A>` with a {old} as `x`")
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = added(NUMBER, STRING, USE);
    assert_reported("tsx-prop-type", &files, "b.tsx", "A", MESSAGE);
}

#[test]
fn every_pair_of_types_and_every_literal_is_reported() {
    let literals = [
        ("string", &["x=\"s\"", "x=''", "x={\"s\"}", "x={''}", "x={`s`}", "x={/* c */ 's'}"][..]),
        ("number", &["x={1}", "x={-1}", "x={1.5}", "x={0x1f}"][..]),
        ("boolean", &["x", "x={true}", "x={false}"][..]),
    ];
    for (old, attributes) in literals {
        for new in ["string", "number", "boolean"] {
            if old == new {
                continue;
            }
            for attribute in attributes {
                let name = format!("{old} to {new}: {attribute}");
                let y = using(&format!("<A {attribute} />"));
                let (base, x) = (typed(old), typed(new));
                let files = added(&base, &x, &y);
                assert_reported(&name, &files, "b.tsx", "A", &message(old, new));
            }
        }
    }
}

/// `@` is the type.
#[test]
fn reported_components() {
    for (name, text) in [
        ("optional", "export function A(p: { x?: @ }) { return <p />; }\n"),
        ("alias", "type P = { x: @ };\nexport function A(p: P) { return <p />; }\n"),
        ("interface", "interface P { x: @ }\nexport const A = (p: P) => <p />;\n"),
        ("destructured", "export function A({ x }: { x: @ }) { return <p>{x}</p>; }\n"),
        ("comment", "export function A(p: { x: /* c */ @ }) { return <p />; }\n"),
        ("string key", "export function A(p: { 'x': @ }) { return <p />; }\n"),
    ] {
        let (base, x) = (text.replace('@', "number"), text.replace('@', "string"));
        assert_reported(name, &added(&base, &x, USE), "b.tsx", "A", MESSAGE);
    }
}

#[test]
fn reported_imports() {
    let (base, x) = (
        NUMBER.replace("export", "export default"),
        STRING.replace("export", "export default"),
    );
    let y = USE.replace("{ A }", "A");
    assert_reported("default", &added(&base, &x, &y), "b.tsx", "A", MESSAGE);

    let (base, x) = (base.replace(" A(", " ("), x.replace(" A(", " ("));
    let want = MESSAGE.replace("in `A`", "in the default export of `a.tsx`");
    assert_reported("unnamed", &added(&base, &x, &y), "b.tsx", "default", &want);

    let y = using("<N.A x={1} />").replace("{ A }", "* as N");
    assert_reported("namespace", &added(NUMBER, STRING, &y), "b.tsx", "A", MESSAGE);
}

#[test]
fn an_element_in_the_home_file_is_reported() {
    let text = |ty: &str, last: &str| {
        format!("{}\nexport const k = 0;\n\n{last}", typed(ty))
    };
    let used = "export const v = <A x={1} />;\n";
    let (base, x, y) = (text("number", U), text("string", U), text("number", used));
    assert_reported("home", &[("a.tsx", &base, &x, &y)], "a.tsx", "A", MESSAGE);
}

#[test]
fn two_retyped_props_are_one_finding() {
    let base = "export function A(p: { x: number; w: boolean }) { return <p />; }\n";
    let x = "export function A(p: { x: string; w: number }) { return <p />; }\n";
    let y = using("<A x={1} w />");
    let want = "X changed the type of props `w` from `boolean` to `number` and `x` from `number` to `string` in `A`, but Y added `<A>` with a boolean as `w` and a number as `x`";
    assert_reported("two", &added(base, x, &y), "b.tsx", "A", want);
}

#[test]
fn silent_types() {
    for new in [
        "number | string", "string | number", "S", "\"a\"", "2", "any", "unknown", "(string)",
        "string[]", "S.T",
    ] {
        assert_silent(new, &added(NUMBER, &typed(new), USE));
    }
    for old in ["number | boolean", "N", "1", "any"] {
        assert_silent(old, &added(&typed(old), STRING, USE));
    }
    for (name, text) in [
        ("generic component", "export function A<T>(p: { x: @ }) { return <p />; }\n"),
        ("generic props", "type P<T> = { x: @ };\nexport function A(p: P<1>) { return <p />; }\n"),
        ("extended", "interface P extends Q { x: @ }\nexport function A(p: P) { return <p />; }\n"),
        ("declared twice", "export function A(p: { x: @; x: @ }) { return <p />; }\n"),
        ("declared three times", "export function A(p: { x: @; x: @; x: @ }) { return <p />; }\n"),
        ("method", "export function A(p: { x(): @ }) { return <p />; }\n"),
    ] {
        let (base, x) = (text.replace('@', "number"), text.replace('@', "string"));
        assert_silent(name, &added(&base, &x, USE));
    }
    // A type parameter takes the place of the old type.
    let x = "export function A<T>(props: { x: T }) { return <p />; }\n";
    assert_silent("type parameter", &added(NUMBER, x, USE));
}

#[test]
fn silent_elements() {
    for element in [
        "<A {...p} x={1} />",
        "<A x={1} {...p} />",
        "<A x={n} />",
        "<A x={f()} />",
        "<A x={1 as any} />",
        "<A x={(1)} />",
        "<A x={+1} />",
        "<A x={-n} />",
        "<A x={1n} />",
        "<A x={-1n} />",
        "<A x={1 + 1} />",
        "<A x={} />",
        "<A x={/* c */} />",
        "<A x=<p /> />",
        "<A x={1} x={1} />",
        "<A x={1} x=\"s\" />",
        "<A x=\"s\" />",
        "<A x={`s`} />",
        "<A<string> x={1} />",
        "<A />",
        "<B x={1} />",
    ] {
        assert_silent(element, &added(NUMBER, STRING, &using(element)));
    }
    let y = using("<A x={`${a}`} />");
    assert_silent("substitution", &added(STRING, NUMBER, &y));
    let y = USE.replace("export const v", "// @ts-expect-error\nexport const v");
    assert_silent("expected error", &added(NUMBER, STRING, &y));
}

#[test]
fn a_break_the_merge_did_not_make_is_silent() {
    // Neither the old nor the new type takes `true`.
    let y = using("<A x={true} />");
    assert_silent("broken on y", &added(NUMBER, STRING, &y));
    let files = [
        ("a.tsx", NUMBER, STRING, NUMBER),
        ("c.tsx", "", USE, ""),
        ("b.tsx", U, U, USE),
    ];
    assert_silent("x broke it itself", &files);
    let twice = using("<p><A x={1} /><A x={1} /></p>");
    let files = [
        ("a.tsx", NUMBER, STRING, NUMBER),
        ("b.tsx", USE, USE, &*twice),
    ];
    assert_silent("x left a broken element", &files);
    let files = [
        ("a.tsx", STRING, STRING, STRING),
        ("b.tsx", USE, USE, &*twice),
    ];
    assert_silent("in base", &files);
}

#[test]
fn changes_on_one_side_only_are_silent() {
    for (name, files) in [
        ("all on x", [("a.tsx", NUMBER, STRING, NUMBER), ("b.tsx", U, USE, U)]),
        ("all on y", [("a.tsx", NUMBER, NUMBER, STRING), ("b.tsx", U, U, USE)]),
        ("both retyped", [("a.tsx", NUMBER, STRING, STRING), ("b.tsx", U, U, USE)]),
    ] {
        assert_silent(name, &files);
    }
    // The merge did not keep the new type.
    let user = [U, U, USE, USE].map(String::from);
    let paths = ["a.tsx", "b.tsx"];
    for merged in [NUMBER.to_string(), typed("boolean"), typed("number | string")] {
        let home = [NUMBER, STRING, NUMBER, &*merged].map(String::from);
        let found = run(&paths, &[home, user.clone()]);
        assert!(found.is_empty(), "{merged}: {found:?}");
    }
}

/// The two kinds of change are judged apart.
#[test]
fn a_new_required_prop_and_a_new_type_are_two_findings() {
    let x = "export function A(props: { x: string; w: string }) { return <p />; }\n";
    let missing = "made `w` a required prop of `A`, but";
    let retyped = "changed the type of prop `x` from `number` to `string` in `A`, but";
    for (_, found) in both_orders("two kinds", &added(NUMBER, x, USE)) {
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found.iter().any(|f| f.message.contains(missing)), "{found:?}");
        assert!(found.iter().any(|f| f.message.contains(retyped)), "{found:?}");
    }
    // x has the new prop here, but still passes a number.
    let own = using("<A x={1} w=\"s\" />");
    let files = [
        ("a.tsx", NUMBER, x, NUMBER),
        ("c.tsx", "", &*own, ""),
        ("b.tsx", U, U, USE),
    ];
    let want = "X made `w` a required prop of `A`, but Y added `<A>` without it";
    assert_reported("x broke the type itself", &files, "b.tsx", "A", want);
}

#[test]
fn no_prefix_of_the_merged_files_panics() {
    let paths = ["a.tsx", "b.tsx"];
    let home = [NUMBER, STRING, NUMBER, STRING].map(String::from);
    let user = [U, U, USE, USE].map(String::from);
    assert_eq!(run(&paths, &[home.clone(), user.clone()]).len(), 1);
    for end in 0..STRING.len() {
        let cut = [NUMBER, STRING, NUMBER, &STRING[..end]].map(String::from);
        run(&paths, &[cut, user.clone()]);
    }
    for end in 0..USE.len() {
        let cut = [U, U, USE, &USE[..end]].map(String::from);
        run(&paths, &[home.clone(), cut]);
    }
}
