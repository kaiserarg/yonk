//! A merge queue with no server, for programs that embed `yonk-core`.
//!
//! The queue lives in a Git ref ([`state::QUEUE_REF`]). [`engine::step`]
//! takes queued PRs whose changes don't overlap as one batch, has a
//! [`engine::Backend`] build and test that exact merge, and lands it only if
//! main has not moved; a failing batch is bisected. [`git::GitBackend`] is the
//! backend for a real repository. `yonk queue` is a thin command line over
//! this module, so an embedder gets the same queue without running it.
//!
//! One round is: [`state::load`], [`engine::step`], [`state::save`]. If the
//! save fails because another process changed the queue, reload and
//! [`engine::apply`] the same outcome. See [`engine`] for the invariant. While
//! [`state::Stored::pause`] is set, start no batch; see [`pause`].

pub mod audit_ref;
pub mod blame;
pub mod ci_files;
pub mod engine;
mod error;
pub mod failing;
pub mod fix;
pub mod git;
mod nothing_lost;
pub mod outage;
pub mod pause;
pub mod policy;
pub mod record;
pub mod reviews;
pub mod runs;
pub mod size;
pub mod slots;
pub mod state;
pub mod time_limit;
pub mod train;
pub mod verify;

#[cfg(test)]
mod sim;
#[cfg(test)]
mod sim_blame;
#[cfg(test)]
mod sim_train;

pub use error::{Error, Result};

/// The version of this Yonk, as `yonk --version` prints it after the name. Each
/// landing says it, so that a team can find what a version built: in the
/// commits ([`git::VERSION_TRAILER`]), in the state and in the audit log.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
