//! Check conflict packets against the merge inputs they are built from.
//!
//! An agent resolves a conflict from its packet alone, so every conflict must
//! be in the packet, with each side's exact code (bead yonk-u9e3g).
use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed},
};
use std::path::Path;
use yonk_core::line::{self, ConflictStyle};
use yonk_core::merge::merge_files_report;
use yonk_core::packet::{self, Caller, Intent, Packet, PacketFinding, PacketInput};
use yonk_core::parse::parse_entities;
use yonk_core::{Language, MergeOptions, MergeOutcome};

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

const NAMES: [&str; 4] = ["f0", "é1", "名2", "g3"];
const VALUES: [&str; 6] = ["zero", "é", "名前", "🦀 x", "a b", "ß"];
const PATHS: [&str; 3] = ["src/a.ts", "a.py", "名/a.go"];
const NOTE: &str = ".git/yonk/conflicts/é.json";

/// The value index of each assignment line, per function.
type Values = Vec<Vec<usize>>;

/// One function, with LF line endings. The assignment lines of two functions
/// are the same text when their values are, so conflicts can be identical.
fn function(lang: usize, id: usize, values: &[usize]) -> String {
    let name = NAMES[id];
    // Later functions call the first one, so entries have callers.
    let result = if id == 0 { "1" } else { "f0()" };
    let (head, assign, tail) = match lang {
        0 => (
            format!("function {name}() {{\n"),
            ["  let v", " = \"", "\";\n"],
            format!("  return {result};\n}}\n"),
        ),
        1 => (
            format!("def {name}():\n"),
            ["    v", " = \"", "\"\n"],
            format!("    return {result}\n"),
        ),
        _ => (
            format!("func {name}() int {{\n"),
            ["\tv", " := \"", "\"\n"],
            format!("\treturn {result}\n}}\n"),
        ),
    };
    let mut s = head;
    for (i, &v) in values.iter().enumerate() {
        s.push_str(&format!(
            "{}{i}{}{}{}",
            assign[0], assign[1], VALUES[v], assign[2]
        ));
    }
    s + &tail
}

fn render(lang: usize, values: &Values, final_newline: bool) -> String {
    let functions: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(id, v)| function(lang, id, v))
        .collect();
    let mut s = String::from(if lang == 2 { "package p\n\n" } else { "" });
    s.push_str(&functions.join(if lang == 1 { "\n\n" } else { "\n" }));
    if !final_newline {
        s.pop();
    }
    s
}

#[derive(Debug, Clone)]
struct Files {
    lang: usize,
    /// Base, ours and theirs.
    values: [Values; 3],
    texts: [String; 3],
    /// Functions with a line that both sides changed, differently.
    clashing: Vec<usize>,
    crlf: bool,
    style: ConflictStyle,
    marker_size: usize,
}

fn files() -> impl Strategy<Value = Files> {
    let edit = || (any::<Index>(), any::<Index>(), 0..VALUES.len());
    let edits = || prop::collection::vec(edit(), 0..6);
    // A clash: function, line, and what each side adds to the base value.
    // Its line is one that every function has, for identical blocks.
    let clash = (any::<Index>(), 0usize..3, 1usize..3, 3usize..6);
    (
        (
            0usize..3,
            prop::collection::vec(prop::collection::vec(Just(0usize), 3..9), 2..5),
            edits(),
            edits(),
            clash,
            any::<bool>(),
        ),
        (
            any::<[bool; 3]>(),
            any::<bool>(),
            prop::sample::select(vec![
                ConflictStyle::Merge,
                ConflictStyle::Diff3,
                ConflictStyle::Zdiff3,
            ]),
            prop::sample::select(vec![0usize, 7, 10]),
        ),
    )
        .prop_map(
            |(
                (lang, base, ours, theirs, (func, line, a, b), twice),
                (newline, crlf, style, marker_size),
            )| {
                let mut values = [base.clone(), base.clone(), base];
                for (side, edits) in [(1, ours), (2, theirs)] {
                    for (f, l, v) in edits {
                        let f = f.index(values[side].len());
                        let l = l.index(values[side][f].len());
                        values[side][f][l] = v;
                    }
                }
                let count = values[0].len();
                let func = func.index(count);
                for f in [func, (func + 1) % count]
                    .into_iter()
                    .take(1 + usize::from(twice))
                {
                    values[1][f][line] = a;
                    values[2][f][line] = b;
                }
                let clashing = (0..count)
                    .filter(|&f| {
                        (0..values[0][f].len()).any(|l| {
                            let [b, o, t] = [0, 1, 2].map(|v| values[v][f][l]);
                            b != o && b != t && o != t
                        })
                    })
                    .collect();
                let texts = [0, 1, 2].map(|v| {
                    let s = render(lang, &values[v], newline[v]);
                    if crlf {
                        s.replace('\n', "\r\n")
                    } else {
                        s
                    }
                });
                Files {
                    lang,
                    values,
                    texts,
                    clashing,
                    crlf,
                    style,
                    marker_size,
                }
            },
        )
}

