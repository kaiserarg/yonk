//! Localize a refused line conflict to the units both sides changed (bead
//! yonk-pbxqb).
//!
//! When a line fallback's conflict cuts through a container one side
//! deleted (`safe_parent_conflict` refuses it: picking a side would lose a
//! closer), the whole file used to conflict, ours against theirs with no
//! base, so every line only one side changed became a block of its own.
//!
//! Here the file is cut before each unit that all three versions plainly
//! share, in the same order. Between two cuts, a change made by one side
//! only is taken; a segment both sides changed is line-merged when it is one
//! unit in every version, and otherwise conflicts, even where its line merge
//! would be clean: units were added, deleted or renamed there, and the
//! caller already doubts how they pair up. So does one unit whose clean line
//! merge would hold two insertions in a guessed order (see `slid_insert`),
//! two Go map keys that are one key (see `go_map_keys`), one literal key
//! twice (see `object_keys::clashes`) or a list item that was moved or
//! removed (see `list_append::misplaced` and `array_fields`), as it would in `merge.rs` (beads
//! yonk-ndxor and yonk-pmbwb).
//!
//! The result is never clean, and the caller checks it with
//! `safe_parent_conflict` like any other conflict before using it.

use super::{
    array_fields, conflict, family, go_map_keys, line_merge, list_append, object_keys, push,
    separator,
};
use super::{slid_insert, Merged};
use crate::line;
use crate::matching::{EntityChange, Sources};
use crate::parse::Parsed;
use crate::{Entity, EntityKind, Language};
use std::collections::HashSet;

/// The localized conflict, or `None` when the versions share no usable cut,
/// a shared unit moved, or nothing conflicts. With `whole_units`, a unit
/// whose line merge conflicts is one ours-against-theirs conflict instead.
/// `lang` and `parses` are the file's, as the caller parsed the versions.
pub(super) fn localized(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    units: [&[Entity]; 3],
    changes: &[EntityChange],
    opts: &line::MergeOptions,
    whole_units: bool,
) -> Option<Merged> {
    let texts = [src.base, src.ours, src.theirs];
    let cuts = cuts(units, changes)?;
    // The base units whose Go map keys clash, read once a unit needs them.
    let mut go_keys = None;
    // Conflicts only the checks below made. On their own they don't localize
    // the refused conflict, so the caller must still conflict the whole file.
    let mut forced = 0;
    let mut out = Merged::empty(src.ours.len() + src.theirs.len() + 64, separator(src));
    // The first segment runs from the start of the file to the first cut,
    // the last one from the last cut to the end.
    for n in 0..=cuts.len() {
        let from = n.checked_sub(1).and_then(|p| cuts.get(p));
        let to = cuts.get(n);
        let mut parts = [""; 3];
        let mut single = true;
        for v in 0..3 {
            let first = from.map_or(0, |c| c[v]);
            let end = to.map_or(units[v].len(), |c| c[v]);
            single &= end.checked_sub(first)? == 1;
            let start = match from {
                Some(_) => line_start(units[v], first, texts[v])?,
                None => 0,
            };
            let stop = match to {
                Some(_) => line_start(units[v], end, texts[v])?,
                None => texts[v].len(),
            };
            parts[v] = texts[v].get(start..stop)?;
        }
        let [b, o, t] = parts;
        if o == t || t == b {
            push(&mut out, o);
        } else if o == b {
            push(&mut out, t);
        } else if !single {
            conflict(&mut out, opts, b, o, t);
        } else {
            let m = line_merge(b, o, t, opts);
            // The unit's index in base; the segment before the first cut has
            // no unit all versions plainly share.
            let unit = from.map(|c| c[0]).filter(|_| m.is_clean());
            let kind = unit.and_then(|i| units[0].get(i)).map(|e| e.kind);
            let clash = kind.is_some_and(|kind| slid(lang, kind, parts, opts))
                || (kind == Some(EntityKind::Constant) && literal_clash(lang, parts, &m.text))
                || (kind == Some(EntityKind::Constant)
                    && unit.is_some_and(|i| {
                        go_keys
                            .get_or_insert_with(|| {
                                go_key_clashes(lang, src, parses, units, changes, opts)
                            })
                            .contains(&i)
                    }))
                // Also asked before the first cut: the caller leaves lists to
                // this check.
                || (m.is_clean() && array_fields::misplaced(lang, parts, &m.text));
            if clash {
                let before = out.conflicts;
                conflict(&mut out, opts, b, o, t);
                forced += out.conflicts - before;
            } else if whole_units && !m.is_clean() {
                conflict(&mut out, opts, b, o, t);
            } else {
                push(&mut out, &m.text);
                out.conflicts += m.conflicts;
            }
        }
    }
    (out.conflicts > forced).then_some(out)
}

