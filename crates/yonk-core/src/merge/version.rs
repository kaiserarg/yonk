//! A module's own version constant bumped differently on both sides (bead
//! yonk-slg.64): `__version__ = "3.0.0.dev"` on `main` against
//! `__version__ = "2.3.3"` from a release branch merged back into it.
//!
//! The 20-repo `yonk bench --why` run left these as `same_entity_both_sides`
//! conflicts (flask `153433f`, `73739a2`, `97c8301`, `ed5b240`, all
//! `src/flask/__init__.py`), and every human merge kept the higher version,
//! the same rule the structured drivers apply to a manifest's own version and
//! its dependencies ([`crate::structured::bump`]). Here it is applied, through
//! the same [`pick_higher`] and the same [`BumpPolicy`](crate::structured::bump::BumpPolicy)
//! (`merge.yonk.bumps = conflict` turns it off), to one line of code.
//!
//! The rule is deliberately narrow; anything else returns `None` and the
//! caller keeps the line merge's conflict:
//!
//! - the unit is a top-level constant or keyed statement, and its three
//!   versions have the same number of lines and differ in exactly one line,
//!   the same line in each (a side that also edited a comment or another
//!   line keeps the conflict);
//! - that line is, in all three versions, `<target> = "<value>"` (or
//!   `'<value>'`, or Go's `:=`), with the text before the value and after it
//!   byte for byte the same in all three: only the string's contents differ;
//! - the target (the last word before `=`, or before a `: type` annotation)
//!   is a version name: its last dotted segment is `version`, ignoring case
//!   and underscores (`__version__`, `VERSION`, `Version`,
//!   `exports.version`), never `api_version` or `min_version`;
//! - the value has no escape or quote, and all three values parse as
//!   versions of the file's language ([`Scheme::Pep440`] for Python,
//!   [`Scheme::Semver`] for TS/JS, [`Scheme::Tag`] for Go), both sides
//!   strictly above base and different from each other ([`pick_higher`]): a
//!   downgrade on either side, or two spellings of one version, needs a
//!   person;
//! - the merge is a release branch merged forward: the lower side stays on
//!   base's release line (the same major and minor: a patch release, or a
//!   pre-release finalized, `2.2.3.dev` to `2.2.3`), and the higher side is
//!   on a newer line. Two sides that both opened a new line (`1.0.0` to
//!   `1.1.0` against `2.0.0`), or both cut a patch on base's line, are two
//!   competing release decisions, not a merge-forward, and keep the conflict.
//!
//! The kept side's line is written as is, and the bump is recorded
//! (`record`) so `yonk merge` reports it like a manifest's.

use super::{line_picks, MergeOutcome};
use crate::structured::bump::{self, pick_higher, ResolvedBump, Scheme, Side};
use crate::{EntityKind, Language};

/// The merged unit text, when the only difference between the three versions
/// of the unit is its version string and [`pick_higher`] names a side.
pub(super) fn merge(texts: [&str; 3], kind: EntityKind, lang: Language) -> Option<String> {
    let taken = pick(texts, kind, lang)?;
    bump::record(taken.key, taken.ours, taken.theirs, taken.side);
    Some(taken.text.to_owned())
}

/// The unit text [`merge`] takes, without recording the bump.
pub(super) fn taken(texts: [&str; 3], kind: EntityKind, lang: Language) -> Option<&str> {
    pick(texts, kind, lang).map(|taken| taken.text)
}

/// The bumps of `found` that the merged file holds. One that is left in a
/// conflict block was not taken: a later check refused the merge that took
/// it, and the line merge of the file or of the unit stands instead. The same
/// bump, found again by a second pass over the file, counts once.
pub(super) fn standing(
    found: Vec<ResolvedBump>,
    outcome: &MergeOutcome,
    marker_size: usize,
) -> Vec<ResolvedBump> {
    let mut out: Vec<ResolvedBump> = Vec::new();
    for bump in found {
        let open = match outcome {
            MergeOutcome::Conflict { merged, .. } => in_conflict(&bump, merged, marker_size),
            MergeOutcome::Clean(_) => false,
        };
        if !open && !out.contains(&bump) {
            out.push(bump);
        }
    }
    out
}

