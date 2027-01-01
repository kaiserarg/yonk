//! Check that the entity edit primitives never touch bytes outside the
//! edited range, against independent references written here.
use std::ops::Range;

use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed},
};
use yonk_core::{
    edit::{
        apply, delete, indent_of, insert_after, insert_before, line_of, line_start, patch,
        reindent, rename, rename_member, replace, verify, EditError, Member, RenameScope, Splice,
    },
    EntityKind, Language,
};

fn config() -> Config {
    let env = Config::default();
    Config {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

fn piece() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "é", "漢", "🦀", "\u{3000}", "\t", " ", "    ", "a", "return x", "{", "}", "(", ")", "\"",
        "'", "`", "#", "//", "\r",
    ])
}

/// Lines of pieces, each ending in LF or CRLF, the last one maybe in neither.
fn source() -> impl Strategy<Value = String> {
    let line = (prop::collection::vec(piece(), 0..6), any::<bool>());
    (prop::collection::vec(line, 0..12), any::<bool>()).prop_map(|(lines, final_newline)| {
        let count = lines.len();
        let mut out = String::new();
        for (i, (pieces, crlf)) in lines.into_iter().enumerate() {
            out.push_str(&pieces.concat());
            if i + 1 < count || final_newline {
                out.push_str(if crlf { "\r\n" } else { "\n" });
            }
        }
        out
    })
}

fn boundaries(src: &str) -> Vec<usize> {
    (0..=src.len())
        .filter(|&i| src.is_char_boundary(i))
        .collect()
}

/// An in-bounds, ordered range on char boundaries.
fn range_at(src: &str, a: Index, b: Index) -> Range<usize> {
    let bounds = boundaries(src);
    let (a, b) = (*a.get(&bounds), *b.get(&bounds));
    a.min(b)..a.max(b)
}

/// Non-overlapping splices: some of the gaps between sorted cuts (so two can
/// touch), plus insertions at cuts, in a random order.
fn valid_splices(src: &str) -> impl Strategy<Value = Vec<Splice>> {
    let bounds = boundaries(src);
    let cut = any::<Index>().prop_map(move |i| *i.get(&bounds));
    (
        prop::collection::btree_set(cut, 1..6),
        prop::collection::vec((any::<bool>(), "[a-cé]{0,3}"), 5),
        prop::collection::vec((any::<Index>(), "[x-z漢]{0,3}"), 0..4),
    )
        .prop_map(|(cuts, texts, inserts)| {
            let cuts: Vec<usize> = cuts.into_iter().collect();
            let mut out: Vec<Splice> = cuts
                .windows(2)
                .zip(texts)
                .filter(|(_, (keep, _))| *keep)
                .map(|(w, (_, text))| Splice::new(w[0]..w[1], text))
                .collect();
            out.extend(inserts.into_iter().map(|(i, text)| {
                let at = *i.get(&cuts);
                Splice::new(at..at, text)
            }));
            out
        })
        .prop_shuffle()
}

/// Any splices: ends on char boundaries or raw offsets, in either order, so
/// overlapping, reversed, out of range or inside a character.
fn any_splices(src: &str) -> impl Strategy<Value = Vec<Splice>> {
    let bounds = boundaries(src);
    let raw = 0..=src.len() + 4;
    let on_boundary = (any::<Index>(), any::<Index>()).prop_map(move |(a, b)| {
        let (a, b) = (*a.get(&bounds), *b.get(&bounds));
        (a.min(b), a.max(b))
    });
    let ends = prop_oneof![4 => on_boundary, 1 => (raw.clone(), raw)];
    prop::collection::vec(
        (ends, "[a-cé]{0,3}").prop_map(|((start, end), text)| Splice::new(start..end, text)),
        0..6,
    )
}

fn source_and_splices() -> impl Strategy<Value = (String, Vec<Splice>)> {
    source().prop_flat_map(|src| {
        let splices = prop_oneof![valid_splices(&src), any_splices(&src)];
        (Just(src), splices)
    })
}