#[derive(Debug, Clone)]
enum Damage {
    None,
    Truncate(Index),
    Garbage(Index, &'static str),
}

fn damage() -> impl Strategy<Value = Damage> {
    prop_oneof![
        2 => Just(Damage::None),
        2 => any::<Index>().prop_map(Damage::Truncate),
        // No run of 7 marker characters: that side would hold a marker.
        2 => (
            any::<Index>(),
            prop::sample::select(vec!["(", "}}", "\"é", "\0", "<<<<< x"]),
        )
            .prop_map(|(at, text)| Damage::Garbage(at, text)),
    ]
}

impl Damage {
    fn apply(&self, text: &str) -> String {
        match self {
            Damage::None => text.to_owned(),
            Damage::Truncate(at) => {
                let mut end = at.index(text.len() + 1);
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                text[..end].to_owned()
            }
            Damage::Garbage(at, garbage) => {
                let mut lines: Vec<_> = text.split_inclusive('\n').collect();
                let line = format!("{garbage}\n");
                lines.insert(at.index(lines.len()), &line);
                lines.concat()
            }
        }
    }
}

/// A conflict block, read by this test's own parser.
#[derive(Debug, Default)]
struct Block {
    line: usize,
    /// Base, ours and theirs, as in the merged text.
    sides: [String; 3],
}

fn blocks(merged: &str, marker_size: usize) -> Vec<Block> {
    let size = if marker_size == 0 { 7 } else { marker_size };
    let marker = |c: &str, label: &str| c.repeat(size) + label;
    let open = marker("<", " ours");
    let base = marker("|", " base");
    let split = marker("=", "");
    let close = marker(">", " theirs");
    let mut out = Vec::new();
    let mut open_block: Option<(Block, usize)> = None;
    for (i, line) in merged.split_inclusive('\n').enumerate() {
        let body = line.trim_end_matches(['\r', '\n']);
        if body == open {
            assert!(open_block.is_none(), "nested block:\n{merged}");
            let block = Block {
                line: i + 1,
                ..Block::default()
            };
            open_block = Some((block, 1));
        } else if let Some((block, side)) = &mut open_block {
            if body == base {
                *side = 0;
            } else if body == split {
                *side = 2;
            } else if body == close {
                out.extend(open_block.take().map(|(b, _)| b));
            } else {
                block.sides[*side].push_str(line);
            }
        }
    }
    assert!(open_block.is_none(), "unterminated block:\n{merged}");
    out
}

/// `side` without the line ending the merge adds, before a marker, to a
/// version that has no final newline.
fn exact<'a>(side: &'a str, version: &str) -> &'a str {
    if version.contains(side) || version.ends_with('\n') {
        return side;
    }
    ["\n", "\r\n"]
        .iter()
        .filter_map(|eol| side.strip_suffix(eol))
        .find(|s| version.contains(s))
        .unwrap_or(side)
}

