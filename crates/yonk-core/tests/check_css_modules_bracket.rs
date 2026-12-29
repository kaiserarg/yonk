//! `s["btn"]` and `const { btn } = s`, which one side adds after the other side
//! renamed or removed the CSS module's class `.btn` (bead yonk-1lp83.387).
//! `check_css_modules.rs` has the same for `s.btn`.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file as `[path, base, removing, using, merged]`.
type File<'a> = [&'a str; 5];

const CSS: &str = ".btn { color: red; }\n\n.x { color: blue; }\n";
const RENAMED: &str = ".button { color: red; }\n\n.x { color: blue; }\n";
const BEFORE: &str = "import s from \"./a.module.css\";\n\nexport const x = s.x;\n";

/// The two new forms of a use.
const BRACKET: &str = "export const y = s[\"btn\"];";
const PATTERN: &str = "export const { btn } = s;";

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

/// A file only the removing side changed.
const fn removed<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, after, before, after]
}

/// A file only the using side changed.
const fn added<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, before, after, after]
}

const RENAME: File = removed("a.module.css", CSS, RENAMED);

fn versions<'a>(files: &[File<'a>], removing: MergeSide) -> Vec<FileVersions<'a>> {
    files
        .iter()
        .map(|&[path, base, removing_text, using, merged]| {
            let (ours, theirs) = match removing {
                MergeSide::Ours => (removing_text, using),
                MergeSide::Theirs => (using, removing_text),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect()
}

/// Every finding but the review warnings.
fn check(files: &[File], removing: MergeSide) -> Vec<Finding> {
    let mut found = check_merge(&versions(files, removing));
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, _, _) in SIDES {
        assert_eq!(check(files, side), [], "{name}, {side:?}");
    }
}

/// One finding for `.btn` of `a.module.css`, in the file at `importer`, that
/// quotes the use as `text`.
fn assert_found(name: &str, files: &[File], importer: &str, text: &str) {
    for (side, by, other) in SIDES {
        let found = check(files, side);
        assert_eq!(found.len(), 1, "{name}, {side:?}: {found:?}");
        let f = &found[0];
        assert_eq!(f.path.as_deref(), Some(importer), "{name}");
        assert_eq!(f.kind, FindingKind::BrokenReference, "{name}");
        assert_eq!((f.symbol.as_str(), f.side), ("btn", Some(side)), "{name}");
        for part in [
            &format!("{by} renamed or removed the class `.btn` in `a.module.css`"),
            &format!("{other} added a use of it (`{text}`)"),
        ] {
            assert!(f.message.contains(part), "{name}: {}", f.message);
        }
    }
}

/// `BEFORE` with `line` after it.
fn using(line: &str) -> String {
    format!("{BEFORE}\n{line}\n")
}

/// The merge that renames `.btn` while the importer gets `line`.
fn assert_found_line(line: &str, text: &str) {
    let after = using(line);
    let files = [RENAME, added("b.tsx", BEFORE, &after)];
    assert_found(line, &files, "b.tsx", text);
}

/// The same merge, in which `line` is no finding.
fn assert_silent_line(line: &str) {
    assert_silent(line, &[RENAME, added("b.tsx", BEFORE, &using(line))]);
}

#[test]
fn a_string_key_is_reported() {
    let after = using(BRACKET);
    let files = [RENAME, added("b.ts", BEFORE, &after)];
    assert_found("css-bracket", &files, "b.ts", "s[\"btn\"]");
}

#[test]
fn a_destructured_key_is_reported() {
    let after = using(PATTERN);
    let files = [RENAME, added("b.ts", BEFORE, &after)];
    assert_found("css-destructure", &files, "b.ts", "const { btn } = s");
}

#[test]
fn other_spellings_of_the_two_forms_are_reported() {
    for (line, text) in [
        ("export const b = s[\"btn\"]", "s[\"btn\"]"),
        ("export const b = s['btn'];", "s[\"btn\"]"),
        (
            "export const A = () => <a className={s[\"btn\"]} />;",
            "s[\"btn\"]",
        ),
        ("const { x: _, btn: __ } = t, b = s[\"btn\"];", "s[\"btn\"]"),
        ("const { z, btn } = s;", "const { btn } = s"),
        ("const { btn, z = \"\" } = s;", "const { btn } = s"),
        ("const { /* a */ btn } = (s);", "const { btn } = s"),
        (
            "export function f() { const { btn } = s; return btn; }",
            "const { btn } = s",
        ),
    ] {
        assert_found_line(line, text);
    }
}

#[test]
fn all_forms_of_a_key_in_a_file_give_one_finding() {
    assert_found_line(&format!("{BRACKET}\n{PATTERN}"), "s[\"btn\"]");
    assert_found_line(&format!("{PATTERN}\nexport const b = s.btn;"), "s.btn");
}

#[test]
fn the_message_names_the_form_that_was_added() {
    // The removing side drops the use that base has, so only the new one is
    // left for the merge to break.
    let before = using("export const b = s.btn;");
    let after = format!("{before}{BRACKET}\n");
    let merged = using(BRACKET);
    let file = ["b.ts", &before, BEFORE, &after, &merged];
    assert_found("bracket", &[RENAME, file], "b.ts", "s[\"btn\"]");
}

#[test]
fn a_computed_or_template_key_is_silent() {
    for line in [
        "export const b = s[k];",
        "export const b = s[`btn`];",
        "export const b = s[\"b\" + \"tn\"];",
        "const btn = \"btn\";\nexport const b = s[btn];",
        "const { [k]: btn } = s;",
        "const { [\"btn\"]: b } = s;",
    ] {
        assert_silent_line(line);
    }
}

#[test]
fn a_pattern_with_a_rest_element_is_silent() {
    assert_silent_line("export const { btn, ...rest } = s;");
    assert_silent_line("export const { x: y, ...btn } = s;");
}

#[test]
fn a_key_with_a_default_value_is_silent() {
    assert_silent_line("export const { btn = \"\" } = s;");
    // It hides the other uses too, as `s.btn ?? ""` does.
    assert_silent_line(&format!("const {{ btn = \"\" }} = s;\n{BRACKET}"));
}

#[test]
fn any_other_way_to_destructure_is_silent() {
    for line in [
        "const { btn: b } = s;",
        "const { btn: { length } } = s;",
        "let { btn } = s;",
        "var { btn } = s;",
        "const { btn }: any = s;",
        "const { btn } = s as any;",
        "let btn;\n({ btn } = s);",
        "for (const { btn } of s) {}",
        "const { btn } = f(s);",
        "const [btn] = s;",
    ] {
        assert_silent_line(line);
        // It leaves the import unclear, so it hides a plain use as well.
        assert_silent_line(&format!("{line}\n{BRACKET}"));
    }
}

#[test]
fn a_use_that_copes_with_undefined_is_silent() {
    for line in [
        "export const b = s[\"btn\"] ?? \"\";",
        "export const b = s?.[\"btn\"];",
        "if (s[\"btn\"]) {}",
        "s[\"btn\"] = \"x\";",
        "const { btn } = s;\nexport const b = btn ?? \"\";",
        "const { btn } = s;\nif (btn) {}",
        "const { btn } = s;\nexport const n = btn?.length;",
        "function f() { const { btn } = s; return btn ? 1 : 2; }",
    ] {
        assert_silent_line(line);
    }
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    for line in [BRACKET, PATTERN] {
        let after = using(line);
        let usage = added("b.ts", BEFORE, &after);

        let more = format!("{after}export const c = 1;\n");
        let in_base = [RENAME, added("b.ts", &after, &more)];
        assert_silent("the use is in base", &in_base);

        let gone = ["a.module.css", RENAMED, RENAMED, RENAMED, RENAMED];
        assert_silent("never a class", &[gone, usage]);
        let edited = RENAMED.replace("red", "green");
        let gone = removed("a.module.css", RENAMED, &edited);
        assert_silent("not a class in base", &[gone, usage]);

        let one_side = [RENAME, removed("b.ts", BEFORE, &after)];
        assert_silent("both on one side", &one_side);

        let kept = [RENAME, removed("c.ts", "", &after), usage];
        assert_silent("the removing side uses it", &kept);

        let dropped = [RENAME, ["b.ts", BEFORE, BEFORE, &after, BEFORE]];
        assert_silent("the merge dropped the use", &dropped);

        let dotted = using("export const y = s.btn;");
        let rewritten = [RENAME, added("b.ts", &dotted, &after)];
        assert_silent("s.btn in another form", &rewritten);
    }
}
