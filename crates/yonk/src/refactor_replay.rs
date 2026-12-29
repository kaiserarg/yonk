//! Merge-driver side of refactor replay: find the `Yonk-Refactor:`
//! operations each side of the merge in progress recorded since the merge
//! base, and hand them to [`yonk_core::refactor::replay`].
//!
//! Best effort and cheap: only `git merge` (which names the commit it merges
//! in a `GITHEAD_<oid>` variable) replays; a rebase, cherry-pick or forge
//! merge doesn't, and `yonk check` still flags what's left, which
//! `yonk check --fix` repairs ([`chain`], [`fix_text`]). The operations
//! are read with git (three short commands). Git only calls the driver for
//! files both sides changed, and plain merges of a file one side left alone
//! never get here, so that's a handful of files per merge; nothing is
//! written outside the merged file. When either side recorded operations,
//! the manifests of the base, ours and theirs (`tsconfig.json`,
//! `Cargo.toml`, `go.mod`; [`manifests_at`]) are read from their commits too,
//! so callers that import through a path alias, a crate name or a Go module
//! path are rewritten as `yonk refactor` would have.
//! `YONK_REPLAY=0` turns replay off.

use std::path::{Path, PathBuf};

use yonk_core::driver::{manifests_at, replay_disabled, ENV_DISABLE};
use yonk_core::refactor::{self, replay, Op};
use yonk_core::{provenance, stats};

pub use yonk_core::driver::{chain, fix_text, recorded};

/// Recorded operations of both sides, oldest first.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SideOps {
    pub ours: Vec<Op>,
    pub theirs: Vec<Op>,
}

/// The texts to merge for `logical` (repo-relative path), replaying what
/// the other side recorded; `None` to merge the originals.
pub fn prepare(logical: &Path, b: &str, o: &str, t: &str) -> Option<replay::Prepared> {
    let path = logical.to_str()?.replace('\\', "/");
    if b == o || b == t || !refactor::is_supported_path(&path) || disabled() {
        return None;
    }
    let (dir, revs) = merge_in_progress()?;
    let ops = collect_from(&dir, &revs)?;
    if ops.ours.is_empty() && ops.theirs.is_empty() {
        return None;
    }
    let manifests = replay::SideManifests {
        base: manifests_at(&dir, &revs.base),
        ours: manifests_at(&dir, &revs.ours),
        theirs: manifests_at(&dir, &revs.theirs),
    };
    let p = replay::prepare_in(&path, b, o, t, &ops.ours, &ops.theirs, &manifests)?;
    for s in &p.replayed {
        eprintln!("yonk merge: {path}: replayed recorded refactor ({s})");
    }
    Some(p)
}

fn disabled() -> bool {
    replay_disabled(std::env::var(ENV_DISABLE).ok().as_deref())
}

/// The commits of a merge: the merge base and both sides.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Revs {
    base: String,
    ours: String,
    theirs: String,
}

/// The repository directory and commits of the `git merge` in progress.
fn merge_in_progress() -> Option<(PathBuf, Revs)> {
    let theirs = merging_from_env()?;
    let cwd = std::env::current_dir().ok()?;
    let env = |k| std::env::var_os(k).map(PathBuf::from);
    let git_dir_env = env("GIT_DIR");
    let common = stats::find_git_common_dir(
        &cwd,
        env("GIT_COMMON_DIR").as_deref(),
        git_dir_env.as_deref(),
    )?;
    let ours = provenance::find_git_dir(&cwd, git_dir_env.as_deref())
        .and_then(|gd| provenance::read_head(&gd, &common))?;
    let base = crate::gitread::git(&cwd, &["merge-base", &ours, &theirs])
        .ok()?
        .trim()
        .to_string();
    Some((cwd, Revs { base, ours, theirs }))
}

/// Ask git for both sides' recorded operations since their merge base.
fn collect_from(dir: &Path, revs: &Revs) -> Option<SideOps> {
    Some(SideOps {
        ours: recorded(dir, &revs.base, &revs.ours)?,
        theirs: recorded(dir, &revs.base, &revs.theirs)?,
    })
}

/// The commit `git merge` is merging, from the `GITHEAD_<oid>` variable;
/// `None` unless there is exactly one.
fn merging_from_env() -> Option<String> {
    let mut oids = std::env::vars_os().filter_map(|(k, _)| {
        let k = k.into_string().ok()?;
        let oid = k.strip_prefix("GITHEAD_")?;
        (oid.len() >= 40 && oid.bytes().all(|b| b.is_ascii_hexdigit())).then(|| oid.to_owned())
    });
    let first = oids.next()?;
    oids.next().is_none().then_some(first)
}
