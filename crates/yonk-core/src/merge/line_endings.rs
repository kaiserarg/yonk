//! A file whose line endings one side converted (LF to CRLF or back), where
//! the other side edited it. Asked about the whole file, before it is split.
//!
//! Every line differs on the converted side, so nothing lines up. The three
//! versions are merged again with LF endings, entity by entity with all of
//! its checks, and the result is written in the converted side's ending.
//! Always LF, whichever way the file was converted: both directions then
//! decide alike.
//!
//! Declined, so the conflict stays:
//! - both sides converted, or neither did;
//! - a version, the editing side's included, mixes endings, has a `\r` that
//!   ends no line, or has no line ending: what its lines should end in is
//!   then a guess, and a lone `\r` may be data;
//! - the LF merge conflicts, finds a break, or fell back to a line merge.

use super::{entity_merge, refuse_misplaced, whole_file_rules, Sources};
use super::{line, MergeOptions, MergeOutcome, MergeStrategy};
use crate::Language;
use std::borrow::Cow;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Eol {
    Lf,
    Crlf,
}

/// The one ending every line of `text` has. `None` when they are mixed, when
/// a `\r` ends no line, or when there is no line ending.
fn eol(text: &str) -> Option<Eol> {
    let mut found = None;
    let mut after_cr = false;
    for byte in text.bytes() {
        let ending = match (after_cr, byte) {
            (true, b'\n') => Some(Eol::Crlf),
            (true, _) => return None,
            (false, b'\n') => Some(Eol::Lf),
            (false, _) => None,
        };
        after_cr = byte == b'\r';
        if ending.is_some() {
            if found.is_some() && found != ending {
                return None;
            }
            found = ending;
        }
    }
    found.filter(|_| !after_cr)
}

pub(super) fn merge(texts: [&str; 3], opts: &line::MergeOptions, lang: Language) -> Option<String> {
    let [base, ours, theirs] = texts;
    let (b, o, t) = (eol(base)?, eol(ours)?, eol(theirs)?);
    // The LF merge below asks this rule again and stops here.
    let to = match (o == b, t == b) {
        (true, false) => t,
        (false, true) => o,
        _ => return None,
    };
    let lf = |text, eol| match eol {
        Eol::Lf => Cow::Borrowed(text),
        Eol::Crlf => Cow::Owned(str::replace(text, "\r\n", "\n")),
    };
    let (base, ours, theirs) = (lf(base, b), lf(ours, o), lf(theirs, t));
    let merged = merge_lf([&base, &ours, &theirs], opts, lang)?;
    Some(match to {
        Eol::Lf => merged,
        Eol::Crlf => merged.replace('\n', "\r\n"),
    })
}

/// The entity merge of three LF versions, when it is clean beyond doubt.
fn merge_lf(texts: [&str; 3], opts: &line::MergeOptions, lang: Language) -> Option<String> {
    let [base, ours, theirs] = texts;
    if ours == theirs || theirs == base {
        return Some(ours.to_owned());
    }
    if ours == base {
        return Some(theirs.to_owned());
    }
    let [b, o, t] = crate::parse::parse_for_merge_many(lang, texts);
    let ((pb, gb), (po, go), (pt, gt)) = (b.ok()?, o.ok()?, t.ok()?);
    let parses = [&pb, &po, &pt];
    let src = Sources { base, ours, theirs };
    if !crate::parse::DottedWhole::active() && super::dotted_must_stay_whole(parses, src) {
        return None;
    }
    let file_opts = MergeOptions {
        // The versions as they are on disk passed the size check already.
        max_file_bytes: usize::MAX,
        line: *opts,
    };
    let grouped = Some([gb, go, gt]);
    let calls = Default::default();
    let r = entity_merge(lang, src, parses, grouped, calls, &file_opts, None).ok()?;
    let r = whole_file_rules(lang, src, parses, opts, r, None);
    let r = refuse_misplaced(lang, src, opts, r, None);
    let sure = r.breaks == 0
        && !r.refused_clean
        && matches!(
            r.strategy,
            MergeStrategy::Entity | MergeStrategy::GitIdentical
        );
    match r.outcome {
        MergeOutcome::Clean(text) if sure => Some(text),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_has_one_ending_or_none() {
        for (text, want) in [
            ("a\nb\n", Some(Eol::Lf)),
            ("a\nb", Some(Eol::Lf)),
            ("a\r\n\r\nb\r\n", Some(Eol::Crlf)),
            ("a\r\nb", Some(Eol::Crlf)),
            ("", None),
            ("a", None),
            ("a\r\nb\n", None),
            ("a\nb\r\n", None),
            ("a\rb\n", None),
            ("a\r\r\n", None),
            ("a\nb\r", None),
            ("a\r\nb\r", None),
        ] {
            assert!(eol(text) == want, "{text:?}");
        }
    }
}
