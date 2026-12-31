//! Append-only merge of a top-level list literal (bead yonk-slg.24).
//!
//! `__all__`, exported arrays and plugin lists conflict whenever two
//! branches each append an item at the end. When such a unit's line merge
//! conflicts and both sides kept every base element, in order, and only
//! appended after them, [`merge`] writes base, then ours' new items, then
//! theirs' new items that are not already there.
//!
//! The literal (a TS/JS array, a Python list or tuple, assigned at top
//! level; see [`literal`]) keeps the layout of the side with more items
//! (one item per line or inline). A comment or a spread among the items, a
//! removal, a reorder or an insertion before the end returns `None`, and the
//! caller keeps its line merge. So does a side that appended an item base
//! already has, or one item twice: the copy is meant, and matching items by
//! text would drop it. So do two different objects with the same `name`, one
//! appended by each side: they are two versions of one entry, and a list with
//! both is wrong (bead yonk-b99ap). A result is parsed again and must hold
//! exactly the items meant.
//!
//! With one item per line, a line merge can also be clean and wrong: when one
//! side moves an item and the other removes it or moves it elsewhere, the
//! item comes back or is there twice. [`misplaced`] finds that in a merged
//! unit and [`clashes`] in the line merges git may make; both make the unit
//! a conflict (bead yonk-f9izb). `array_fields` asks the same of the arrays in
//! Java and C# fields.

use super::object_keys::{literal, merge3, Item, ItemName, Literal, Shape};
use crate::line::{self, DiffAlgorithm};
use crate::Language;
use std::collections::{HashMap, HashSet};

/// Merge the list literal in units `base`, `ours` and `theirs` when both
/// sides only appended to it. Returns the merged unit (always clean), or
/// `None` when the units don't qualify, when the sides appended different
/// objects with the same `name`, or when anything is in doubt.
pub(super) fn merge(lang: Language, base: &str, ours: &str, theirs: &str) -> Option<String> {
    let b = literal(lang, base, Shape::List)?;
    let o = literal(lang, ours, Shape::List)?;
    let t = literal(lang, theirs, Shape::List)?;
    let pre = merge3(b.pre, o.pre, t.pre)?;
    let post = merge3(b.post, o.post, t.post)?;
    let n = b.items.len();
    let keeps_base = |side: &Literal| {
        side.items.len() >= n
            && side
                .items
                .iter()
                .zip(&b.items)
                .all(|(s, base)| s.text == base.text)
    };
    if !keeps_base(&o) || !keeps_base(&t) {
        return None;
    }
    // A repeated item can't be told from one already present (yonk-wqnq).
    let base_items: HashSet<&str> = b.items.iter().map(|it| it.text).collect();
    let appends_distinct = |side: &Literal| {
        let mut new = HashSet::new();
        side.items[n..]
            .iter()
            .all(|it| !base_items.contains(it.text) && new.insert(it.text))
    };
    if !appends_distinct(&o) || !appends_distinct(&t) {
        return None;
    }
    // Only new against new: a name repeated within one side, or from base, is
    // that side's own choice.
    let clash = |a: &Item| t.items[n..].iter().any(|b| same_name(a, b));
    if o.items[n..].iter().any(clash) {
        return None;
    }
    // Base, ours' new items, then theirs' new items not already present.
    let mut items: Vec<&str> = o.items.iter().map(|it| it.text).collect();
    for it in &t.items[n..] {
        if !items.contains(&it.text) {
            items.push(it.text);
        }
    }
    // The layout of the side with more items (ours on a tie).
    let ours_frame = o.items.len() >= t.items.len();
    let frame = if ours_frame { &o } else { &t };
    // Leads `frame` gives for the first `own` result items: all of ours'
    // items when it is ours, only base's when it is theirs (ours' new items
    // come first in the result).
    let own = if ours_frame { o.items.len() } else { n };
    let default = match frame.items.len() {
        0 | 1 if frame.head.contains('\n') => frame.head,
        0 | 1 => " ",
        len => frame.items[len - 1].lead,
    };
    let (head, tail) = (frame.head, frame.tail);
    if frame.tuple && items.len() == 1 && !tail.starts_with(',') {
        return None;
    }
    let mut s = String::with_capacity(
        pre.len() + post.len() + items.iter().map(|i| i.len() + 8).sum::<usize>(),
    );
    s.push_str(pre);
    for (i, item) in items.iter().enumerate() {
        if i == 0 {
            s.push_str(head);
        } else {
            s.push(',');
            s.push_str(if i < own {
                frame.items[i].lead
            } else {
                default
            });
        }
        s.push_str(item);
    }
    if !items.is_empty() {
        s.push_str(tail);
    }
    s.push_str(post);
    // Parse it again: it must hold exactly the items meant.
    let again = literal(lang, &s, Shape::List)?;
    let got: Vec<&str> = again.items.iter().map(|it| it.text).collect();
    (got == items && again.pre == pre && again.post == post).then_some(s)
}