/// The languages [`grammars`] tries for a file in none of them.
const LANGS: [Language; 5] = [
    Language::TypeScript,
    Language::Tsx,
    Language::JavaScript,
    Language::Python,
    Language::Go,
];

/// The grammars the checks of one unit read: the file's own, when the checks
/// know it. Else each of theirs is tried. A wrong grammar mostly fails to
/// parse, which is no clash, and can only add a conflict, to a file that
/// conflicts anyway: a Rust or Java unit may conflict here too.
fn grammars(lang: Language) -> &'static [Language] {
    match LANGS.iter().position(|&l| l == lang) {
        Some(i) => &LANGS[i..=i],
        None => &LANGS,
    }
}

/// Whether the sides of one unit slid different insertions to one place (see
/// `slid_insert`).
fn slid(lang: Language, kind: EntityKind, texts: [&str; 3], opts: &line::MergeOptions) -> bool {
    grammars(lang)
        .iter()
        .any(|&lang| slid_insert::clashes(lang, kind, texts, opts))
}

/// Whether `merged`, the clean line merge of one constant, revives, doubles or
/// loses a list item (see `list_append::misplaced`) or holds a literal key the
/// sides disagree on (see `object_keys::clashes`), as `unit_merge` checks. The
/// clash is only reported, never resolved: the unit conflicts as a whole.
///
/// When a constant key is there twice, as `doubled_key` sees it, the caller
/// refuses the localized result and the whole file conflicts. This check
/// covers the other keys, such as a Go map key that is a name.
fn literal_clash(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    let [b, o, t] = texts;
    grammars(lang).iter().any(|&lang| {
        list_append::misplaced(lang, texts, merged) || object_keys::clashes(lang, b, o, t)
    })
}

/// The base units that are Go literals to which the sides add one key under
/// two names (see `go_map_keys`); none when the file isn't Go.
fn go_key_clashes(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    units: [&[Entity]; 3],
    changes: &[EntityChange],
    opts: &line::MergeOptions,
) -> HashSet<usize> {
    if !src.base.lines().any(|l| l.starts_with("package ")) {
        return HashSet::new();
    }
    go_map_keys::clashing(lang, changes, units, src, parses, opts)
        .into_iter()
        .filter_map(|i| changes.get(i)?.base)
        .collect()
}

/// The units to cut before, as indices into each version, in file order:
/// those with one name and kind in all three versions and no duplicate in
/// any. `None` when there are none, or when a side moved one.
fn cuts(units: [&[Entity]; 3], changes: &[EntityChange]) -> Option<Vec<[usize; 3]>> {
    let repeated: HashSet<&str> = units
        .iter()
        .flat_map(|v| v.iter())
        .filter(|e| family(&e.name) != e.name)
        .map(|e| family(&e.name))
        .collect();
    let mut cuts = Vec::new();
    for c in changes {
        let (Some(b), Some(o), Some(t)) = (c.base, c.ours.index, c.theirs.index) else {
            continue;
        };
        let (base, ours, theirs) = (units[0].get(b)?, units[1].get(o)?, units[2].get(t)?);
        if base.kind != EntityKind::Interstitial
            && base.key() == ours.key()
            && base.key() == theirs.key()
            && !repeated.contains(family(&base.name))
        {
            cuts.push([b, o, t]);
        }
    }
    cuts.sort_unstable();
    let in_order = cuts.windows(2).all(|w| (0..3).all(|v| w[0][v] < w[1][v]));
    (in_order && !cuts.is_empty()).then_some(cuts)
}

