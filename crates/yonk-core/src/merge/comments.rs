//! Stand-alone section comments (`// ---- fixtures`, `# --- helpers`) as
//! units of their own.
//!
//! [`units`](super::units) folds a comment between two definitions into the
//! unit before it. That is a different unit on each side when both sides
//! insert a definition right before the comment: in base the comment ends
//! the import block, in ours it ends ours' new function, in theirs theirs'
//! new function. The merge then emits it twice and falls back to a line
//! merge that conflicts. As a unit of its own, keyed by its text, the
//! comment stays put and both insertions land before it (or after it, when
//! both sides insert there).
//!
//! The key is the comment's text, so an edit to it reads as a delete plus an
//! add, and the matcher sees no move of it. Both would let a clean merge lose
//! or misplace a change, so the split is only kept when every version keeps
//! base's section comments, in base's order relative to the units around
//! them, with no key repeated in a version and none added on both sides, or
//! when comments were purely deleted ([`stable`]). Otherwise [`join`] folds
//! them back, exactly as `units` would have without the split.

use crate::{Entity, EntityKind, Language};
use std::collections::{HashMap, HashSet};

/// Name prefix of a section-comment unit; the rest is its text.
pub(super) const COMMENT: &str = "$comment:";

/// The line-comment openers of `lang` that may start a section comment, or
/// `None` for a language this split is not done for.
pub(super) fn openers(lang: Language) -> Option<&'static [&'static str]> {
    match lang.name() {
        "python" => Some(&["#"]),
        "typescript" | "tsx" | "javascript" | "go" | "rust" | "java" => Some(&["//", "/*", "*"]),
        _ => None,
    }
}

/// Where each comment paragraph of `text` ends, if `text` (the folded part
/// of an interstitial, from its start up to the end of its last non-blank
/// line) is a stand-alone comment block: past the rest of the previous
/// unit's last line, at least one blank line, then only blank lines and
/// comment lines that start at column 0 with one of `openers` (or continue
/// a `/* ... */` block) and hold no code after a comment's `*/` (`/* init */
/// setup();` is a statement, bead yonk-a9k0j). Blank lines split it into paragraphs, each a unit
/// of its own (with the blank lines before it), so a side that deletes
/// every definition between two section comments keeps them apart. The
/// last end is `text.len()`. `rest` is the remainder of the interstitial,
/// which must hold a blank line too, so the comment doesn't lead into the
/// next definition (a doc comment the parser left out).
pub(super) fn paragraphs(
    text: &str,
    at_line_start: bool,
    rest: &str,
    openers: &[&str],
) -> Option<Vec<usize>> {
    let mut lines = text.split_inclusive('\n');
    let mut at = 0;
    if !at_line_start {
        let first = lines.next().filter(|l| l.trim().is_empty())?;
        at += first.len();
    }
    let mut ends = Vec::new();
    let mut blank_before = false;
    // Inside a paragraph, and inside a `/* ... */` block (whose lines may
    // start anywhere, blank ones included).
    let (mut open, mut in_block) = (false, false);
    for line in lines {
        let blank = line.trim().is_empty();
        if in_block {
            in_block = comment_only(line, true)?;
        } else if blank {
            blank_before |= ends.is_empty() && !open;
            if open {
                ends.push(at);
                open = false;
            }
        } else if openers.iter().any(|o| line.starts_with(o)) {
            open = true;
            if line.starts_with("/*") {
                in_block = comment_only(line, false)?;
            } else if let Some((_, after)) = line.split_once("*/").filter(|_| line.starts_with('*'))
            {
                in_block = comment_only(after, false)?;
            }
        } else {
            return None;
        }
        at += line.len();
    }
    if open {
        ends.push(at);
    }
    (blank_before && !in_block && ends.last() == Some(&text.len()) && rest.contains('\n'))
        .then_some(ends)
}