/// `apply` without sorting: walk the source byte by byte. The splices must be
/// valid and must not overlap.
fn reference_apply(src: &str, splices: &[Splice]) -> String {
    let mut out = Vec::new();
    for p in 0..=src.len() {
        for s in splices {
            if s.range.is_empty() && s.range.start == p {
                out.extend_from_slice(s.text.as_bytes());
            }
        }
        for s in splices {
            if !s.range.is_empty() && s.range.start == p {
                out.extend_from_slice(s.text.as_bytes());
            }
        }
        if p < src.len() && !splices.iter().any(|s| s.range.contains(&p)) {
            out.push(src.as_bytes()[p]);
        }
    }
    String::from_utf8(out).unwrap()
}

#[derive(Debug, Clone)]
struct File {
    lang: Language,
    text: String,
}

const PYTHON: &[&str] = &[
    "def f$(a):\n\treturn \"é漢\"\n",
    "# 🦀 note\n@dec\ndef f$(a):\n\ts = \"\"\"\nraw 漢\n\n\"\"\"\n\treturn s\n",
    "class C$:\n\t\"\"\"é\"\"\"\n\n\tdef m(self):\n\t\treturn 1\n\n\tdef n(self): pass\n",
    "class C$: x = 1\n",
    "K$ = \"漢\"  # é\n",
    "J$ = 1; K$ = 2\n",
];
const TYPESCRIPT: &[&str] = &[
    "function f$(a: number) {\n\treturn \"é漢\";\n}\n",
    "/** 🦀 note */\nexport function f$() {\n\treturn `\nraw 漢\n\n`;\n}\n",
    "export class C$ {\n\tm() {\n\t\treturn 1;\n\t}\n\n\t// é\n\tn() {}\n}\n",
    "class C$ { m() {} }\n",
    "export const K$ = \"漢\"; // é\n",
    "const J$ = 1; const K$ = 2;\n",
];
const GO: &[&str] = &[
    "func F$(a int) string {\n\treturn \"é漢\"\n}\n",
    "// F$ 🦀 note\nfunc F$() string {\n\treturn `\nraw 漢\n\n`\n}\n",
    "type T$ struct {\n\ta int // é\n}\n\nfunc (t T$) M() int {\n\treturn t.a\n}\n",
    "type T$ struct{ a int }\nfunc (t T$) M() {}\n",
    "var K$ = \"漢\" // é\n",
    "var J$ = 1; var K$ = 2\n",
];

/// A well-formed file: imports, then items (`$` numbers them, so names are
/// unique) with 0 to 2 blank lines before each. Every language picks from its
/// list by the same index.
fn file() -> impl Strategy<Value = File> {
    let langs = prop::sample::select(vec![
        (
            Language::TypeScript,
            "import { a } from \"./é\";\nimport b from \"b\";\n",
            TYPESCRIPT,
        ),
        (
            Language::Python,
            "import os\nfrom a import (\n\tb,\n)\n",
            PYTHON,
        ),
        (
            Language::Go,
            "package p\n\nimport (\n\t\"fmt\"\n\t\"os\"\n)\n",
            GO,
        ),
    ]);
    let items = prop::collection::vec((0..PYTHON.len(), 0usize..3), 1..5);
    let indent = prop::sample::select(vec!["\t", "  ", "    "]);
    (langs, items, indent, any::<bool>(), any::<bool>()).prop_map(
        |((lang, imports, templates), items, indent, crlf, final_newline)| {
            let mut text = imports.to_string();
            for (id, (item, gap)) in items.into_iter().enumerate() {
                text.push_str(&"\n".repeat(gap));
                text.push_str(&templates[item].replace('$', &id.to_string()));
            }
            text = text.replace('\t', indent);
            if !final_newline {
                text.pop();
            }
            if crlf {
                text = text.replace('\n', "\r\n");
            }
            File { lang, text }
        },
    )
}

