//! Test helpers every language pack should pass (`docs/LANGUAGE_PACKS.md`).
//! Call them from the pack's own `#[cfg(test)] mod tests`.

use super::{parse_entities, ParseError};
use crate::merge::{merge_files_report, MergeOptions, MergeOutcome, MergeStrategy};
use crate::{Entity, EntityKind, Language};
use std::collections::HashSet;
use std::path::Path;

/// Parse `src` and check the tiling invariants: spans are contiguous,
/// non-empty, cover the file, concatenate back to the source, and every
/// `(kind, name)` key is unique.
pub(crate) fn assert_tiles(lang: Language, src: &str) -> Vec<Entity> {
    let entities = parse_entities(lang, src).unwrap_or_else(|e| panic!("{lang}: {e}"));
    let mut pos = 0;
    let mut keys = HashSet::new();
    for e in &entities {
        assert_eq!(e.span.start, pos, "{lang}: gap or overlap at {e:?}");
        assert!(e.span.end > e.span.start, "{lang}: empty entity {e:?}");
        assert!(keys.insert(e.key()), "{lang}: duplicate key {:?}", e.key());
        pos = e.span.end;
    }
    assert_eq!(pos, src.len(), "{lang}: entities don't reach the end");
    let rebuilt: String = entities.iter().map(|e| &src[e.span.clone()]).collect();
    assert_eq!(rebuilt, src, "{lang}: round trip differs");
    entities
}

/// The named (non-interstitial) entities of `src`, as `(kind, name)`.
pub(crate) fn named(lang: Language, src: &str) -> Vec<(EntityKind, String)> {
    assert_tiles(lang, src)
        .into_iter()
        .filter(|e| e.kind != EntityKind::Interstitial)
        .map(|e| (e.kind, e.name))
        .collect()
}

/// `src` must be rejected as a syntax error, so merges fall back to lines.
pub(crate) fn assert_rejects(lang: Language, src: &str) {
    match parse_entities(lang, src) {
        Err(ParseError::Syntax { lang: l, .. }) => assert_eq!(l, lang),
        other => panic!("{lang}: expected a syntax error for {src:?}, got {other:?}"),
    }
}

/// Merging `path` must give `want` cleanly through the entity merge (which
/// returns git's own result when that is clean and nothing moved).
pub(crate) fn assert_entity_merge(path: &str, base: &str, ours: &str, theirs: &str, want: &str) {
    let r = merge_files_report(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .unwrap_or_else(|e| panic!("{path}: {e}"));
    assert_eq!(r.outcome, MergeOutcome::Clean(want.to_string()), "{path}");
    assert!(
        matches!(
            r.strategy,
            MergeStrategy::Entity | MergeStrategy::GitIdentical
        ),
        "{path}: took {:?}",
        r.strategy
    );
}

/// Merging `path` must not come out clean (both sides edited one entity).
pub(crate) fn assert_conflicts(path: &str, base: &str, ours: &str, theirs: &str) {
    let r = merge_files_report(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .unwrap_or_else(|e| panic!("{path}: {e}"));
    assert!(
        r.outcome.conflicts() > 0,
        "{path}: expected a conflict, got {r:?}"
    );
}