/// Whether a `/* ... */` block is still open after `rest`, the rest of a
/// line that starts inside one (`in_block`) or outside; `None` when the line
/// holds anything but comments.
fn comment_only(mut rest: &str, mut in_block: bool) -> Option<bool> {
    loop {
        if in_block {
            match rest.split_once("*/") {
                Some((_, after)) => rest = after,
                None => return Some(true),
            }
            in_block = false;
        } else {
            rest = rest.trim_start();
            if rest.is_empty() || rest.starts_with("//") {
                return Some(false);
            }
            rest = rest.strip_prefix("/*")?;
            in_block = true;
        }
    }
}

/// The unit's key: [`COMMENT`] plus its comment lines, trimmed. A `#` is
/// spelled `%23`, so the key never looks like a `#n` duplicate key.
pub(super) fn key(text: &str) -> String {
    let mut name = String::from(COMMENT);
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if name.len() > COMMENT.len() {
            name.push('\n');
        }
        name.push_str(&line.replace('#', "%23"));
    }
    name
}

fn is_comment(e: &Entity) -> bool {
    e.kind == EntityKind::Interstitial && e.name.starts_with(COMMENT)
}

/// Whether the section-comment units of base, ours and theirs can be merged
/// as units: each key once per version, every base key kept by both sides,
/// no key added by both, and each side keeps each comment between the same
/// base units as base does (no unit it shares with base moved across it).
///
/// A side may also lack a base key if it purely deleted that comment: no
/// side has a key base lacks (so no edit or addition), each base key is
/// left on some side, and where it is missing its neighbours are unchanged
/// and now adjacent ([`purely_deleted`]). Folding such a comment into the
/// other side's unit before it would bring the deleted comment back.
pub(super) fn stable(base: &[Entity], ours: &[Entity], theirs: &[Entity]) -> bool {
    let keys = |v: &[Entity]| -> Option<HashSet<String>> {
        let mut set = HashSet::new();
        for e in v.iter().filter(|e| is_comment(e)) {
            if !set.insert(e.name.clone()) {
                return None;
            }
        }
        Some(set)
    };
    let (Some(b), Some(o), Some(t)) = (keys(base), keys(ours), keys(theirs)) else {
        return false;
    };
    if b.is_empty() && o.is_empty() && t.is_empty() {
        return true;
    }
    if !b.is_subset(&o) || !b.is_subset(&t) {
        let added = |v: &HashSet<String>| !v.is_subset(&b);
        if added(&o)
            || added(&t)
            || !b.iter().all(|k| o.contains(k) || t.contains(k))
            || !purely_deleted(base, ours, &o)
            || !purely_deleted(base, theirs, &t)
        {
            return false;
        }
    } else if o.iter().any(|k| !b.contains(k) && t.contains(k)) {
        return false;
    }
    let mut count: HashMap<(EntityKind, &str), usize> = HashMap::new();
    for e in base {
        *count.entry(e.key()).or_insert(0) += 1;
    }
    let index: HashMap<(EntityKind, &str), usize> = base
        .iter()
        .enumerate()
        .filter(|(_, e)| count.get(&e.key()) == Some(&1))
        .map(|(i, e)| (e.key(), i))
        .collect();
    kept_in_place(&index, ours) && kept_in_place(&index, theirs)
}

/// Whether each base section comment that `side` (with comment keys `keys`)
/// lacks was only deleted: the units around it in base, comments aside, are
/// on this side too, next to each other and as long as in base, so the
/// comment's text was not folded into either of them.
fn purely_deleted(base: &[Entity], side: &[Entity], keys: &HashSet<String>) -> bool {
    let code = |v: &[Entity]| -> Vec<(EntityKind, String, usize)> {
        v.iter()
            .filter(|e| !is_comment(e))
            .map(|e| (e.kind, e.name.clone(), e.span.len()))
            .collect()
    };
    let adjacent = code(side);
    base.iter()
        .enumerate()
        .filter(|(_, e)| is_comment(e) && !keys.contains(&e.name))
        .all(|(i, _)| {
            let before = code(&base[..i]).pop();
            let after = code(&base[i + 1..]).into_iter().next();
            match (before, after) {
                (Some(x), Some(y)) => adjacent.windows(2).any(|w| w[0] == x && w[1] == y),
                _ => false,
            }
        })
}