/// Merge the texts and build the packet; `None` when the merge is clean.
fn conflicted(files: &Files, texts: &[String; 3]) -> Option<(String, usize, Packet)> {
    let path = PATHS[files.lang];
    let [base, ours, theirs] = texts;
    let opts = MergeOptions {
        line: line::MergeOptions {
            style: files.style,
            marker_size: files.marker_size,
            ..line::MergeOptions::default()
        },
        ..MergeOptions::default()
    };
    let report = merge_files_report(Path::new(path), base, ours, theirs, &opts).unwrap();
    let MergeOutcome::Conflict { merged, conflicts } = report.outcome else {
        return None;
    };
    let input = PacketInput {
        path,
        base,
        ours,
        theirs,
        merged: &merged,
        marker_size: files.marker_size,
    };
    let intent = Intent {
        ours: Some("feat: é".into()),
        theirs: None,
    };
    let packet = packet::build(&input, intent);
    Some((merged, conflicts, packet))
}

/// Everything that holds for the packet of any conflicted merge.
fn check(
    files: &Files,
    texts: &[String; 3],
    (merged, conflicts, packet): (&str, usize, &Packet),
    budget: Index,
) {
    let blocks = blocks(merged, files.marker_size);
    assert_eq!(blocks.len(), conflicts, "{merged}");
    let mut lines: Vec<_> = packet
        .conflicts
        .iter()
        .flat_map(|c| c.lines.clone())
        .collect();
    lines.sort_unstable();
    let opening: Vec<_> = blocks.iter().map(|b| b.line).collect();
    assert_eq!(lines, opening, "each block on one entry:\n{merged}");

    check_texts(files, texts, &blocks, packet);
    check_json(packet);
    check_trim(packet, budget);
    check_annotations(merged, packet);

    for text in texts {
        assert!(packet::is_resolved(text, files.marker_size), "{text}");
    }
    for text in [
        merged,
        &packet::annotate_markers(merged, packet, NOTE),
        &packet::annotate_entity_markers(merged, packet, NOTE),
    ] {
        assert!(!packet::is_resolved(text, files.marker_size), "{text}");
    }
}

fn check_texts(files: &Files, texts: &[String; 3], blocks: &[Block], packet: &Packet) {
    let lang = Language::from_path(Path::new(PATHS[files.lang])).unwrap();
    let parses = [0, 1, 2].map(|v| parse_entities(lang, &texts[v]).is_ok());
    for entry in &packet.conflicts {
        let own: Vec<_> = blocks
            .iter()
            .filter(|b| entry.lines.contains(&b.line))
            .collect();
        let named = entry.entity.is_some();
        assert!(named || own.len() == 1, "{entry:#?}");
        let got = [&entry.base, &entry.ours, &entry.theirs];
        for (v, version) in texts.iter().enumerate() {
            let Some(text) = got[v] else {
                let absent = named && parses[v];
                let no_base = v == 0 && files.style == ConflictStyle::Merge;
                assert!(absent || no_base, "side {v} is missing: {entry:#?}");
                continue;
            };
            // Not a whole entity: the blocks' own sides, and nothing else.
            if !named || !parses[v] {
                let sides: Vec<_> = own.iter().map(|b| exact(&b.sides[v], version)).collect();
                assert_eq!(text, &sides.concat(), "side {v}: {entry:#?}");
                for side in &sides {
                    assert!(version.contains(side), "side {v}: {side:?}\n{version}");
                }
                // Several blocks: the text is their sides joined, which need
                // not be one stretch of the version. Each was checked above.
                if own.len() > 1 {
                    continue;
                }
            }
            assert!(
                version.contains(text.as_str()),
                "side {v}: {text:?}\n{version}"
            );
        }
        if named {
            for block in own {
                let tied = [1, 2].into_iter().any(|v| {
                    let text = got[v].as_deref().unwrap_or_default().trim();
                    let side = block.sides[v].trim();
                    !text.is_empty()
                        && !side.is_empty()
                        && (text.contains(side) || side.contains(text))
                });
                assert!(tied, "{block:#?} is not of {entry:#?}");
            }
        }
    }
}

