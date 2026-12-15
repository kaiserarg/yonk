//! Heads-up across branches (epic yonk-dff.28): tell each running agent
//! when another agent changes an entity its code uses.
//!
//! - [`contract`]: which entities of a file changed their contract between
//!   two versions (bead yonk-dff.28.1).
//! - [`queue`]: the per-agent heads-up note queue shared by every
//!   worktree of a repo (bead yonk-dff.28.2).
//! - [`scan`]: find the other worktrees and branches whose code uses a
//!   changed entity, and the notes for them (bead yonk-dff.28.3).

pub mod contract; // bead yonk-dff.28.1
pub mod queue; // bead yonk-dff.28.2
pub mod scan; // bead yonk-dff.28.3