/// Whether two items differ but have, or may have, the same `name`.
fn same_name(a: &Item, b: &Item) -> bool {
    let (Some(x), Some(y)) = (&a.name, &b.name) else {
        return false;
    };
    a.text != b.text && (x == y || [x, y].contains(&&ItemName::Unsure))
}

/// Whether `merged`, a clean merge of the list literal in units `[base,
/// ours, theirs]`, lost, revived or doubled a base item, or is no plain list
/// any more. `false` when a version isn't a plain list (see [`literal`]).
pub(super) fn misplaced(lang: Language, versions: [&str; 3], merged: &str) -> bool {
    expected(lang, versions).is_some_and(|want| breaks(lang, &want, merged))
}

/// Whether a line merge of the list literal in units `base`, `ours` and
/// `theirs` is clean but [`misplaced`], with either diff git may use.
pub(super) fn clashes(lang: Language, base: &str, ours: &str, theirs: &str) -> bool {
    let Some(want) = expected(lang, [base, ours, theirs]) else {
        return false;
    };
    [DiffAlgorithm::Myers, DiffAlgorithm::Histogram]
        .into_iter()
        .any(|diff_algorithm| {
            let opts = line::MergeOptions {
                diff_algorithm,
                ..Default::default()
            };
            let m = super::line_merge(base, ours, theirs, &opts);
            m.is_clean() && breaks(lang, &want, &m.text)
        })
}

/// [`wanted`] for the list literal in three units. `None` when a version isn't
/// a plain list.
fn expected(lang: Language, [base, ours, theirs]: [&str; 3]) -> Option<Counts> {
    let base = counts(lang, base)?;
    let (ours, theirs) = (counts(lang, ours)?, counts(lang, theirs)?);
    Some(wanted([&base, &ours, &theirs]))
}

/// How often a list holds each item, whose text is without whitespace.
pub(super) type Counts = HashMap<String, usize>;

/// How often a right merge holds each base item: once if both sides kept it,
/// else never. Only items that are once in base and at most once in each side
/// are judged; copies can't be told apart.
pub(super) fn wanted([base, ours, theirs]: [&Counts; 3]) -> Counts {
    let in_side = |side: &Counts, item: &String| side.get(item).copied().unwrap_or(0);
    base.iter()
        .filter(|&(_, &n)| n == 1)
        .map(|(item, _)| (item, in_side(ours, item), in_side(theirs, item)))
        .filter(|&(_, o, t)| o <= 1 && t <= 1)
        .map(|(item, o, t)| (item.clone(), o.min(t)))
        .collect()
}

/// Whether a list with the items `got` lost, revived or doubled one of `want`
/// (see [`wanted`]).
pub(super) fn differs(want: &Counts, got: &Counts) -> bool {
    want.iter()
        .any(|(item, n)| got.get(item).copied().unwrap_or(0) != *n)
}

/// The key of an item in [`Counts`].
pub(super) fn item_key(text: &str) -> String {
    text.split_ascii_whitespace().collect()
}

/// Whether the list in `merged` differs from `want` (see [`expected`]).
fn breaks(lang: Language, want: &Counts, merged: &str) -> bool {
    counts(lang, merged).map_or(true, |got| differs(want, &got))
}

