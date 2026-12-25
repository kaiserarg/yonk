//! A use one side adds of a CSS module's class that the other side renamed or
//! removed: git merges it clean and `s.btn` is `undefined` (bead
//! yonk-1lp83.229).
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file as `[path, base, removing, using, merged]`.
type File<'a> = [&'a str; 5];

const CSS: &str = ".btn { color: red }\n.z { color: blue }\n";
const RENAMED: &str = ".button { color: red }\n.z { color: blue }\n";
const BEFORE: &str = "import s from \"./a.module.css\"\nexport const z = s.z\n";
const AFTER: &str =
    "import s from \"./a.module.css\"\nexport const z = s.z\nexport const b = s.btn\n";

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
const USE: File = added("b.tsx", BEFORE, AFTER);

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

/// One finding for `.btn` of `a.module.css`, in the file at `importer`.
fn assert_found(name: &str, files: &[File], importer: &str) {
    for (side, by, other) in SIDES {
        let found = check(files, side);
        assert_eq!(found.len(), 1, "{name}, {side:?}: {found:?}");
        let f = &found[0];
        assert_eq!(f.path.as_deref(), Some(importer), "{name}");
        assert_eq!(f.kind, FindingKind::BrokenReference, "{name}");
        assert_eq!((f.symbol.as_str(), f.side), ("btn", Some(side)), "{name}");
        for part in [
            &format!("{by} renamed or removed the class `.btn` in `a.module.css`"),
            &format!("{other} added a use of it (`s.btn`)"),
        ] {
            assert!(f.message.contains(part), "{name}: {}", f.message);
        }
    }
}

/// `BEFORE` with `line` after it.
fn using(line: &str) -> String {
    format!("{BEFORE}{line}\n")
}

/// The merge that renames `.btn` while the importer gets `line`.
fn assert_silent_line(line: &str) {
    assert_silent(line, &[RENAME, added("b.tsx", BEFORE, &using(line))]);
}

/// The merge in which `extra` is in every version of the CSS.
fn assert_silent_css(extra: &str) {
    let (before, after) = (format!("{CSS}{extra}\n"), format!("{RENAMED}{extra}\n"));
    assert_silent(extra, &[removed("a.module.css", &before, &after), USE]);
}

#[test]
fn a_renamed_class_is_reported() {
    assert_found("the bead's case", &[RENAME, USE], "b.tsx");
}

#[test]
fn a_removed_class_is_reported_however_it_is_imported() {
    let gone = removed("a.module.css", CSS, ".z { color: blue }\n");
    assert_found("removed outright", &[gone, USE], "b.tsx");
    for path in ["b.js", "b.jsx", "b.ts"] {
        assert_found(path, &[RENAME, added(path, BEFORE, AFTER)], path);
    }
    let star = |s: &str| s.replace("import s", "import * as s");
    let (before, after) = (star(BEFORE), star(AFTER));
    let file = added("b.tsx", &before, &after);
    assert_found("namespace", &[RENAME, file], "b.tsx");
    let up = |s: &str| s.replace("./a", "../css/a");
    let (before, after) = (up(BEFORE), up(AFTER));
    let files = [
        removed("src/css/a.module.css", CSS, RENAMED),
        added("src/ui/b.tsx", &before, &after),
    ];
    assert_found("a directory above", &files, "src/ui/b.tsx");
    assert_found("a new file", &[RENAME, added("c.tsx", "", AFTER)], "c.tsx");
}

#[test]
fn a_nested_class_is_reported() {
    for css in [
        "@media (min-width: 1px) { .btn { color: red } }\n.z {}\n",
        ".z { & .btn { color: red } }\n",
        ".z { .btn:hover, a { color: red } }\n",
        "@layer x;\n.z {}\n.z.btn::after { content: \"}\" }\n",
    ] {
        let after = css.replace("btn", "button");
        assert_found(css, &[removed("a.module.css", css, &after), USE], "b.tsx");
    }
}