/// Whether the value `bump` refused is in only one side of `merged`'s conflict
/// blocks, or anywhere in it where its markers can't be read.
fn in_conflict(bump: &ResolvedBump, merged: &str, marker_size: usize) -> bool {
    let refused = match bump.taken {
        Side::Ours => &bump.theirs,
        Side::Theirs => &bump.ours,
    };
    let holds = |text: &str| {
        text.lines()
            .filter_map(split)
            .any(|l| l.value == refused && target(l.head) == Some(bump.key.as_str()))
    };
    match line_picks(merged, marker_size) {
        Some([ours, theirs]) => holds(&ours) != holds(&theirs),
        None => holds(merged),
    }
}

/// A bump [`pick`] settled: the name of the version, both values, and the
/// side whose unit text is taken.
struct Taken<'a> {
    key: &'a str,
    ours: &'a str,
    theirs: &'a str,
    side: Side,
    text: &'a str,
}

fn pick<'a>(texts: [&'a str; 3], kind: EntityKind, lang: Language) -> Option<Taken<'a>> {
    if !matches!(kind, EntityKind::Constant | EntityKind::Statement) {
        return None;
    }
    let scheme = if lang == Language::Python {
        Scheme::Pep440
    } else if lang == Language::Go {
        Scheme::Tag
    } else if lang == Language::TypeScript || lang == Language::Tsx || lang == Language::JavaScript
    {
        Scheme::Semver
    } else {
        return None;
    };
    let [b, o, t] = texts.map(|s| s.split_inclusive('\n').collect::<Vec<_>>());
    if b.len() != o.len() || b.len() != t.len() {
        return None;
    }
    // Exactly one line differs, the same one on every side.
    let mut at = None;
    for i in 0..b.len() {
        if b[i] != o[i] || b[i] != t[i] {
            if at.is_some() {
                return None;
            }
            at = Some(i);
        }
    }
    let i = at?;
    let (bl, ol, tl) = (split(b[i])?, split(o[i])?, split(t[i])?);
    if bl.head != ol.head || bl.head != tl.head || bl.tail != ol.tail || bl.tail != tl.tail {
        return None;
    }
    if !is_version_target(bl.head) {
        return None;
    }
    let side = pick_higher(bl.value, ol.value, tl.value, scheme)?;
    let (lower, higher) = match side {
        Side::Ours => (tl.value, ol.value),
        Side::Theirs => (ol.value, tl.value),
    };
    let base_line = release_line(bl.value)?;
    if release_line(lower)? != base_line || release_line(higher)? <= base_line {
        return None;
    }
    Some(Taken {
        key: target(bl.head)?,
        ours: ol.value,
        theirs: tl.value,
        side,
        text: match side {
            Side::Ours => texts[1],
            Side::Theirs => texts[2],
        },
    })
}

/// One line taken apart around its string value: `head` runs up to and
/// including the opening quote, `tail` from the closing quote on.
struct Line<'a> {
    head: &'a str,
    value: &'a str,
    tail: &'a str,
}

/// `<target> = "<value>"<tail>`: the first `=` (not `==`, `!=`, `<=`, `>=`
/// or `=>`), then optional blanks, then one quoted string with no backslash
/// or quote inside. `None` for anything else.
fn split(line: &str) -> Option<Line<'_>> {
    let eq = line.find('=')?;
    let rest = &line[eq + 1..];
    if rest.starts_with(['=', '>']) || line[..eq].ends_with(['!', '<', '>', '=']) {
        return None;
    }
    let open = eq + 1 + (rest.len() - rest.trim_start_matches([' ', '\t']).len());
    let quote = line[open..].chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let start = open + 1;
    let len = line[start..].find([quote, '\\', '\n', '\r'])?;
    let end = start + len;
    if !line[end..].starts_with(quote) || len == 0 {
        return None;
    }
    Some(Line {
        head: &line[..start],
        value: &line[start..end],
        tail: &line[end..],
    })
}

