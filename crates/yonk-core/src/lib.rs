//! Yonk core: entity-level merge.
//!
//! The merge pipeline (see `docs/ARCHITECTURE.md`):
//! 1. Detect the language of a file ([`Language::from_path`]).
//! 2. Parse base / ours / theirs into top-level entities (functions, classes, ...).
//! 3. Match entities across the three versions by identity (kind + name).
//! 4. Merge entity by entity; run a line-level 3-way merge only inside entities
//!    both sides changed. Fall back to a whole-file line merge for unsupported
//!    languages or files over [`MergeOptions::max_file_bytes`].

// Modules are pre-declared so parallel agents don't collide on this file.
// Each one is owned by one Beads issue (specs in `swarm/seed/`).
pub mod audit; // bead yonk-mub.4
pub mod check_refs; // bead yonk-2t9ra
pub mod checks; // spec 070-semantic-checks
pub mod ci; // bead yonk-mub.1.1
pub mod claims; // spec 090-claim-board
pub mod claims_sync; // bead yonk-5we.4
pub mod driver; // bead yonk-juq8n
pub mod dupes; // drift radar epic
pub mod edit; // yonk edit / yonk refactor: span and splice primitives
pub mod entity;
pub mod entity_diff; // bead yonk-5ns.2
pub mod env; // phase 4: per-branch environments (`yonk env`), bead yonk-a80.1.1
pub mod failure; // bead yonk-1lp83.11
pub mod file_lock; // bead yonk-5359: one lock for claims, audit, headsup, env
pub mod gitread; // bead yonk-2t9ra.2
pub mod headsup; // epic yonk-dff.28
pub mod imports; // bead yonk-mla
pub mod language;
pub mod line; // spec 010-line-merge
pub mod matching; // spec 030-entity-matching
pub mod merge; // spec 040-entity-merge
pub mod oplog; // bead yonk-5ns.8
pub mod packet; // bead yonk-dff.24
pub mod parse; // spec 020-tree-sitter-entities
pub mod plan; // bead yonk-dff.12
pub mod policy; // bead yonk-mub.3
pub mod policy_git; // what policy rules are judged on
pub mod provenance; // bead yonk-dff.11
pub mod queue; // bead yonk-ajm0b.4
pub mod radar; // bead yonk-dff.1
pub mod refactor; // epic "yonk refactor" (recorded refactors, merge replay)
pub mod stats; // bead yonk-ifd.6
pub mod structured; // lockfiles, go.sum, changelogs (bench-lockfiles)
pub mod test_output; // bead yonk-1lp83.10
#[cfg(test)]
mod test_support;
pub mod trailers; // bead yonk-5ns.6
pub mod validate; // bead yonk-slg.3
pub mod verify; // bead yonk-85m.1 // bead yonk-zffu

pub use entity::{Entity, EntityKind};
pub use language::Language;
pub use merge::{merge_files, MergeError, MergeOptions, MergeOutcome};
