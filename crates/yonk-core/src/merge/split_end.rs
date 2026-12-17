use super::{family, Entity, EntityKind, HashMap, HashSet};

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