/// Whether every base section comment on this side has only units before
/// it that base has before it, and only units after it that base has after.
fn kept_in_place(index: &HashMap<(EntityKind, &str), usize>, side: &[Entity]) -> bool {
    let seq: Vec<(bool, usize)> = side
        .iter()
        .filter_map(|e| Some((is_comment(e), *index.get(&e.key())?)))
        .collect();
    let mut after_min = vec![usize::MAX; seq.len() + 1];
    for k in (0..seq.len()).rev() {
        after_min[k] = after_min[k + 1].min(seq[k].1);
    }
    let mut before_max: Option<usize> = None;
    for (k, &(comment, bi)) in seq.iter().enumerate() {
        if comment && (before_max.is_some_and(|m| m > bi) || after_min[k + 1] < bi) {
            return false;
        }
        before_max = Some(before_max.map_or(bi, |m| m.max(bi)));
    }
    true
}

/// Fold every section-comment unit back into the unit before it, as
/// [`units`](super::units) does without the split.
pub(super) fn join(units: &mut Vec<Entity>) {
    if !units.iter().any(is_comment) {
        return;
    }
    let mut out: Vec<Entity> = Vec::with_capacity(units.len());
    for e in units.drain(..) {
        match out.last_mut() {
            Some(prev) if is_comment(&e) => prev.span.end = e.span.end,
            _ => out.push(e),
        }
    }
    *units = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraphs_need_blank_lines_around_column_zero_comments() {
        let c = &["//", "/*", "*"];
        let py = &["#"];
        // (text, at line start, rest, openers, paragraph ends)
        type Case<'a> = (&'a str, bool, &'a str, &'a [&'a str], Option<&'a [usize]>);
        let cases: &[Case] = &[
            ("\n// ---- fixtures\n", true, "\n", c, Some(&[18])),
            // The rest of the previous unit's line, then a blank line.
            ("\n\n// ---- fixtures\n", false, "\n", c, Some(&[19])),
            ("\n/*\n * block\n */\n", true, "\n", c, Some(&[17])),
            ("\n/* one */\n/*\n\n  two\n*/\n", true, "\n", c, Some(&[24])),
            // Two paragraphs.
            ("\n# helpers\n\n# more\n", true, "\n\n", py, Some(&[11, 19])),
            ("\n// a\n// b\n\n\n// c\n", true, "\n", c, Some(&[11, 18])),
            ("\n/*\n  open\n", true, "\n", c, None),
            // No blank line before: a trailing comment of the unit before.
            ("// note\n", true, "\n", c, None),
            ("\n// note\n", false, "\n", c, None),
            ("  // end\n\n// x\n", false, "\n", c, None),
            // No blank line after: it leads into the next definition.
            ("\n// doc\n", true, "", c, None),
            // Indented, or code among the comments.
            ("\n  // indented\n", true, "\n", c, None),
            ("\n// a\nmain();\n", true, "\n", c, None),
            ("\n# a\n", true, "\n", c, None),
            ("\n// a\n", true, "\n", py, None),
            // Code after a comment's end (bead yonk-a9k0j).
            ("\n/* init */ setup();\n", true, "\n", c, None),
            ("\n/*\n x\n*/ setup();\n", true, "\n", c, None),
            ("\n/* a */ /* b */ f();\n", true, "\n", c, None),
            ("\n* a */ f();\n", true, "\n", c, None),
            // Comments alone still are.
            ("\n/* a */ /* b */\n", true, "\n", c, Some(&[17])),
            ("\n/* a */ // b\n", true, "\n", c, Some(&[14])),
            ("\n/* a */ /* b\n c */\n", true, "\n", c, Some(&[20])),
            ("\n/* a */ /* b\n", true, "\n", c, None),
            // Nothing but blank lines.
            ("\n\n", true, "\n", c, None),
        ];
        for &(text, start, rest, openers, want) in cases {
            let got = paragraphs(text, start, rest, openers);
            assert_eq!(got.as_deref(), want, "{text:?}");
        }
    }

    #[test]
    fn key_trims_and_never_looks_like_a_duplicate_key() {
        assert_eq!(key("\n// a  \n\n// b\n"), "$comment:// a\n// b");
        assert_eq!(super::super::family(&key("\n#1\n")), key("\n#1\n"));
    }

    fn unit(kind: EntityKind, name: &str, span: std::ops::Range<usize>) -> Entity {
        Entity {
            kind,
            name: name.into(),
            span,
        }
    }

    #[test]
    fn stable_only_when_comments_are_kept_in_place() {
        let f = |n: &str| unit(EntityKind::Function, n, 0..0);
        let c = |n: &str| unit(EntityKind::Interstitial, &format!("{COMMENT}{n}"), 0..0);
        let base = vec![f("a"), c("x"), f("b")];
        // (ours, theirs, want)
        let cases = vec![
            // Insertions before and after the comment.
            (
                vec![f("a"), f("n"), c("x"), f("b")],
                vec![f("a"), f("m"), c("x"), f("b")],
                true,
            ),
            (
                vec![f("a"), c("x"), f("n"), f("b")],
                vec![f("a"), c("x"), f("m"), f("b")],
                true,
            ),
            // Deletes around it.
            (vec![c("x"), f("b")], vec![f("a"), c("x")], true),
            // A pure delete on one side.
            (
                vec![f("a"), f("b")],
                vec![f("a"), f("n"), c("x"), f("b")],
                true,
            ),
            // A delete while the other side adds a comment.
            (
                vec![f("a"), f("b")],
                vec![f("a"), c("x"), c("y"), f("b")],
                false,
            ),
            // A delete, but the unit before grew: the comment may be in it.
            (
                vec![unit(EntityKind::Function, "a", 0..5), f("b")],
                base.clone(),
                false,
            ),
            // A new comment on one side.
            (vec![f("a"), c("x"), c("y"), f("b")], base.clone(), true),
            // Edited (deleted on one side).
            (vec![f("a"), c("x2"), f("b")], base.clone(), false),
            // Added on both sides.
            (
                vec![f("a"), c("x"), c("y")],
                vec![c("y"), f("a"), c("x"), f("b")],
                false,
            ),
            // Repeated in one version.
            (vec![f("a"), c("x"), f("b"), c("x")], base.clone(), false),
            // Moved, or a unit moved across it.
            (vec![f("a"), f("b"), c("x")], base.clone(), false),
            (base.clone(), vec![f("b"), c("x"), f("a")], false),
        ];
        for (k, (o, t, want)) in cases.into_iter().enumerate() {
            assert_eq!(stable(&base, &o, &t), want, "case {k}");
            assert_eq!(stable(&base, &t, &o), want, "case {k} swapped");
        }
        let none = vec![f("a"), f("b")];
        assert!(stable(&none, &none, &none));
    }

    #[test]
    fn join_folds_comments_into_the_unit_before() {
        let mut u = vec![
            unit(EntityKind::Import, "import", 0..10),
            unit(EntityKind::Interstitial, "$comment:// x", 10..20),
            unit(EntityKind::Function, "f", 20..30),
        ];
        join(&mut u);
        assert_eq!(
            u,
            vec![
                unit(EntityKind::Import, "import", 0..20),
                unit(EntityKind::Function, "f", 20..30),
            ]
        );
    }
}