/// A file cut short, with a random piece inserted, or both.
fn garbage() -> impl Strategy<Value = File> {
    let at = || prop::option::of(any::<Index>());
    (file(), at(), at(), piece()).prop_map(|(mut file, insert, cut, piece)| {
        if let Some(i) = insert {
            let at = *i.get(&boundaries(&file.text));
            file.text.insert_str(at, piece);
        }
        if let Some(i) = cut {
            let at = *i.get(&boundaries(&file.text));
            file.text.truncate(at);
        }
        file
    })
}

/// The file's named entities, in order. Blank lines and comments between them
/// are left out: an edit may change a gap.
fn named(lang: Language, src: &str) -> Result<Vec<(EntityKind, String)>, EditError> {
    Ok(verify(lang, src)?
        .into_iter()
        .filter(|e| e.kind != EntityKind::Interstitial)
        .map(|e| (e.kind, e.name))
        .collect())
}

/// Whether `s` is `min` or more newlines and nothing else.
fn newlines(s: &str, min: usize) -> bool {
    s.len() >= min && s.bytes().all(|b| b == b'\n')
}

fn check_in_range(src: &str, range: Range<usize>, text: &str) -> Result<(), TestCaseError> {
    let (head, tail) = (&src[..range.start], &src[range.end..]);
    let body = reindent(text, indent_of(src, range.start));
    let mid_line = !src[..range.end].is_empty() && !src[..range.end].ends_with('\n');

    let s = replace(src, range.clone(), text);
    prop_assert_eq!(&s.range, &range);
    let want = if mid_line && !tail.is_empty() {
        let cut = body.strip_suffix('\n').unwrap_or(&body);
        cut.strip_suffix('\r').unwrap_or(cut)
    } else {
        &body
    };
    prop_assert_eq!(&s.text, want);
    let out = apply(src, std::slice::from_ref(&s)).unwrap();
    prop_assert_eq!(out, format!("{head}{want}{tail}"));

    let after = insert_after(src, range.clone(), text);
    prop_assert_eq!(&after.range, &(range.end..range.end));
    let gap = after.text.strip_suffix(body.as_str());
    // One more newline ends the entity's own line when it has none.
    let min = 1 + usize::from(mid_line);
    prop_assert!(gap.is_some_and(|g| newlines(g, min)), "{:?}", after);

    let before = insert_before(src, range.clone(), text);
    let at = line_start(src, range.start);
    prop_assert_eq!(&before.range, &(at..at));
    let gap = before.text.strip_prefix(body.as_str());
    prop_assert!(gap.is_some_and(|g| newlines(g, 1)), "{:?}", before);

    for s in [after, before] {
        let at = s.range.start;
        let mut out = apply(src, std::slice::from_ref(&s)).unwrap();
        prop_assert_eq!(&out[at..at + s.text.len()], s.text.as_str());
        out.replace_range(at..at + s.text.len(), "");
        prop_assert_eq!(out, src);
    }
    Ok(())
}