/// A version's release line, its major and minor numbers (a missing minor
/// is 0): `2.3.3.dev` and `v2.3.0` give `(2, 3)`. Only for a value that
/// [`pick_higher`] already parsed; `None` (keep the conflict) for anything
/// this plain reading cannot place, such as a PEP 440 epoch (`1!2.0`).
fn release_line(v: &str) -> Option<(u64, u64)> {
    if v.contains('!') {
        return None;
    }
    let v = v.strip_prefix(['v', 'V']).unwrap_or(v);
    let end = v
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(v.len());
    let mut parts = v[..end].split('.').filter(|p| !p.is_empty());
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().map_or(Some(0), |p| p.parse().ok())?;
    Some((major, minor))
}

/// The assigned name in a line's head (`export const VERSION: string = "`
/// gives `VERSION`, `exports.version = '` gives `exports.version`).
fn target(head: &str) -> Option<&str> {
    let lhs = head.rsplit_once('=')?.0;
    // Go's `:=`.
    let lhs = lhs.strip_suffix(':').unwrap_or(lhs);
    // A type annotation (`name: str`, `NAME: string`).
    let lhs = lhs.split_once(':').map_or(lhs, |(l, _)| l);
    let word = lhs.split_whitespace().next_back()?;
    let dotted = word.split('.').all(|p| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
    });
    dotted.then_some(word)
}