#[cfg(test)]
mod merge_tests {
    use crate::merge::merge_files_report;
    use crate::{MergeOptions, MergeOutcome};
    use std::path::Path;

    fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
        merge_files_report(
            Path::new(path),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .expect("never errors")
        .outcome
    }

    const BASE: &str = "import { a } from \"a\";\n\n// ---- helpers\n\nfunction f() {}\n";

    #[test]
    fn both_sides_insert_next_to_a_section_comment_merge_clean() {
        // (ours, theirs, expected): insertions before the comment (the
        // fixtures cover each language) and after it.
        let cases = [
            (
                "import { a } from \"a\";\n\nfunction x() {}\n\n// ---- helpers\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\nfunction y() {}\n\n// ---- helpers\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\nfunction x() {}\n\nfunction y() {}\n\n// ---- helpers\n\nfunction f() {}\n",
            ),
            (
                "import { a } from \"a\";\n\n// ---- helpers\n\nfunction x() {}\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\n// ---- helpers\n\nfunction y() {}\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\n// ---- helpers\n\nfunction x() {}\n\nfunction y() {}\n\nfunction f() {}\n",
            ),
            // A section comment between two functions, not after imports.
            (
                "function e() {}\n\nfunction x() {}\n\n// ---- helpers\n\nfunction f() {}\n",
                "function e() {}\n\nfunction y() {}\n\n// ---- helpers\n\nfunction f() {}\n",
                "function e() {}\n\nfunction x() {}\n\nfunction y() {}\n\n// ---- helpers\n\nfunction f() {}\n",
            ),
        ];
        for (k, (ours, theirs, want)) in cases.into_iter().enumerate() {
            let base = if k == 2 {
                "function e() {}\n\n// ---- helpers\n\nfunction f() {}\n"
            } else {
                BASE
            };
            assert_eq!(
                merge("f.ts", base, ours, theirs),
                MergeOutcome::Clean(want.into()),
                "case {k}"
            );
        }
    }

