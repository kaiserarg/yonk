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
//! caller keeps its line merge. A result is parsed again and must hold
//! exactly the items meant.

use super::object_keys::{literal, merge3, Literal, Shape};
use crate::Language;

/// Merge the list literal in units `base`, `ours` and `theirs` when both
/// sides only appended to it. Returns the merged unit (always clean), or
/// `None` when the units don't qualify or anything is in doubt.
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