/// Where unit `i` starts, if that is the start of a line.
fn line_start(units: &[Entity], i: usize, text: &str) -> Option<usize> {
    let at = units.get(i)?.span.start;
    (at == 0 || text.as_bytes().get(at - 1) == Some(&b'\n')).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::super::{line_picks, merge_files_report, units, MergeOptions, MergeReport};
    use super::*;
    use crate::line::{ConflictStyle, DiffAlgorithm, MergeLevel};
    use crate::matching::match_entities;
    use crate::merge::{FallbackReason, MergeStrategy};
    use crate::parse::{parse_entities, parse_with_tree};
    use crate::Language;
    use std::path::Path;

    const STYLES: [ConflictStyle; 3] = [
        ConflictStyle::Merge,
        ConflictStyle::Diff3,
        ConflictStyle::Zdiff3,
    ];

    fn report(files: [&str; 3], line: line::MergeOptions) -> MergeReport {
        let opts = MergeOptions {
            line,
            ..MergeOptions::default()
        };
        let [b, o, t] = files;
        merge_files_report(Path::new("f.spec.ts"), b, o, t, &opts).unwrap()
    }

    /// The text inside the conflict blocks, and the text outside them.
    fn split(text: &str) -> (String, String) {
        let (mut inside, mut outside) = (String::new(), String::new());
        let mut open = false;
        for row in text.split_inclusive('\n') {
            open |= row.starts_with("<<<<<<<");
            if open { &mut inside } else { &mut outside }.push_str(row);
            open &= !row.starts_with(">>>>>>>");
        }
        (inside, outside)
    }

    fn assert_picks_parse(text: &str) -> [String; 2] {
        let picks = line_picks(text, 0).expect("well-formed markers");
        for p in &picks {
            assert!(parse_entities(Language::TypeScript, p).is_ok(), "{p}");
        }
        picks
    }

    /// `localized` on whole files, units folded as the merge folds them.
    fn direct(files: [&str; 3], whole_units: bool) -> Option<Merged> {
        direct_in(Language::TypeScript, files, whole_units)
    }

    fn direct_in(lang: Language, files: [&str; 3], whole_units: bool) -> Option<Merged> {
        let [base, ours, theirs] = files;
        let src = Sources { base, ours, theirs };
        let parses = files.map(|s| parse_with_tree(lang, s).unwrap());
        let [pb, po, pt] = &parses;
        let [b, o, t] = [(pb, base), (po, ours), (pt, theirs)]
            .map(|(p, s)| units(p.entities.clone(), s, true, None, &HashSet::new()));
        let changes = match_entities(&b, &o, &t, src);
        let opts = line::MergeOptions::default();
        let units = [&b[..], &o, &t];
        localized(lang, src, [pb, po, pt], units, &changes, &opts, whole_units)
    }

    /// nest 5d1b19bca65c `router-response-controller.spec.ts`: 39 blocks
    /// before, 3 in git.
    #[test]
    fn nest_router_response_controller() {
        let dir = crate::test_support::manifest_dir().join(
            "../../tests/fixtures/deleted_parent_bench/nest_5d1b19b_router_response_controller_spec",
        );
        let read = |v: &str| std::fs::read_to_string(dir.join(v)).unwrap();
        let (b, o, t) = (read("base.ts"), read("ours.ts"), read("theirs.ts"));
        let git_merge = line::MergeOptions {
            diff_algorithm: DiffAlgorithm::Histogram,
            level: MergeLevel::Zealous,
            ..line::MergeOptions::default()
        };
        for opts in [line::MergeOptions::default(), git_merge] {
            let r = report([&b, &o, &t], opts);
            let text = r.outcome.text();
            assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
            assert!((1..=8).contains(&r.outcome.conflicts()), "{text}");
            let git = line_merge(&b, &o, &t, &opts);
            assert_eq!(r.line_conflicts, Some(git.conflicts));
            assert!(
                text.len() * 10 <= git.text.len() * 11,
                "{} bytes, git {}",
                text.len(),
                git.text.len()
            );

            let (inside, outside) = split(text);
            assert!(!inside.contains("should call send()"), "{inside}");
            let from = |s: &str, start: &str, end: &str| {
                let at = s.find(start).unwrap();
                let len = s[at..].find(end).unwrap() + end.len();
                s[at..at + len].to_owned()
            };
            let send = from(&o, "        it('should call send()'", "\n        });\n");
            assert!(outside.contains(&send), "{outside}");

            let [ours, theirs] = assert_picks_parse(text);
            let suite = from(&o, "    describe('when RequestMethod is not", "\n    });\n");
            assert!(ours.contains(&suite), "{ours}");
            assert!(theirs.contains("should return 201 for POST"), "{theirs}");
        }
    }

    const FIRST: &str = "\
describe('first', () => {
  it('sends', () => {
    expect(send.called).to.be.true;
  });
});