#[test]
fn each_common_use_is_reported() {
    for line in [
        "export const b = <a className={s.btn} />",
        "export const b = clsx(s.z, s.btn)",
        "export const b = `${s.btn} x`",
        "export const b = on && s.btn",
        "export const b = on ? s.btn : s.z",
        "type K = keyof typeof s\nexport const b = s!.btn",
        "export const b = s.btn\nexport const c = s[k] + s.btn",
    ] {
        let after = using(line);
        assert_found(line, &[RENAME, added("b.tsx", BEFORE, &after)], "b.tsx");
    }
}

#[test]
fn scss_and_less_are_silent() {
    for ext in ["scss", "less"] {
        let path = format!("a.module.{ext}");
        let import = |s: &str| s.replace("a.module.css", &path);
        let (before, after) = (import(BEFORE), import(AFTER));
        let files = [
            removed(&path, CSS, RENAMED),
            added("b.tsx", &before, &after),
        ];
        assert_silent(ext, &files);
    }
}

#[test]
fn css_that_composes_from_another_file_is_silent() {
    assert_silent_css(".y { composes: x from \"./b.css\" }");
    assert_silent_css(".y { composes: x from global; }");
}

#[test]
fn css_with_an_import_is_silent() {
    assert_silent_css("@import \"./b.css\";");
    assert_silent_css("@import url(b.css)");
}

#[test]
fn css_with_a_value_is_silent() {
    assert_silent_css("@value x: red;");
    assert_silent_css("@value btx from \"./b.css\";");
}

#[test]
fn a_computed_key_is_silent() {
    assert_silent_line("export const b = s[k]");
    assert_silent_line("export const b = s[\"btn\"]");
    assert_silent_line("const btn = \"btn\"\nexport const b = s[btn]");
}

#[test]
fn a_class_that_needs_camel_casing_is_silent() {
    let camel = using("export const b = s.btnPrimary");
    let kebab = CSS.replace("btn", "btn-primary");
    let usage = added("b.tsx", BEFORE, &camel);
    assert_silent(
        "renamed away",
        &[removed("a.module.css", &kebab, RENAMED), usage],
    );
    let own = CSS.replace("btn", "btnPrimary");
    assert_silent(
        "renamed to it",
        &[removed("a.module.css", &own, &kebab), usage],
    );
}

#[test]
fn css_with_unclear_names_is_silent() {
    for extra in [
        ":global(.btx) {}",
        ":local(.btx) {}",
        ":export { x: y }",
        ".b { &-x {} }",
        ".b { &tn {} }",
        ".b\\:x {}",
        ".x { color: $y }",
        "@mixin x { top: 0 }",
        "@each $x in a, b { .y {} }",
        ".x {",
        "}",
        "/* x",
        ".x { content: \"y }",
    ] {
        assert_silent_css(extra);
    }
}

#[test]
fn a_name_still_in_the_css_is_silent() {
    for extra in [
        "@keyframes btn { to { top: 0 } }",
        "#btn {}",
        ".btn:hover {}",
        "/* .btn */",
        ".x { animation: btn 1s }",
    ] {
        assert_silent_css(extra);
    }
}

#[test]
fn a_class_only_in_a_comment_of_base_is_silent() {
    let css = "/* .btn {} */\n.z { color: blue }\n";
    let files = [removed("a.module.css", css, ".z { color: red }\n"), USE];
    assert_silent("a comment", &files);
}

#[test]
fn an_unclear_use_of_the_import_is_silent() {
    for line in [
        "export const f = (s: any) => s.btn",
        "export function f() { const s = g(); return s.btn }",
        "export function f() { class s { static btn = 1 }; return s.btn }",
        "export const b = s.btn, c = bind(s)",
        "export const b = s.btn, c = { ...s }",
        "export const b = s.btn, c = { s }",
        "export const b = s.btn, { z: y } = s",
        "export const b = s.btn, c = s",
        "export const b = s.btn\nexport { s }",
        "s.btn = 1\nexport const b = s.btn",
        "delete s.btn",
    ] {
        assert_silent_line(line);
    }
}