fn check_json(packet: &Packet) {
    let json = packet::to_json(packet);
    assert_eq!(&serde_json::from_str::<Packet>(&json).unwrap(), packet);
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    let entries = value["conflicts"].as_array().unwrap();
    assert_eq!(entries.len(), packet.conflicts.len());
    for (got, want) in entries.iter().zip(&packet.conflicts) {
        for (key, text) in [
            ("base", &want.base),
            ("ours", &want.ours),
            ("theirs", &want.theirs),
        ] {
            assert!(got.get(key).is_some(), "{key}");
            assert_eq!(got[key].as_str(), text.as_deref(), "{key}");
        }
    }
}

fn check_trim(packet: &Packet, budget: Index) {
    // Generated merges rarely have findings, so add some.
    let finding = |n: usize| PacketFinding {
        kind: "broken-reference".into(),
        symbol: format!("名{n}"),
        side: None,
        message: "é".repeat(n * 20),
    };
    let mut full = packet.clone();
    full.findings.extend((1..4).map(finding));
    for (i, c) in full.conflicts.iter_mut().enumerate() {
        c.findings.extend((0..=i % 3).map(finding));
    }
    let size = packet::to_json(&full).len();
    for budget in [0, budget.index(size), size] {
        let mut cut = full.clone();
        packet::trim(&mut cut, budget);
        let (mut callers, mut findings) = (0, 0);
        let mut left = cut.findings.len();
        // Put back what was cut, checking that only list tails were: then
        // the packet must be the full one again.
        let mut restored = cut.clone();
        assert_eq!(cut.conflicts.len(), full.conflicts.len());
        for (c, f) in restored.conflicts.iter_mut().zip(&full.conflicts) {
            left += c.callers.len() + c.findings.len();
            callers += restore::<Caller>(&mut c.callers, &f.callers);
            findings += restore(&mut c.findings, &f.findings);
        }
        findings += restore(&mut restored.findings, &full.findings);
        assert_eq!(cut.trimmed.callers, callers);
        assert_eq!(cut.trimmed.findings, findings);
        restored.trimmed = full.trimmed;
        assert_eq!(restored, full);
        assert!(packet::to_json(&cut).len() <= budget || left == 0);
        if budget == size {
            assert_eq!(cut, full, "nothing to cut");
        }
    }
}

/// Append the items of `full` that `cut` lacks at its end; how many.
fn restore<T: Clone + PartialEq + std::fmt::Debug>(cut: &mut Vec<T>, full: &[T]) -> usize {
    assert!(full.starts_with(cut), "{cut:?} is no prefix of {full:?}");
    let missing = &full[cut.len()..];
    cut.extend_from_slice(missing);
    missing.len()
}

fn check_annotations(merged: &str, packet: &Packet) {
    for named_only in [false, true] {
        let annotated = if named_only {
            packet::annotate_entity_markers(merged, packet, NOTE)
        } else {
            packet::annotate_markers(merged, packet, NOTE)
        };
        let before: Vec<_> = merged.split_inclusive('\n').collect();
        let after: Vec<_> = annotated.split_inclusive('\n').collect();
        assert_eq!(before.len(), after.len(), "{annotated}");
        let mut stripped = String::new();
        for (i, (old, new)) in before.iter().zip(&after).enumerate() {
            let entry = packet
                .conflicts
                .iter()
                .filter(|c| !named_only || c.entity.is_some())
                .find(|c| c.lines.contains(&(i + 1)));
            let Some(entry) = entry else {
                assert_eq!(old, new);
                stripped.push_str(new);
                continue;
            };
            let note = match &entry.entity {
                Some(name) => format!(" (yonk: {name}, {NOTE})"),
                None => format!(" (yonk: {NOTE})"),
            };
            let body = new.trim_end_matches(['\r', '\n']);
            stripped.push_str(body.strip_suffix(&note).expect("a note on the marker"));
            stripped.push_str(&new[body.len()..]);
        }
        assert_eq!(stripped, merged);
    }
}

