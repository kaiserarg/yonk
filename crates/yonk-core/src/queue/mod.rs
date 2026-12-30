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
//! [`engine::apply`] the same outcome. See [`engine`] for the invariant.

pub mod audit_ref;
pub mod ci_files;
pub mod engine;
mod error;
pub mod fix;
pub mod git;
mod nothing_lost;
pub mod policy;
pub mod record;
pub mod size;
pub mod slots;
pub mod state;
pub mod train;

#[cfg(test)]
mod sim;
#[cfg(test)]
mod sim_train;

pub use error::{Error, Result};