    #[test]
    fn a_deleted_comment_stays_deleted_next_to_an_insert() {
        let base = "function a() {}\n\n// ---- helpers\n\nfunction b() {}\n";
        let ours = "function a() {}\n\nfunction d() {}\n\n// ---- helpers\n\nfunction b() {}\n";
        let theirs = "function a() {}\n\nfunction b() {}\n";
        let want = "function a() {}\n\nfunction d() {}\n\nfunction b() {}\n";
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            assert_eq!(
                merge("f.ts", base, o, t),
                MergeOutcome::Clean(want.into()),
                "{o:?}"
            );
        }
    }

    #[test]
    fn section_comment_changes_are_never_merged_wrongly() {
        // (ours, theirs, check of a clean result; None: must conflict)
        type Check = Option<fn(&str) -> bool>;
        let cases: [(&str, &str, Check); 5] = [
            // Both edit the comment differently.
            (
                "import { a } from \"a\";\n\n// ---- utils\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\n// ---- tools\n\nfunction f() {}\n",
                None,
            ),
            // One deletes it, the other edits it.
            (
                "import { a } from \"a\";\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\n// ---- tools\n\nfunction f() {}\n",
                None,
            ),
            // One edits it, the other inserts right before it.
            (
                "import { a } from \"a\";\n\n// ---- tools\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\nfunction y() {}\n\n// ---- helpers\n\nfunction f() {}\n",
                Some(|m| {
                    m.contains("// ---- tools")
                        && !m.contains("// ---- helpers")
                        && m.find("function y").unwrap_or(usize::MAX) < m.find("// ----").unwrap_or(0)
                }),
            ),
            // Both add the same new section comment at different places:
            // both copies stay.
            (
                "import { a } from \"a\";\n\n// ---- new\n\nfunction x() {}\n\n// ---- helpers\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\n// ---- helpers\n\nfunction f() {}\n\n// ---- new\n\nfunction y() {}\n",
                Some(|m| m.matches("// ---- new").count() == 2),
            ),
            // One moves the comment below `f`, the other adds before it:
            // the move is kept.
            (
                "import { a } from \"a\";\n\nfunction f() {}\n\n// ---- helpers\n",
                "import { a } from \"a\";\n\nfunction y() {}\n\n// ---- helpers\n\nfunction f() {}\n",
                Some(|m| {
                    m.matches("// ---- helpers").count() == 1
                        && m.find("function f").unwrap_or(usize::MAX)
                            < m.find("// ---- helpers").unwrap_or(0)
                }),
            ),
        ];
        for (k, (ours, theirs, check)) in cases.into_iter().enumerate() {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                match (merge("f.ts", BASE, o, t), check) {
                    (MergeOutcome::Clean(m), None) => panic!("case {k}: false clean merge {m:?}"),
                    (MergeOutcome::Clean(m), Some(ok)) => assert!(ok(&m), "case {k}: {m:?}"),
                    (MergeOutcome::Conflict { .. }, _) => {}
                }
            }
        }
    }
}