/// A line of an arbitrary "merged" text: a marker run or some code.
fn any_line() -> impl Strategy<Value = String> {
    let eol = || prop::sample::select(vec!["\n", "\n", "\r\n", "\r", ""]);
    let marker = (
        prop::sample::select(vec!["<", "|", "=", ">"]),
        prop_oneof![4 => Just(7usize), 1 => 0usize..12],
        prop::sample::select(vec!["", " ", " ours", "é", " 名 (yonk: x)"]),
        eol(),
    )
        .prop_map(|(c, n, label, eol)| c.repeat(n) + label + eol);
    let code = (
        prop::sample::select(vec![
            "",
            "}",
            "def f0():",
            "    v0 = \"é\"",
            "function f0() {",
            "  let v0 = \"名前\";",
            "func f0() int {",
            "\"é",
            "\0",
        ]),
        eol(),
    )
        .prop_map(|(s, eol)| format!("{s}{eol}"));
    prop_oneof![3 => marker, 2 => code]
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn packets_hold_every_conflict_and_each_functions_code(
        files in files(),
        budget in any::<Index>(),
    ) {
        let (merged, conflicts, packet) =
            conflicted(&files, &files.texts).expect("both sides changed one line");
        prop_assert!(conflicts > 0);
        check(&files, &files.texts, (&merged, conflicts, &packet), budget);

        for entry in &packet.conflicts {
            let Some(name) = &entry.entity else { continue };
            let id = NAMES.iter().position(|n| n == name).expect("a function");
            for (v, text) in [&entry.base, &entry.ours, &entry.theirs].into_iter().enumerate() {
                let mut want = function(files.lang, id, &files.values[v][id]);
                if files.crlf {
                    want = want.replace('\n', "\r\n");
                }
                let got = text.as_deref().map(str::trim);
                prop_assert_eq!(got, Some(want.trim()), "side {} of {}", v, name);
            }
        }
        for &id in &files.clashing {
            let found = packet.conflicts.iter().any(|c| c.entity.as_deref() == Some(NAMES[id]));
            prop_assert!(found, "{} is not in the packet:\n{}", NAMES[id], merged);
        }
    }

    #[test]
    fn packets_of_damaged_files_hold_exact_code(
        files in files(),
        damage in [damage(), damage(), damage()],
        budget in any::<Index>(),
    ) {
        let texts = [0, 1, 2].map(|v| damage[v].apply(&files.texts[v]));
        if let Some((merged, conflicts, packet)) = conflicted(&files, &texts) {
            check(&files, &texts, (&merged, conflicts, &packet), budget);
        }
    }

    #[test]
    fn arbitrary_merged_text_never_panics(
        files in files(),
        damage in [damage(), damage(), damage()],
        lines in prop::collection::vec(any_line(), 0..24),
        marker_size in prop_oneof![4 => Just(7usize), 2 => 0usize..12, 1 => any::<usize>()],
        budget in any::<Index>(),
    ) {
        let texts = [0, 1, 2].map(|v| damage[v].apply(&files.texts[v]));
        let merged = lines.concat();
        let packet = packet::build(
            &PacketInput {
                path: PATHS[files.lang],
                base: &texts[0],
                ours: &texts[1],
                theirs: &texts[2],
                merged: &merged,
                marker_size,
            },
            Intent::default(),
        );
        check_json(&packet);
        check_trim(&packet, budget);
        check_annotations(&merged, &packet);
        let resolved = packet::is_resolved(&merged, marker_size);
        prop_assert!(packet.conflicts.is_empty() || !resolved, "{}", merged);
    }
}