";
    const NESTED: &str = "\
describe('status', () => {
  describe('when not POST', () => {
    it('returns 200', () => {
      expect(status(GET)).to.be.eql(200);
    });
  });
});

";
    const FLAT: &str = "\
describe('status', () => {
  it('returns 201 for POST', () => {
    expect(status(POST)).to.be.eql(201);
  });

  methods
    .filter(method => method !== POST)
    .forEach(method => {
      it(`returns 200 for ${method}`, () => {
        expect(status(method)).to.be.eql(200);
      });
    });
});

";
    const LAST: &str = "\
describe('last', () => {
  it('ends', () => {
    expect(end.called).to.be.true;
  });
});
";

    /// The same shape, small: one side flattens a nested suite the other
    /// edits, and the editor also edits another suite. Both add a rival
    /// case to the last suite, so the line merge decides, and its hunk ends
    /// on a closer of the flattened suite that it does not own.
    fn flattened() -> [String; 3] {
        let last = |event: &str| {
            let case = format!(
                "  it('closes on {event} close', () => {{\n    {event}.emit('close');\n  }});\n"
            );
            LAST.replace("  });\n});", &format!("  }});\n{case}}});"))
        };
        let editor = format!("{FIRST}{NESTED}{}", last("request"))
            .replace("send.called).to.be.true", "send).toHaveBeenCalled()")
            .replace("to.be.eql(200)", "toEqual(200)");
        [
            format!("{FIRST}{NESTED}{LAST}"),
            editor,
            format!("{FIRST}{FLAT}{}", last("socket")),
        ]
    }

    #[test]
    fn edits_to_another_suite_stay_outside_the_conflict() {
        let [base, editor, flat] = flattened();
        for style in STYLES {
            for editor_is_ours in [true, false] {
                let (o, t) = if editor_is_ours {
                    (&editor, &flat)
                } else {
                    (&flat, &editor)
                };
                let opts = line::MergeOptions {
                    style,
                    ..line::MergeOptions::default()
                };
                let r = report([&base, o, t], opts);
                let text = r.outcome.text();
                assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
                assert_eq!(r.outcome.conflicts(), 2, "{text}");
                let (inside, outside) = split(text);
                assert!(
                    outside.contains("expect(send).toHaveBeenCalled()"),
                    "{text}"
                );
                assert!(!inside.contains("send"), "{text}");
                let picks = assert_picks_parse(text);
                let [edited, flattened] = if editor_is_ours {
                    picks
                } else {
                    let [a, b] = picks;
                    [b, a]
                };
                assert!(edited.contains("toEqual(200)"), "{text}");
                assert!(flattened.contains("returns 201 for POST"), "{text}");
            }
        }
    }

    /// One side drops a header comment, the other moves it: a line merge of
    /// the header alone is clean and brings the comment back unmarked.
    #[test]
    fn a_contested_header_is_not_localized() {
        let [base, editor, flat] = flattened();
        let base = format!("// X\n\n// Y\n\n{base}");
        let editor = format!("// Y\n\n{editor}");
        let flat = format!("// Y\n// more\n\n// X\n\n{flat}");
        for files in [[&base, &editor, &flat], [&base, &flat, &editor]] {
            let r = report(files.map(String::as_str), Default::default());
            let text = r.outcome.text();
            assert!(r.outcome.conflicts() > 0, "{text}");
            assert!(!split(text).1.contains("// X"), "{text}");
        }
    }

    const A: &str = "function a() {\n  return 1;\n}\n\n";
    const B: &str = "function b() {\n  return 2;\n}\n\n";
    const C: &str = "function c() {\n  return 3;\n}\n";

    #[test]
    fn a_moved_or_repeated_unit_is_no_cut() {
        let base = format!("{A}{B}{C}");
        let edited = base.replace("return 2", "return 20");
        let moved = format!("{B}{A}{C}").replace("return 2", "return 21");
        assert!(direct([&base, &moved, &edited], false).is_none());
        assert!(direct([&base, &edited, &moved], false).is_none());
        // Every unit repeated: nothing to cut at.
        let twice = format!("{A}{A}");
        let one = twice.replace("return 1", "return 10");
        let two = twice.replace("return 1", "return 11");
        assert!(direct([&twice, &one, &two], false).is_none());
    }

    #[test]
    fn nothing_in_conflict_is_none() {
        let base = format!("{A}{B}{C}");
        let ours = base.replace("return 1", "return 10");
        let theirs = base.replace("return 3", "return 30");
        assert!(direct([&base, &ours, &theirs], false).is_none());
    }

    /// Two insertions slid to one place are a conflict of the unit, but not
    /// one that was localized: alone, the whole file still conflicts.
    #[test]
    fn a_slid_insertion_conflicts_only_beside_another_conflict() {
        let func = |body: &str| format!("function f(x) {{\n{body}}}\n\n");
        let block = |call: &str| format!("  if (x) {{\n    {call}(x);\n  }}\n");
        let base = format!("{A}{}{C}", func(&block("old")));
        let one = format!("{A}{}{C}", func(&(block("one") + &block("old"))));
        let two = format!("{A}{}{C}", func(&format!("  two(x);\n{}", block("old"))));
        let opts = line::MergeOptions::default();
        assert!(line_merge(&base, &one, &two, &opts).is_clean());
        for (o, t) in [(&one, &two), (&two, &one)] {
            for whole_units in [false, true] {
                assert!(direct([&base, o, t], whole_units).is_none());
                let o = o.replace("return 3", "return 30");
                let t = t.replace("return 3", "return 31");
                let m = direct([&base, &o, &t], whole_units).unwrap();
                let (_, outside) = split(&m.text);
                assert!(!outside.contains("one(x)"), "{}", m.text);
                assert!(!outside.contains("two(x)"), "{}", m.text);
                assert_eq!(line_picks(&m.text, 0).unwrap(), [o, t]);
            }
        }
    }

    /// A literal's clean line merge that revives an item or doubles a key
    /// conflicts, but on its own it localizes nothing either.
    #[test]
    fn a_literal_clash_conflicts_only_beside_another_conflict() {
        let ts = |rows: &str| format!("{A}const X = [\n{rows}];\n\n{C}");
        let py =
            |unit: &str| format!("def a():\n    return 1\n\n\n{unit}\n\ndef c():\n    return 3\n");
        let list = |rows: &str| py(&format!("X = [\n{rows}]\n"));
        let dict = |rows: &str| py(&format!("X = {{\n{rows}}}\n"));
        let (rest, gone) = ("  'b',\n  'c',\n", "  'gone',\n");
        let moved = [
            format!("{gone}{rest}"),
            rest.to_owned(),
            format!("{rest}{gone}"),
        ];
        let pairs = "  'b': 2,\n  'c': 3,\n  'd': 4,\n";
        let doubled = [
            pairs.to_owned(),
            pairs.replace("  'c'", "  'gone': 5,\n  'c'"),
            format!("{pairs}  'gone': 6,\n"),
        ];
        for (name, lang, [base, one, two]) in [
            (
                "TS list",
                Language::TypeScript,
                moved.each_ref().map(|s| ts(s)),
            ),
            (
                "Python list",
                Language::Python,
                moved.each_ref().map(|s| list(s)),
            ),
            (
                "Python dict",
                Language::Python,
                doubled.each_ref().map(|s| dict(s)),
            ),
        ] {
            let m = line_merge(&base, &one, &two, &line::MergeOptions::default());
            assert!(m.is_clean() && m.text.contains("'gone'"), "{name}");
            for (o, t) in [(&one, &two), (&two, &one)] {
                for whole_units in [false, true] {
                    assert!(
                        direct_in(lang, [&base, o, t], whole_units).is_none(),
                        "{name}"
                    );
                    let o = o.replace("return 3", "return 30");
                    let t = t.replace("return 3", "return 31");
                    let m = direct_in(lang, [&base, &o, &t], whole_units).unwrap();
                    let (_, outside) = split(&m.text);
                    assert!(!outside.contains("'gone'"), "{name}: {}", m.text);
                    assert_eq!(line_picks(&m.text, 0).unwrap(), [o, t], "{name}");
                }
            }
        }
    }

    #[test]
    fn a_unit_is_read_with_the_file_s_grammar() {
        for lang in LANGS {
            assert_eq!(grammars(lang), [lang]);
        }
        for name in ["rust", "java"] {
            let lang = Language::from_name(name).unwrap();
            assert_eq!(grammars(lang), LANGS);
        }
    }

    /// Two names of one Go map key, added apart: read from the caller's
    /// parses, the unit conflicts, though its line merge is clean.
    #[test]
    fn a_go_key_under_two_names_conflicts_its_unit() {
        let map = |first: &str, last: &str| {
            format!(
                "package p\n\ntype M map[string]int\n\nvar A, B = \"x\", \"x\"\n\n\
                 var m = M{{\n{first}\t\"k\": 1,\n\t\"l\": 2,\n\t\"n\": 3,\n{last}}}\n\n\
                 func c() int {{\n\treturn 3\n}}\n"
            )
        };
        let base = map("", "");
        let ours = map("\tA: 5,\n", "").replace("return 3", "return 30");
        let theirs = map("", "\tB: 6,\n").replace("return 3", "return 31");
        assert!(!line_merge(
            &map("", ""),
            &map("\tA: 5,\n", ""),
            &map("", "\tB: 6,\n"),
            &Default::default()
        )
        .text
        .contains("<<<<<<<"));
        for files in [[&base, &ours, &theirs], [&base, &theirs, &ours]] {
            let m = direct_in(Language::Go, files.map(String::as_str), false).unwrap();
            let (inside, outside) = split(&m.text);
            assert!(
                inside.contains("A: 5") && inside.contains("B: 6"),
                "{}",
                m.text
            );
            assert!(
                !outside.contains("A: 5") && !outside.contains("B: 6"),
                "{}",
                m.text
            );
        }
    }

    #[test]
    fn a_delete_against_an_edit_conflicts_alone() {
        let base = format!("{A}{B}{C}");
        let deleted = format!("{A}{C}").replace("return 3", "return 30");
        let edited = base.replace("return 2", "return 20");
        for files in [[&base, &deleted, &edited], [&base, &edited, &deleted]] {
            let m = direct(files.map(String::as_str), false).unwrap();
            assert_eq!(m.conflicts, 1, "{}", m.text);
            let (inside, outside) = split(&m.text);
            assert!(inside.contains("return 20;"), "{}", m.text);
            assert!(outside.contains("return 30;"), "{}", m.text);
        }
    }

    #[test]
    fn whole_units_conflict_without_a_line_merge() {
        let body = |x: u8, y: u8, z: u8| {
            format!("function a() {{\n  x({x});\n  k1();\n  k2();\n  k3();\n  k4();\n  y({y});\n  z({z});\n}}\n")
        };
        let (base, ours, theirs) = (body(0, 0, 0), body(1, 1, 0), body(0, 2, 0));
        let files = [&base[..], &ours, &theirs];
        let lines = direct(files, false).unwrap();
        assert_eq!(lines.conflicts, 1, "{}", lines.text);
        // Ours' own edit to `x` merges by lines, and conflicts as a unit.
        assert!(split(&lines.text).1.contains("x(1)"), "{}", lines.text);
        let whole = direct(files, true).unwrap();
        assert!(split(&whole.text).0.contains("x(1)"), "{}", whole.text);
        assert_eq!(line_picks(&whole.text, 0).unwrap(), [ours, theirs]);
    }

    #[test]
    fn crlf_and_a_missing_final_newline() {
        let [base, editor, flat] = flattened();
        let crlf = |s: &String| s.replace('\n', "\r\n");
        let chopped = |s: &String| s.trim_end().to_owned();
        let all = [base, editor, flat];
        for files in [
            all.each_ref().map(crlf),
            all.each_ref().map(chopped),
            all.each_ref().map(|s| chopped(&crlf(s))),
            [all[0].clone(), chopped(&all[1]), all[2].clone()],
        ] {
            let [b, o, t] = files.each_ref().map(String::as_str);
            for sides in [[b, o, t], [b, t, o]] {
                for whole_units in [false, true] {
                    let m = direct(sides, whole_units).unwrap();
                    assert!(m.conflicts > 0);
                    assert!(split(&m.text).1.contains("toHaveBeenCalled"), "{}", m.text);
                    assert_picks_parse(&m.text);
                }
                assert!(report(sides, Default::default()).outcome.conflicts() > 0);
            }
        }
    }
}