/// How often each item is in the list literal in `unit`. Items are compared
/// without whitespace, so one that was only re-spaced is still the same.
fn counts(lang: Language, unit: &str) -> Option<Counts> {
    let mut out = Counts::new();
    for item in literal(lang, unit, Shape::List)?.items {
        *out.entry(item_key(item.text)).or_default() += 1;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::{merge, misplaced};
    use crate::{merge_files, Language, MergeOptions, MergeOutcome};
    use std::path::Path;

    fn both(
        render: impl Fn(&str) -> String,
        lang: Language,
        lists: [&str; 3],
    ) -> [Option<String>; 2] {
        let [b, o, t] = lists.map(render);
        [merge(lang, &b, &o, &t), merge(lang, &b, &t, &o)]
    }

    /// Found by `tests/property_list_append.rs`: theirs' second `1` was
    /// dropped from a clean merge.
    #[test]
    fn a_repeated_item_is_not_dropped() {
        let ts = |l: &str| format!("export const X = [{l}];\n");
        let py = |l: &str| format!("X = [{l}]\n");
        for lists in [["1", "1, 2", "1, 1"], ["1", "1, 2", "1, 3, 3"]] {
            assert_eq!(both(ts, Language::TypeScript, lists), [None, None]);
            assert_eq!(both(py, Language::Python, lists), [None, None]);
        }
        // The same new item on both sides is still one item.
        let lists = ["1", "1, 2", "1, 2, 3"];
        let want = |s: String| [Some(s.clone()), Some(s)];
        assert_eq!(both(ts, Language::TypeScript, lists), want(ts("1, 2, 3")));
        assert_eq!(both(py, Language::Python, lists), want(py("1, 2, 3")));
    }

    #[test]
    fn different_objects_with_one_name_are_refused() {
        let ts = |l: &str| format!("export const X = [{l}];\n");
        let py = |l: &str| format!("X = [{l}]\n");
        let (a, b) = (r#"{"name": "x", "v": 1}"#, r#"{"name": "x", "v": 2}"#);
        let (o, t) = (format!("1, {a}"), format!("1, {b}"));
        let clash = ["1", o.as_str(), t.as_str()];
        assert_eq!(both(ts, Language::TypeScript, clash), [None, None]);
        assert_eq!(both(py, Language::Python, clash), [None, None]);
        // The same object on both sides is one item.
        let same = ["1", o.as_str(), o.as_str()];
        let want = |s: String| [Some(s.clone()), Some(s)];
        assert_eq!(both(ts, Language::TypeScript, same), want(ts(&o)));
        assert_eq!(both(py, Language::Python, same), want(py(&o)));
    }

    const LANGS: [(Language, &str); 2] =
        [(Language::TypeScript, "x.ts"), (Language::Python, "x.py")];

    /// The list alone, one item (split at spaces) a line.
    fn unit(lang: Language, items: &str) -> String {
        let rows: String = items
            .split(' ')
            .map(|item| format!("    {item},\n"))
            .collect();
        match lang {
            Language::Python => format!("X = [\n{rows}]\n"),
            _ => format!("export const X = [\n{rows}];\n"),
        }
    }

    fn file(lang: Language, items: &str) -> String {
        let after = match lang {
            Language::Python => "\n\ndef after():\n    return 1\n",
            _ => "\nexport function after() {\n  return 1;\n}\n",
        };
        unit(lang, items) + after
    }

    /// Merge whole files with one item a line, in both side orders.
    fn merge_both(lang: Language, path: &str, lists: [&str; 3]) -> [MergeOutcome; 2] {
        let [b, o, t] = lists.map(|l| file(lang, l));
        [(&o, &t), (&t, &o)].map(|(o, t)| {
            merge_files(Path::new(path), &b, o, t, &MergeOptions::default()).expect("merges")
        })
    }

    #[test]
    fn a_moved_item_the_other_side_removed_or_moved_conflicts() {
        for (lang, path) in LANGS {
            for lists in [["a b", "b", "b a"], ["a b c", "b a c", "b c a"]] {
                for m in merge_both(lang, path, lists) {
                    assert!(m.conflicts() > 0, "{path} {lists:?}:\n{}", m.text());
                }
            }
        }
    }

    #[test]
    fn moves_that_agree_or_are_far_from_an_edit_stay_clean() {
        for (lang, path) in LANGS {
            for (lists, want) in [
                (["a b c", "b a c", "b a c"], "b a c"),
                (["a b c d e", "b a c d e", "a b c d e2"], "b a c d e2"),
                // Both made the move, and the units still differ.
                (["a b c d e", "b a c d e", "b a c d e2"], "b a c d e2"),
            ] {
                for m in merge_both(lang, path, lists) {
                    assert_eq!(m.conflicts(), 0, "{path} {lists:?}:\n{}", m.text());
                    assert_eq!(m.text(), file(lang, want), "{path} {lists:?}");
                }
            }
        }
    }

    #[test]
    fn misplaced_judges_the_merged_list() {
        for (lang, _) in LANGS {
            let spread = if lang == Language::Python {
                "*s"
            } else {
                "...s"
            };
            let spread = format!("a b {spread}");
            for (versions, merged, want) in [
                // A removed item is back, an item is doubled, one is lost.
                (["a b", "b", "b a"], "b a", true),
                (["a b c", "b a c", "b c a"], "b a c a", true),
                (["a b c", "b a c", "a b c d"], "b c d", true),
                (["a b c", "b a c", "a b"], "b a", false),
                // Copies in base or a side are not judged.
                (["a a b", "a b", "a a b c"], "a a b c", false),
                (["a b", "a b a", "b a"], "b a a", false),
                // Only re-spaced.
                (
                    ["f(1,2) b", "f(1,\t2) b", "f(1,2) b c"],
                    "f(1,\t2) b c",
                    false,
                ),
                // A spread is not a plain list.
                ([spread.as_str(), "b", "b a"], "b a", false),
            ] {
                let units = versions.map(|v| unit(lang, v));
                let got = misplaced(
                    lang,
                    units.each_ref().map(String::as_str),
                    &unit(lang, merged),
                );
                assert_eq!(got, want, "{lang:?} {versions:?} -> {merged}");
            }

            let [b, o, t] = ["a b", "b", "b a"].map(|v| unit(lang, v));
            assert!(misplaced(lang, [&b, &o, &t], "x = 1\n"), "not a list");
            let note = if lang == Language::Python {
                "# n"
            } else {
                "// n"
            };
            let noted = b.replace("    b", &format!("    {note}\n    b"));
            assert!(!misplaced(lang, [&noted, &o, &t], &t), "a comment");
            let [b, o, t] = ["{\"a\": 1, \"b\": 2}", "{\"b\": 2}", "{\"b\": 2, \"a\": 1}"].map(
                |v| match lang {
                    Language::Python => format!("X = {v}\n"),
                    _ => format!("export const X = {v};\n"),
                },
            );
            assert!(!misplaced(lang, [&b, &o, &t], &t), "an object");
        }
    }
}
