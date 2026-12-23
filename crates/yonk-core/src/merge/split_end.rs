use super::{family, Entity, EntityChange, EntityKind, HashMap, HashSet};

/// When the first entity after a class changes, its closer needs a stable
/// key across versions. Otherwise two independent additions can each carry it.
pub(super) fn split_ends(versions: [&[Entity]; 3]) -> HashSet<String> {
    let mut repeated = HashSet::new();
    let [(base_classes, base), (ours_classes, ours), (theirs_classes, theirs)] =
        versions.map(|version| {
            let mut classes = HashSet::new();
            let mut followers = HashMap::new();
            let mut seen = HashSet::new();
            let mut named = version
                .iter()
                .filter(|e| e.kind != EntityKind::Interstitial)
                .peekable();
            while let Some(class) = named.next() {
                if class.kind != EntityKind::Class {
                    continue;
                }
                let name = family(&class.name);
                classes.insert(name);
                if !seen.insert(name) || name != class.name {
                    repeated.insert(name);
                    continue;
                }
                let prefix = format!("{name}.");
                let mut members = false;
                while named
                    .next_if(|e| e.kind == EntityKind::Method && e.name.starts_with(&prefix))
                    .is_some()
                {
                    members = true;
                }
                if members {
                    let next = named.peek().map(|e| (e.kind, e.name.as_str()));
                    followers.insert(name, next);
                }
            }
            (classes, followers)
        });
    // A one-sided change to a base class's follower needs the original anchors
    // for moves and deleted-parent checks. Competing additions after a base
    // class need a shared end, and classes added on one or both sides need
    // their own end so their closer never goes into the shared `$` trailer.
    let mut out: HashSet<String> = base
        .into_iter()
        .filter_map(|(name, before)| {
            let changed = |after: &Option<_>| after.is_some() && *after != before;
            (!repeated.contains(name) && changed(ours.get(name)?) && changed(theirs.get(name)?))
                .then(|| name.to_owned())
        })
        .collect();
    for (classes, followers) in [(&ours_classes, &ours), (&theirs_classes, &theirs)] {
        // Skip sides missing a base class: an added-looking name there can be
        // that base class renamed, whose closer still matches base's `$`.
        if !base_classes.iter().all(|c| classes.contains(c)) {
            continue;
        }
        for &name in followers.keys() {
            if !repeated.contains(name) && !base_classes.contains(name) {
                out.insert(name.to_owned());
            }
        }
    }
    out
}

/// A final inner suite can share a gap with the outer suite's closer.
/// Keep the outer line separate so an added outer case can land between
/// them. Only split complete suite closer lines at the top-level boundary.
pub(super) fn outer_closer<'a>(
    owner: &'a str,
    ends: &HashSet<String>,
    next: Option<&Entity>,
    gap: &str,
) -> Option<(&'a str, usize)> {
    let (root, _) = owner.split_once('.')?;
    if !ends.contains(root) || next.is_some_and(|e| e.name.starts_with(&format!("{root}."))) {
        return None;
    }
    let (inner, outer) = gap.trim_end().rsplit_once('\n')?;
    let closer = |line: &str| matches!(line.trim(), "})" | "});");
    (closer(outer) && closer(inner.lines().next_back()?)).then_some((root, inner.len() + 1))
}

/// The containers whose closer starts on the line their last member ends on
/// (`}}`, `});});`). Units can't split a line, so that closer is part of the
/// member's unit there, not a unit of its own.
pub(super) fn shared_closers(entities: &[Entity], src: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    for pair in entities.windows(2) {
        let [member, gap] = pair else { continue };
        if member.kind != EntityKind::Method || gap.kind != EntityKind::Interstitial {
            continue;
        }
        let before = gap.span.start.checked_sub(1);
        let mid_line = before
            .and_then(|at| src.as_bytes().get(at))
            .is_some_and(|&b| b != b'\n');
        let line = src
            .get(gap.span.clone())
            .and_then(|text| text.lines().next())
            .unwrap_or_default();
        let closers = line.contains('}')
            && line
                .chars()
                .all(|c| c.is_whitespace() || "})];,".contains(c));
        if !mid_line || !closers {
            continue;
        }
        if let Some((owner, _)) = family(&member.name).rsplit_once('.') {
            out.insert(owner.to_owned());
        }
    }
    out
}

/// Whether a container's closer shares its last member's line in one version
/// and not in another that has the container (`shared`: [`shared_closers`] of
/// base, ours and theirs). The closer is then in different units, and what a
/// side adds after the container can land before it (bead yonk-6epq).
pub(super) fn closer_line_changed(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    shared: &[HashSet<String>; 3],
) -> bool {
    if shared.iter().all(HashSet::is_empty) {
        return false;
    }
    changes
        .iter()
        .filter(|c| c.kind != EntityKind::Interstitial)
        .any(|c| {
            // Each version's own name: a side may have renamed the container.
            let mut present = [c.base, c.ours.index, c.theirs.index]
                .into_iter()
                .zip(units)
                .zip(shared)
                .filter_map(|((at, units), shared)| {
                    Some(shared.contains(family(&units.get(at?)?.name)))
                });
            let first = present.next();
            present.any(|s| Some(s) != first)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse::parse_entities, Language};

    #[test]
    fn shared_closers_by_layout() {
        let suite = "describe('K', function () {\n  it('a', function () {\n    f();\n  });\n  \
                     it('b', function () {\n    g();\n  });});\n";
        let cases = [
            ("joined", "k.rs", "mod K {\n  fn a() {\n  }}\n", true),
            ("spaced", "k.rs", "mod K {\n  fn a() {\n  } }\n", true),
            ("crlf", "k.rs", "mod K {\r\n  fn a() {\r\n  }}\r\n", true),
            (
                "no final newline",
                "k.rs",
                "mod K {\n  fn a() {\n  }}",
                true,
            ),
            (
                "trailing semicolon",
                "k.ts",
                "class K {\n  a() {\n  }};\n",
                true,
            ),
            // A suite is split only if each case owns its lines, so this one
            // is a single statement.
            ("suite", "k.js", suite, false),
            ("own line", "k.rs", "mod K {\n  fn a() {\n  }\n}\n", false),
            (
                "own line, crlf",
                "k.rs",
                "mod K {\r\n  fn a() {\r\n  }\r\n}\r\n",
                false,
            ),
            (
                "own line, no final newline",
                "k.rs",
                "mod K {\n  fn a() {\n  }\n}",
                false,
            ),
            ("no member", "k.rs", "mod K {\n}\n", false),
        ];
        for (what, path, src, want) in cases {
            let lang = Language::from_path(std::path::Path::new(path)).unwrap();
            let entities = parse_entities(lang, src).unwrap();
            let got = shared_closers(&entities, src);
            assert_eq!(got.len(), usize::from(want), "{what}: {got:?} {entities:?}");
            for owner in &got {
                assert!(
                    entities.iter().any(|e| e.name == *owner),
                    "{what}: {owner} {entities:?}"
                );
            }
        }
    }
}
