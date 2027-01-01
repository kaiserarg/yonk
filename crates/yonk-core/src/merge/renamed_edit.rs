//! An edit to a definition that the other side renamed and edited so much that
//! the matcher reads it as one deleted and another added (etcd b0112086:
//! a function renamed, and each of its log lines wrapped in an `if`).
//!
//! [`super::entity_caught`] refuses git's clean result there, as git may have
//! put the edit in a look-alike. [`landed`] says when it didn't: the new
//! definition holds nearly all of the old one's lines under the same header,
//! nothing else in base looks like the old one, and git's text has exactly the
//! three-way merge of the definition under its new name. In doubt it says no,
//! which keeps the conflict.

use super::{code_line, line, line_merge, mentions, moved, replace_word, slid_insert};
use crate::matching::MatchOptions;
use crate::{EntityKind, Language};

/// One definition: its own code in base, as the side that renamed it has it,
/// and as the other side edited it, each from its header on.
pub(super) struct Renamed<'a> {
    pub kind: EntityKind,
    pub base: &'a str,
    pub copy: &'a str,
    pub edited: &'a str,
    /// Its names in base and in `copy`.
    pub names: [&'a str; 2],
}

/// A definition of fewer code lines after its header is too short to tell
/// from another one.
const MIN_LINES: usize = 5;

/// `text` split after its first line that names `name` and is no comment or
/// decorator: the doc comment above a definition may name it too.
fn signature<'a>(text: &'a str, name: &str) -> Option<(&'a str, &'a str)> {
    let mut rest = text;
    while let Some((line, after)) = rest.split_once('\n') {
        if mentions(line, name) && !line.trim_start().starts_with(['/', '*', '#', '@']) {
            return Some((line, after));
        }
        rest = after;
    }
    None
}