/// Whether the head assigns a version name: the target's last dotted segment
/// is `version`, ignoring case and underscores.
fn is_version_target(head: &str) -> bool {
    target(head).is_some_and(|t| {
        let last = t.rsplit('.').next().unwrap_or(t);
        let bare: String = last.chars().filter(|&c| c != '_').collect();
        bare.eq_ignore_ascii_case("version")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structured::{bump::BumpPolicy, with_bump_policy};

    const C: EntityKind = EntityKind::Constant;

    fn run(b: &str, o: &str, t: &str, kind: EntityKind, lang: Language) -> Option<String> {
        merge([b, o, t], kind, lang)
    }

    /// Each row: base, ours, theirs, language, the side kept (or `None`: the
    /// caller keeps its conflict).
    #[test]
    fn table() {
        const PY: Language = Language::Python;
        const JS: Language = Language::JavaScript;
        const TS: Language = Language::TypeScript;
        const GO: Language = Language::Go;
        let rows: &[(&str, &str, &str, Language, Option<Side>)] = &[
            // Flask: main's dev version against a release branch's release.
            (
                "__version__ = \"2.3.3.dev\"\n",
                "__version__ = \"3.0.0.dev\"\n",
                "__version__ = \"2.3.3\"\n",
                PY,
                Some(Side::Ours),
            ),
            (
                "__version__ = \"2.2.3\"\n",
                "__version__ = \"2.3.0.dev\"\n",
                "__version__ = \"2.2.4\"\n",
                PY,
                Some(Side::Ours),
            ),
            (
                "__version__ = '1.0'\n",
                "__version__ = '1.0.1'\n",
                "__version__ = '2.0'\n",
                PY,
                Some(Side::Theirs),
            ),
            (
                "__version__: str = \"1.0\"\n",
                "__version__: str = \"1.0.1\"\n",
                "__version__: str = \"1.1\"\n",
                PY,
                Some(Side::Theirs),
            ),
            (
                "VERSION = \"1.0\"  # bumped by release\n",
                "VERSION = \"1.2\"  # bumped by release\n",
                "VERSION = \"1.0.1\"  # bumped by release\n",
                PY,
                Some(Side::Ours),
            ),
            (
                "exports.version = '2.4.2';\n",
                "exports.version = '2.5.0';\n",
                "exports.version = '2.4.3';\n",
                JS,
                Some(Side::Ours),
            ),
            (
                "export const VERSION: string = \"1.0.0\";\n",
                "export const VERSION: string = \"1.0.1\";\n",
                "export const VERSION: string = \"1.1.0\";\n",
                TS,
                Some(Side::Theirs),
            ),
            (
                "const Version = \"v3.14.0\"\n",
                "const Version = \"v3.15.0\"\n",
                "const Version = \"v3.14.1\"\n",
                GO,
                Some(Side::Ours),
            ),
            (
                "\tversion := \"1.2\"\n",
                "\tversion := \"1.4\"\n",
                "\tversion := \"1.2.1\"\n",
                GO,
                Some(Side::Ours),
            ),
            // Not a merge-forward: both sides opened a new release line
            // (merge::tests::keyed_top_level_statements_still_conflict_when_they_should),
            // or both cut a patch on base's line. Two release decisions.
            (
                "exports.version = '1.0.0';\n",
                "exports.version = '1.1.0';\n",
                "exports.version = '2.0.0';\n",
                JS,
                None,
            ),
            (
                "__version__ = '1.0'\n",
                "__version__ = '1.1'\n",
                "__version__ = '2.0'\n",
                PY,
                None,
            ),
            (
                "__version__ = \"2.3.3.dev\"\n",
                "__version__ = \"3.0.0.dev\"\n",
                "__version__ = \"2.4.0\"\n",
                PY,
                None,
            ),
            (
                "const Version = \"v3.14.0\"\n",
                "const Version = \"v3.14.2\"\n",
                "const Version = \"v3.14.1\"\n",
                GO,
                None,
            ),
            // A PEP 440 epoch: not placed on a line, kept as a conflict.
            (
                "__version__ = \"1!1.0\"\n",
                "__version__ = \"1!1.0.1\"\n",
                "__version__ = \"1!2.0\"\n",
                PY,
                None,
            ),
            // A downgrade on one side: a person decides.
            (
                "__version__ = \"2.0\"\n",
                "__version__ = \"1.9\"\n",
                "__version__ = \"2.1\"\n",
                PY,
                None,
            ),
            // Two spellings of one version.
            (
                "__version__ = \"1.0\"\n",
                "__version__ = \"1.1\"\n",
                "__version__ = \"1.1.0\"\n",
                PY,
                None,
            ),
            // Not a version name.
            (
                "API_VERSION = \"1.0\"\n",
                "API_VERSION = \"1.1\"\n",
                "API_VERSION = \"1.2\"\n",
                PY,
                None,
            ),
            (
                "min_version = \"1.0\"\n",
                "min_version = \"1.1\"\n",
                "min_version = \"1.2\"\n",
                PY,
                None,
            ),
            (
                "NAME = \"1.0\"\n",
                "NAME = \"1.1\"\n",
                "NAME = \"1.2\"\n",
                PY,
                None,
            ),
            // Not a version value in the language's scheme.
            (
                "exports.version = '2.4';\n",
                "exports.version = '2.5';\n",
                "exports.version = '2.6';\n",
                JS,
                None,
            ),
            (
                "__version__ = \"one\"\n",
                "__version__ = \"two\"\n",
                "__version__ = \"three\"\n",
                PY,
                None,
            ),
            // Something else on the line changed too.
            (
                "__version__ = \"1.0\"\n",
                "__version__ = \"1.1\"  # x\n",
                "__version__ = \"1.2\"\n",
                PY,
                None,
            ),
            (
                "__version__ = \"1.0\"\n",
                "version = \"1.1\"\n",
                "__version__ = \"1.2\"\n",
                PY,
                None,
            ),
            (
                "__version__ = \"1.0\"\n",
                "__version__ = '1.1'\n",
                "__version__ = \"1.2\"\n",
                PY,
                None,
            ),
            // Not one plain string: a computed value, an escape, a comparison.
            (
                "__version__ = \"1.0\" + x\n",
                "__version__ = \"1.1\" + y\n",
                "__version__ = \"1.2\" + x\n",
                PY,
                None,
            ),
            (
                "version = \"1\\.0\"\n",
                "version = \"1\\.1\"\n",
                "version = \"1\\.2\"\n",
                PY,
                None,
            ),
            (
                "ok = version == \"1.0\"\n",
                "ok = version == \"1.1\"\n",
                "ok = version == \"1.2\"\n",
                PY,
                None,
            ),
        ];
        for (b, o, t, lang, want) in rows {
            let got = run(b, o, t, C, *lang);
            let want = want.map(|s| match s {
                Side::Ours => o.to_string(),
                Side::Theirs => t.to_string(),
            });
            assert_eq!(got, want, "{b:?} / {o:?} / {t:?}");
        }
    }

    #[test]
    fn other_lines_must_match() {
        let b = "# Version.\n__version__ = \"1.0\"\n";
        let o = "# Version.\n__version__ = \"1.0.1\"\n";
        let t = "# The version.\n__version__ = \"1.2\"\n";
        assert_eq!(run(b, o, t, C, Language::Python), None);
        // Same comment everywhere: the higher side's text, comment and all.
        let t = "# Version.\n__version__ = \"1.2\"\n";
        assert_eq!(run(b, o, t, C, Language::Python).as_deref(), Some(t));
        // A line added on one side.
        let o = "# Version.\n__version__ = \"1.0.1\"\nX = 1\n";
        assert_eq!(run(b, o, t, C, Language::Python), None);
    }

    #[test]
    fn only_constants_and_keyed_statements() {
        let (b, o, t) = (
            "version = \"1.0\"\n",
            "version = \"1.0.1\"\n",
            "version = \"1.2\"\n",
        );
        for kind in [EntityKind::Constant, EntityKind::Statement] {
            assert!(run(b, o, t, kind, Language::Python).is_some(), "{kind:?}");
        }
        for kind in [
            EntityKind::Function,
            EntityKind::Method,
            EntityKind::Class,
            EntityKind::Import,
            EntityKind::Interstitial,
        ] {
            assert_eq!(run(b, o, t, kind, Language::Python), None, "{kind:?}");
        }
        if let Some(rust) = Language::from_path(std::path::Path::new("lib.rs")) {
            assert_eq!(run(b, o, t, C, rust), None);
        }
    }

    #[test]
    fn follows_the_bump_policy_and_records_the_bump() {
        let (b, o, t) = (
            "__version__ = \"2.2.3.dev\"\n",
            "__version__ = \"2.3.0.dev\"\n",
            "__version__ = \"2.2.3\"\n",
        );
        let (got, bumps) =
            with_bump_policy(BumpPolicy::Higher, || run(b, o, t, C, Language::Python));
        assert_eq!(got.as_deref(), Some(o));
        assert_eq!(bumps.len(), 1);
        assert_eq!(bumps[0].key, "__version__");
        assert_eq!(bumps[0].taken_value(), "2.3.0.dev");
        let (got, bumps) =
            with_bump_policy(BumpPolicy::Conflict, || run(b, o, t, C, Language::Python));
        assert_eq!(got, None);
        assert!(bumps.is_empty());
    }

    #[test]
    fn release_line_table() {
        for (v, want) in [
            ("2.3.3.dev", Some((2, 3))),
            ("v3.14.0", Some((3, 14))),
            ("1.0", Some((1, 0))),
            ("2", Some((2, 0))),
            ("1.0rc1", Some((1, 0))),
            ("1.2.3-beta.1", Some((1, 2))),
            ("1!2.0", None),
            ("dev", None),
        ] {
            assert_eq!(release_line(v), want, "{v}");
        }
    }
}