/// `text`'s non-blank lines without indentation or line endings.
fn content(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|l| l.trim_end_matches('\r').trim_start())
        .filter(|l| !l.is_empty())
        .collect()
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn apply_matches_reference((src, splices) in source_and_splices()) {
        let got = apply(&src, &splices);
        let bad = splices.iter().any(|Splice { range: Range { start, end }, .. }| {
            start > end || !src.is_char_boundary(*start) || !src.is_char_boundary(*end)
        });
        let overlap = splices.iter().enumerate().any(|(i, a)| {
            splices[..i]
                .iter()
                .any(|b| a.range.start < b.range.end && b.range.start < a.range.end)
        });
        if bad {
            prop_assert!(got.is_err(), "{:?}", got);
        } else if overlap {
            prop_assert!(matches!(got, Err(EditError::Overlap(..))), "{:?}", got);
        } else {
            prop_assert_eq!(got, Ok(reference_apply(&src, &splices)));
        }
    }

    #[test]
    fn edits_stay_in_range(file in file(), bad in garbage(), text in source(),
                           a in any::<Index>(), b in any::<Index>()) {
        for e in verify(file.lang, &file.text).unwrap() {
            check_in_range(&file.text, e.span, &text)?;
        }
        check_in_range(&bad.text, range_at(&bad.text, a, b), &text)?;
        check_in_range(&text, range_at(&text, a, b), &bad.text)?;
    }

    #[test]
    fn own_text_keeps_entities(file in file()) {
        let src = &file.text;
        let want = named(file.lang, src).unwrap();
        for e in verify(file.lang, src).unwrap() {
            if e.kind == EntityKind::Interstitial {
                continue;
            }
            let s = replace(src, e.span.clone(), &src[e.span.clone()]);
            let out = apply(src, &[s]).unwrap();
            let got = named(file.lang, &out);
            prop_assert_eq!(got.as_ref(), Ok(&want), "{:?}\n{}", e, out);
        }
    }

    #[test]
    fn lines_agree(src in source()) {
        let (mut line, mut start) = (1, 0);
        for at in 0..=src.len() {
            if src.is_char_boundary(at) {
                prop_assert_eq!(line_of(&src, at), line);
                prop_assert_eq!(line_start(&src, at), start);
            }
            if src.as_bytes().get(at) == Some(&b'\n') {
                line += 1;
                start = at + 1;
            }
        }
        prop_assert_eq!(line_of(&src, src.len() + 3), line);
        prop_assert_eq!(line_start(&src, src.len() + 3), start);
    }

    #[test]
    fn reindent_keeps_content(text in source(), indent in "\t{0,3}| {0,8}") {
        let out = reindent(&text, &indent);
        prop_assert_eq!(content(&out), content(&text));
        if text.trim().is_empty() {
            prop_assert_eq!(out, "");
        } else {
            let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
            let body = out.strip_suffix(nl);
            prop_assert!(body.is_some_and(|b| !b.ends_with(['\r', '\n'])), "{:?}", out);
        }
    }

    #[test]
    fn garbage_never_panics(file in garbage(), new in source(), at in any::<[Index; 4]>(),
                            raw in any::<[Index; 2]>()) {
        let src = &file.text;
        let _ = verify(file.lang, src);
        let range = range_at(src, at[0], at[1]);
        prop_assert!(indent_of(src, range.start).trim().is_empty());

        // Only blank text goes beyond the range.
        let s = delete(src, range.clone());
        prop_assert!(s.text.is_empty());
        prop_assert!(s.range.start <= range.start && range.end <= s.range.end);
        prop_assert!(src[s.range.start..range.start].trim().is_empty());
        prop_assert!(src[range.end..s.range.end].trim().is_empty());
        prop_assert!(apply(src, &[s]).is_ok());

        // Text from inside the range, so that many patches match.
        let body = &src[range.clone()];
        for old in [&body[range_at(body, at[2], at[3])], new.as_str()] {
            if let Ok(s) = patch(src, range.clone(), old, &new) {
                prop_assert!(range.start <= s.range.start && s.range.end <= range.end);
                prop_assert!(apply(src, &[s]).is_ok());
            }
        }
        let [start, end] = raw.map(|i| i.index(src.len() + 5));
        if start > end || !src.is_char_boundary(start) || !src.is_char_boundary(end) {
            let got = patch(src, start..end, "a", &new);
            prop_assert_eq!(got, Err(EditError::BadRange { start, end }));
        }

        for old in ["f0", "F0", "a", "K0", "é"] {
            for scope in [RenameScope::Entity, RenameScope::File] {
                if let Ok(splices) = rename(file.lang, src, range.clone(), old, "漢x", scope) {
                    prop_assert!(splices.iter().all(|s| &src[s.range.clone()] == old));
                    prop_assert!(apply(src, &splices).is_ok());
                }
            }
            for member in [Member::Getter, Member::Setter, Member::Field] {
                let got = rename_member(file.lang, src, range.clone(), member, old, "漢x");
                if let Ok(splices) = got {
                    prop_assert!(splices.iter().all(|s| &src[s.range.clone()] == old));
                    prop_assert!(apply(src, &splices).is_ok());
                }
            }
        }
    }
}