#[test]
fn a_use_that_copes_with_undefined_is_silent() {
    for line in [
        "export const b = s.btn ?? \"\"",
        "export const b = (s.btn as string) || \"\"",
        "export const b = s.btn && f()",
        "export const b = s?.btn",
        "export const b = s.btn?.length",
        "export const b = typeof s.btn",
        "export const b = !s.btn",
        "export const b = s.btn === undefined",
        "export const b = undefined != s.btn",
        "export const b = s.btn ? s.btn : \"\"",
        "if (s.btn) { f(s.btn) }",
        "export type B = typeof s.btn",
    ] {
        assert_silent_line(line);
    }
}

#[test]
fn another_file_is_silent() {
    let elsewhere = removed("other/a.module.css", CSS, RENAMED);
    assert_silent("another directory", &[elsewhere, USE]);
    let plain = |s: &str| s.replace("a.module.css", "a.css");
    let (before, after) = (plain(BEFORE), plain(AFTER));
    let files = [
        removed("a.css", CSS, RENAMED),
        added("b.tsx", &before, &after),
    ];
    assert_silent("plain CSS", &files);
    let alias = |s: &str| s.replace("./a", "@/a");
    let (before, after) = (alias(BEFORE), alias(AFTER));
    assert_silent("an alias", &[RENAME, added("b.tsx", &before, &after)]);
}

#[test]
fn a_test_file_is_silent() {
    for path in ["b.test.tsx", "b.spec.js"] {
        assert_silent(path, &[RENAME, added(path, BEFORE, AFTER)]);
    }
    let up = AFTER.replace("./a", "../a");
    let path = "__tests__/b.tsx";
    assert_silent(path, &[RENAME, added(path, "", &up)]);
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let one_side = [
        RENAME,
        removed("b.tsx", BEFORE, AFTER), // By the side that renamed it.
    ];
    assert_silent("both on one side", &one_side);
    let more = format!("{AFTER}export const c = 1\n");
    assert_silent("in base", &[RENAME, added("b.tsx", AFTER, &more)]);
    let gone = [
        ["a.module.css", RENAMED, RENAMED, RENAMED, RENAMED],
        added("b.tsx", BEFORE, AFTER),
    ];
    assert_silent("never a class", &gone);
    let kept = [RENAME, removed("c.tsx", "", AFTER), USE];
    assert_silent("the removing side uses it", &kept);
    let quoted = AFTER.replace("s.btn", "s[\"btn\"]");
    let kept = [RENAME, removed("c.tsx", "", &quoted), USE];
    assert_silent("the removing side uses it by a string", &kept);
    let vue = format!("<script>\n{AFTER}</script>\n");
    let kept = [RENAME, removed("c.vue", "", &vue), USE];
    assert_silent("the removing side may use it", &kept);
    let dropped = [["b.tsx", BEFORE, BEFORE, AFTER, BEFORE], RENAME];
    assert_silent("the merge dropped the use", &dropped);
    let restored = [["a.module.css", CSS, RENAMED, CSS, CSS], USE];
    assert_silent("the merge kept the class", &restored);
}

#[test]
fn odd_css_does_not_panic() {
    for odd in ["", ".", "{", "}", "/*", "\"", "'\\", "&", "@", ".é", "é"] {
        for file in [
            removed("a.module.css", CSS, odd),
            removed("a.module.css", odd, CSS),
            removed("a.module.css", odd, RENAMED),
        ] {
            for (side, _, _) in SIDES {
                check(&[file, USE], side);
            }
        }
    }
    let (css, after) = (".é { top: 0 }\n.z {}\n", ".ü { top: 0 }\n.z {}\n");
    let usage = using("export const b = s.é");
    for (side, _, _) in SIDES {
        let files = [
            removed("a.module.css", css, after),
            added("b.tsx", BEFORE, &usage),
        ];
        let found = check(&files, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].symbol, "é");
    }
}
