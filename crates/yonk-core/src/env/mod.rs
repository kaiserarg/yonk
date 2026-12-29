//! Per-branch environments (`yonk env`), roadmap phase 4.
//!
//! One submodule per feature so parallel beads don't collide on this file.

pub mod compose; // bead yonk-a80.1: compose rewriting and port allocation
pub mod lifecycle; // bead yonk-a80.4
pub mod postgres; // bead yonk-a80.3.1: per-worktree Postgres database from a template
pub mod router; // bead yonk-a80.2: `<branch>.localhost` reverse proxy