/// Whether `merged`, git's clean text, holds the other side's edit to the
/// definition `d` in its renamed copy. `others` is the code of base's other
/// definitions, and `units` what the renaming side added or changed besides the
/// copy: base's text (`""` for a new unit) and that side's. When it also moved
/// a line that the edit touches there, the edit belongs in both places.
pub(super) fn landed<'a>(
    lang: Language,
    d: &Renamed,
    mut others: impl Iterator<Item = &'a str>,
    units: &[(&str, &str)],
    opts: &line::MergeOptions,
    merged: &str,
) -> bool {
    // A language pack that asks for more likeness than the default says that
    // an edited copy there may be another definition (at 1.0 only an untouched
    // body is a rename). The matcher has applied its threshold and found no
    // rename, and the floor below measures something else (lines kept, not
    // lines added), so raising it to the pack's number wouldn't keep that
    // promise. Only packs at the default or under it get this second look.
    if MatchOptions::for_language(lang).rename_threshold > MatchOptions::default().rename_threshold
    {
        return false;
    }
    let (Some((header, body)), Some((new_header, new_body)), Some((edited_header, edited))) = (
        signature(d.base, d.names[0]),
        signature(d.copy, d.names[1]),
        signature(d.edited, d.names[0]),
    ) else {
        return false;
    };
    // A header that says something else, on either side, is no mere rename.
    // An edit of the comments above only isn't looked for.
    if edited == body
        || edited_header.trim_end() != header.trim_end()
        || replace_word(header, d.names[0]).trim() != replace_word(new_header, d.names[1]).trim()
    {
        return false;
    }
    let lines: Vec<&str> = body.lines().filter_map(code_line).collect();
    let count = |text: &str, l: &str| text.lines().filter(|t| t.trim() == l).count();
    let share = |text: &str| {
        let held = lines.iter().filter(|l| count(text, l) >= count(body, l));
        held.count() as f64 / lines.len() as f64
    };
    if lines.len() < MIN_LINES || share(new_body) < 0.8 || others.any(|o| share(o) >= 0.5) {
        return false;
    }
    let texts = [body, new_body, edited];
    let m = line_merge(body, new_body, edited, opts);
    if !m.is_clean() || slid_insert::clashes(lang, d.kind, texts, opts) {
        return false;
    }
    if moved::copy_left_alone(body, new_body, edited, false, units, opts.diff_algorithm) {
        return false;
    }
    let whole = format!("{new_header}\n{}", m.text);
    let whole = whole.trim_end();
    let mut found = merged.match_indices(whole);
    let (Some((at, _)), None) = (found.next(), found.next()) else {
        return false;
    };
    // Python has no closer: what follows may not belong to it.
    let indent = |l: &str| l.len() - l.trim_start().len();
    let start = merged[..at].rfind('\n').map_or(0, |n| n + 1);
    let after = &merged[at + whole.len()..];
    let Some((rest, after)) = after.split_once('\n') else {
        return after.trim().is_empty();
    };
    rest.trim().is_empty()
        && after
            .lines()
            .find(|l| !l.trim().is_empty())
            .map_or(true, |l| indent(l) <= indent(&merged[start..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(lines: &[&str]) -> String {
        lines.iter().map(|l| format!("\t{l}\n")).collect()
    }

    #[test]
    fn lands_only_in_a_plain_rename() {
        let core = ["a()", "b()", "c()", "d()", "e()", "g()"];
        let def = |head: &str, lines: &[&str]| format!("func {head} {{\n{}}}\n", body(lines));
        let base = def("f(x int)", &core);
        let copied = ["a()", "if x {", "b()", "}", "c()", "d()", "e()", "g()"];
        let edit = ["a()", "b()", "c()", "d()", "n()", "g()"];
        let both = ["a()", "if x {", "b()", "}", "c()", "d()", "n()", "g()"];
        let want = def("h(x int)", &both);
        let check = |copy: &str, edited: &str, others: &[&str], units: &[(&str, &str)], m: &str| {
            let d = Renamed {
                kind: EntityKind::Function,
                base: &base,
                copy,
                edited,
                names: ["f", "h"],
            };
            let opts = line::MergeOptions::default();
            landed(Language::Go, &d, others.iter().copied(), units, &opts, m)
        };
        let (copy, edited) = (def("h(x int)", &copied), def("f(x int)", &edit));
        assert!(check(
            &copy,
            &edited,
            &["func k() {\n\ta()\n}\n"],
            &[],
            &want
        ));
        // Base has a look-alike.
        let twin = def("k(x int)", &["a()", "b()", "c()", "z()"]);
        assert!(!check(&copy, &edited, &[&twin], &[], &want));
        // Git dropped the edit, put it elsewhere too, or changed more.
        assert!(!check(&copy, &edited, &[], &[], &copy));
        assert!(!check(&copy, &edited, &[], &[], &want.repeat(2)));
        assert!(!check(
            &copy,
            &edited,
            &[],
            &[],
            &want.replace("b()", "z()")
        ));
        // The header changed, on either side, also below a comment.
        let noted = |text: &str, name: &str| format!("// {name} does it.\n{text}");
        let lost = want.replace("h(x int)", "h()");
        let (old, new) = (noted(&base, "f"), noted(&edited, "f"));
        for (copy, merged, ok) in [(&copy, &want, true), (&def("h()", &copied), &lost, false)] {
            let d = Renamed {
                kind: EntityKind::Function,
                base: &old,
                copy: &noted(copy, "h"),
                edited: &new,
                names: ["f", "h"],
            };
            let opts = line::MergeOptions::default();
            let merged = noted(merged, "h");
            let none = std::iter::empty();
            assert_eq!(
                landed(Language::Go, &d, none, &[], &opts, &merged),
                ok,
                "{copy}"
            );
        }
        assert!(!check(
            &def("h(x, y int)", &copied),
            &edited,
            &[],
            &[],
            &want
        ));
        assert!(!check(&copy, &def("f(y int)", &edit), &[], &[], &want));
        // The edited line also went to another function.
        let less = def("h(x int)", &["a()", "b()", "d()", "e()", "g()"]);
        let units = [("", "func k() {\n\tc()\n\te()\n}\n")];
        let merged = def("h(x int)", &["a()", "b()", "d()", "n()", "g()"]);
        assert!(check(&less, &edited, &[], &[], &merged));
        assert!(!check(&less, &edited, &[], &units, &merged));
        // Too little of it is left.
        let few = def("h(x int)", &["a()", "d()", "e()", "g()"]);
        let merged = def("h(x int)", &["a()", "d()", "n()", "g()"]);
        assert!(!check(&few, &edited, &[], &[], &merged));
    }

    #[test]
    fn a_pack_with_a_stricter_threshold_gets_no_edited_rename() {
        let base = "def f(x):\n    a()\n    b()\n    c()\n    d()\n    e()\n";
        // Every line of `f` is still there, so the floor alone lets it in.
        let copy = base.replace("f(x)", "h(x)").replace("b()", "b()\n    z()");
        let edited = base.replace("e()", "n()");
        let want = copy.replace("e()", "n()");
        let d = Renamed {
            kind: EntityKind::Function,
            base,
            copy: &copy,
            edited: &edited,
            names: ["f", "h"],
        };
        let toy = Language::from_name("toy").expect("registered in test builds");
        for (lang, ok) in [(Language::Python, true), (toy, false)] {
            let opts = line::MergeOptions::default();
            let got = landed(lang, &d, std::iter::empty(), &[], &opts, &want);
            assert_eq!(got, ok, "{lang}");
        }
    }

    #[test]
    fn code_under_a_python_body_is_not_the_edit() {
        let body = "    a()\n    b()\n    c()\n    d()\n    e()\n";
        let edited = format!("def f():\n{}", body.replace("a()", "n()"));
        let (base, copy) = (format!("def f():\n{body}"), format!("def h():\n{body}"));
        let d = Renamed {
            kind: EntityKind::Function,
            base: &base,
            copy: &copy,
            edited: &edited,
            names: ["f", "h"],
        };
        let want = copy.replace("a()", "n()");
        for (after, ok) in [("", true), ("\nx = 1\n", true), ("    z()\n", false)] {
            let merged = format!("{want}{after}");
            let opts = line::MergeOptions::default();
            let got = landed(
                Language::Python,
                &d,
                std::iter::empty(),
                &[],
                &opts,
                &merged,
            );
            assert_eq!(got, ok, "{after:?}");
        }
    }
}
