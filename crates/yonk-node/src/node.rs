//! The `#[napi]` glue (feature `napi`): JS objects in, JS objects out.
//!
//! Unsafe code: the crate sets `unsafe_code = "deny"` rather than the
//! workspace's `forbid`, because `#[napi]` expands to `unsafe extern "C"`
//! callbacks wrapped in its own `#[allow(unsafe_code)]`, which `forbid`
//! rejects. That generated glue is the only unsafe code; nothing in this
//! crate is hand-written `unsafe`, and the `deny` keeps it that way.
//!
//! Every error reaches JS as a thrown `Error` whose `code` is the
//! [`BindingError`](crate::BindingError) code; wrong argument types are
//! rejected by napi's own conversions with a `TypeError`. Nothing panics.

// The napi registration is compiled out of unit-test builds.
#![cfg_attr(test, allow(dead_code))]

use napi::{Error, Result};
use napi_derive::napi;

/// `merge({ base, ours, theirs, path, markerSize?, conflictStyle? })`.
#[napi(object)]
pub struct MergeInput {
    pub base: String,
    pub ours: String,
    pub theirs: String,
    pub path: String,
    pub marker_size: Option<u32>,
    pub conflict_style: Option<String>,
}

#[napi(object)]
pub struct EntityCounts {
    pub total: u32,
    pub ours: u32,
    pub theirs: u32,
    pub both: u32,
    pub conflicted: u32,
}

#[napi(object)]
pub struct MergeReport {
    pub strategy: String,
    pub fallback_reason: Option<String>,
    pub entities: Option<EntityCounts>,
    pub line_conflicts: Option<u32>,
}

#[napi(object)]
pub struct MergeResult {
    pub text: String,
    pub conflicts: u32,
    pub clean: bool,
    pub report: MergeReport,
}

#[napi(object)]
pub struct Entity {
    pub kind: String,
    pub name: String,
    pub start: u32,
    pub end: u32,
    pub start_line: u32,
    pub end_line: u32,
}

/// A thrown JS `Error` whose `code` is the binding error's code.
fn js_error(e: crate::BindingError) -> Error<String> {
    Error::new(e.code.to_owned(), e.message)
}

/// Merge three versions of a file in-process, like `yonk merge`.
#[napi]
pub fn merge(input: MergeInput) -> Result<MergeResult, String> {
    let r = crate::merge(&crate::MergeInput {
        base: input.base,
        ours: input.ours,
        theirs: input.theirs,
        path: input.path,
        marker_size: input.marker_size,
        conflict_style: input.conflict_style,
    })
    .map_err(js_error)?;
    Ok(MergeResult {
        clean: r.conflicts == 0,
        text: r.text,
        conflicts: r.conflicts,
        report: MergeReport {
            strategy: r.report.strategy,
            fallback_reason: r.report.fallback_reason,
            entities: r.report.entities.map(|e| EntityCounts {
                total: e.total,
                ours: e.ours,
                theirs: e.theirs,
                both: e.both,
                conflicted: e.conflicted,
            }),
            line_conflicts: r.report.line_conflicts,
        },
    })
}

/// Parse a file into its top-level entities; `path` picks the language.
#[napi(js_name = "parseEntities")]
pub fn parse_entities(text: String, path: String) -> Result<Vec<Entity>, String> {
    let entities = crate::parse_entities(&text, &path).map_err(js_error)?;
    Ok(entities
        .into_iter()
        .map(|e| Entity {
            kind: e.kind,
            name: e.name,
            start: e.start,
            end: e.end,
            start_line: e.start_line,
            end_line: e.end_line,
        })
        .collect())
}
