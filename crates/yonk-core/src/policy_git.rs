//! What a [`crate::policy`] rule is judged on, read from Git: the policy as
//! committed on a revision, and the changes of a branch as [`Change`]s. Shared
//! by `yonk policy check`, the merge queue and programs that embed this crate.

use std::collections::BTreeMap;
use std::path::Path;

use crate::gitread::{cat_blobs, diff_raw_and_submodules, git, GitError, Result};
use crate::policy::Change;

/// Where the policy lives in the repository.
pub const POLICY_PATH: &str = ".yonk/policy.json";

/// The text of the policy committed in `rev`; `None` if it has none. Unlike
/// `git rev-parse rev:path`, a tree that can't be read is an error, not a
/// missing file.
pub fn committed_policy(repo: &Path, rev: &str) -> Result<Option<String>> {
    let listed = git(repo, &["ls-tree", "--full-tree", rev, "--", POLICY_PATH])?;
    // `<mode> <type> <id>\t<path>`
    let Some(id) = listed.split_whitespace().nth(2) else {
        return Ok(None);
    };
    match cat_blobs(repo, &[id])?.remove(id).flatten() {
        Some(text) => Ok(Some(text)),
        None => Err(GitError::Message(format!(
            "{rev}:{POLICY_PATH} is not a UTF-8 file"
        ))),
    }
}

/// The changes `head` made since it forked from `base`, see
/// [`changes_between`].
pub fn branch_changes(repo: &Path, base: &str, head: &str) -> Result<Vec<Change>> {
    let fork = git(repo, &["merge-base", base, head]).map_err(|source| GitError::Context {
        message: format!("`{base}` and `{head}` have no common ancestor"),
        source: Box::new(source),
    })?;
    changes_between(repo, fork.trim(), head)
}

/// The changes from the commit `from` to the commit `to`: one [`Change`] per
/// path, renames as delete plus add, with its changed entities (empty when
/// they can't be told). A submodule that was added, removed or moved to another
/// commit is a changed path without entities, also when `.gitmodules` tells
/// `git diff` to ignore it.
pub fn changes_between(repo: &Path, from: &str, to: &str) -> Result<Vec<Change>> {
    let (entries, submodules) = diff_raw_and_submodules(repo, from, to)?;
    let mut ids: Vec<&str> = entries
        .iter()
        .flat_map(|e| [e.old.as_deref(), e.new.as_deref()])
        .flatten()
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let blobs = cat_blobs(repo, &ids)?;
    let text = |id: &Option<String>| -> Option<&str> {
        match id {
            None => Some(""),
            Some(id) => blobs.get(id.as_str()).and_then(|b| b.as_deref()),
        }
    };
    let mut by_path: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for e in &entries {
        let entities = match (text(&e.old), text(&e.new)) {
            (Some(old), Some(new)) => crate::verify::diff_entities(&e.path, old, new)
                .into_iter()
                .map(|c| c.entity)
                .collect::<Option<Vec<String>>>()
                .unwrap_or_default(),
            _ => Vec::new(), // Binary or not UTF-8: entities unknown.
        };
        by_path.entry(e.path.clone()).or_default().extend(entities);
    }
    // A file that became a submodule, or was one, keeps the file's entities.
    for path in submodules {
        by_path.entry(path).or_default();
    }
    Ok(by_path
        .into_iter()
        .map(|(path, entities)| Change { path, entities })
        .collect())
}
