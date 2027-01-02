//! The git merge a `yonk merge` is part of, for the checks that read its
//! other files: a method deleted or a C# type renamed in another file, an npm package removed from
//! `package.json`, a use of something that conflicts elsewhere.
//!
//! A driver run knows it from what git hands a driver. With `--output` the
//! caller is often no driver: a harness merges a file git left in conflict
//! again, or files that have nothing to do with the repository it runs in. So
//! there the merge that git stopped in counts too, and a merge is used only
//! when it holds the caller's OURS and THEIRS. A check that applies and can't
//! read the other files is named in the report (`checks_not_run`).

use std::cell::{OnceCell, RefCell};
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use yonk_core::checks::crossfile_conflicts::RunLog;

use super::{
    driver_git_dir, full_hex, git_heads, index_lock_stamp, merge_context, merge_revs, run_log_for,
    MergeArgs, MergeContext,
};
use crate::gitread::{cat_blobs, git};

/// The names of the checks in `checks_not_run` (docs/EMBEDDING.md).
pub(super) const DELETED_METHOD: &str = "deleted-method";
pub(super) const RENAMED_TYPE: &str = "renamed-type";
pub(super) const NPM_DEPENDENCY: &str = "npm-dependency";
pub(super) const CROSS_FILE_CONFLICT: &str = "cross-file-conflict";

/// A merge whose other files can be read.
pub(super) struct GitMerge {
    /// Where git runs: the top of the work tree.
    pub repo: PathBuf,
    pub ctx: MergeContext,
}

/// What one `yonk merge` knows about the other files of its merge. Git is
/// asked when the first check needs it, and once.
pub(super) struct OtherFiles<'a> {
    args: &'a MergeArgs,
    /// OURS and THEIRS as they were read.
    sides: [&'a [u8]; 2],
    /// The merge base, when the driver run has it.
    pub known_base: Option<&'a str>,
    merge: OnceCell<Option<GitMerge>>,
    not_run: RefCell<Vec<&'static str>>,
}

impl<'a> OtherFiles<'a> {
    pub fn new(args: &'a MergeArgs, sides: [&'a [u8]; 2], known_base: Option<&'a str>) -> Self {
        OtherFiles {
            args,
            sides,
            known_base,
            merge: OnceCell::new(),
            not_run: RefCell::default(),
        }
    }

    /// The merge, when it can be read. `None` without a repository path.
    pub fn merge(&self) -> Option<&GitMerge> {
        let find = || {
            let path = self.args.path.as_deref()?;
            let label = self.args.theirs_label.as_deref();
            if self.args.output.is_none() {
                let repo = PathBuf::from(".");
                return merge_context(label).map(|ctx| GitMerge { repo, ctx });
            }
            let ctx = output_context(label)?;
            let top = git(Path::new("."), &["rev-parse", "--show-toplevel"]).ok()?;
            let repo = PathBuf::from(top.trim_end_matches(['\n', '\r']));
            let merge = GitMerge { repo, ctx };
            let files = [&self.args.ours, &self.args.theirs];
            holds(&merge, path, files, self.sides)
                .unwrap_or(false)
                .then_some(merge)
        };
        self.merge.get_or_init(find).as_ref()
    }

    /// Whether git runs this as its driver, with `--output`, in a `git merge`
    /// that holds these versions: then the files after it count on its record.
    pub fn driver_with_output(&self) -> bool {
        self.args.output.is_some() && git_heads().next().is_some() && self.merge().is_some()
    }

    /// The record of what the merge leaves in conflict, for the code file
    /// `rel`, and the file to keep it in. Only git's own run writes it: a
    /// merge made again while git is stopped just reads it.
    pub fn run_log(&self, rel: &str) -> Option<(Option<PathBuf>, RunLog)> {
        if self.args.path.is_none() || self.args.dry_run {
            return None;
        }
        if self.args.output.is_none() || self.driver_with_output() {
            return run_log_for(rel).map(|(file, log)| (Some(file), log));
        }
        let MergeContext::Merge { theirs } = &self.merge()?.ctx else {
            return None;
        };
        let git_dir = driver_git_dir()?;
        let text = std::fs::read_to_string(git_dir.join("yonk").join("merge-run")).ok()?;
        let head = git(Path::new("."), &["rev-parse", "HEAD"]).ok()?;
        let log = RunLog::parse(&text)?;
        let this_merge = format!("{} GITHEAD_{theirs}=", head.trim());
        log.key.starts_with(&this_merge).then_some((None, log))
    }

    /// Whether the report names the checks that did not run.
    pub fn reports(&self) -> bool {
        self.args.json
    }

    /// `check` applies to this merge, and could not read the other files.
    pub fn did_not_run(&self, check: &'static str) {
        self.not_run.borrow_mut().push(check);
    }

    pub fn not_run(&self) -> Vec<&'static str> {
        self.not_run.borrow().clone()
    }
}

/// The merge under way when `--output` is given: the one git runs this in,
/// else the one it stopped in.
fn output_context(label: Option<&str>) -> Option<MergeContext> {
    if label.is_some() || git_heads().next().is_some() {
        return merge_context(label);
    }
    let git_dir = driver_git_dir()?;
    // Git holds the index lock while it runs drivers, and not when it stops.
    let running = index_lock_stamp(&git_dir).and_then(|_| merge_context(None));
    running.or_else(|| stopped_in(&git_dir))
}

/// The merge or pick that git stopped in, from the files it leaves for
/// `--continue`. The index already holds the files that merged, so ours is
/// HEAD. A `cherry-pick -n`, whose ours is the index, leaves no such file.
fn stopped_in(git_dir: &Path) -> Option<MergeContext> {
    let read = |name: &str| std::fs::read_to_string(git_dir.join(name)).ok();
    if let Some(heads) = read("MERGE_HEAD") {
        // An octopus merge has more than one.
        let head = heads.trim();
        if !full_hex(head) {
            return None;
        }
        // For an annotated tag it is the tag's id, where `GITHEAD_<commit>`,
        // and so the record of the run, has the commit's.
        let commit = format!("{head}^{{commit}}");
        let theirs = git(Path::new("."), &["rev-parse", "-q", "--verify", &commit]).ok()?;
        let theirs = theirs.trim().to_owned();
        return Some(MergeContext::Merge { theirs });
    }
    ["CHERRY_PICK_HEAD", "REBASE_HEAD"]
        .into_iter()
        .filter_map(read)
        .map(|id| id.trim().to_owned())
        .find(|id| full_hex(id))
        .map(|picked| MergeContext::Pick {
            picked,
            ours: "HEAD",
        })
}

/// Whether `merge` is a merge of these texts: each side has its text at
/// `path`, or under any name where the other side renamed the file.
fn holds(merge: &GitMerge, path: &Path, files: [&PathBuf; 2], sides: [&[u8]; 2]) -> Result<bool> {
    let rel = path.to_string_lossy().replace('\\', "/");
    ensure!(
        !rel.contains(['\n', '\r']),
        "a path git cat-file can't name"
    );
    let repo = merge.repo.as_path();
    // The base is not compared, so don't look for it.
    let (_, ours, theirs) = merge_revs(repo, &merge.ctx, Some(""))?;
    let revs = [ours, theirs.as_str()];
    let specs = revs.map(|rev| format!("{rev}:{rel}"));
    let blobs = cat_blobs(repo, &specs.each_ref().map(String::as_str))?;
    let at_path = specs
        .each_ref()
        .map(|spec| blobs.get(spec.as_str()).and_then(Option::as_deref));
    if at_path == [None, None] {
        return Ok(false);
    }
    for (i, found) in at_path.into_iter().enumerate() {
        let same = match found {
            Some(text) => text.as_bytes() == sides[i],
            None => in_tree(repo, revs[i], files[i])?,
        };
        if !same {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether `rev` (a commit, or `:0` for the index) has a file with the
/// content of `file`.
fn in_tree(repo: &Path, rev: &str, file: &Path) -> Result<bool> {
    let file = file.canonicalize()?;
    let file = file.to_str().context("a path that is not UTF-8")?;
    let id = git(repo, &["hash-object", "--no-filters", "--", file])?;
    let id = id.trim();
    // `<mode> <id> <stage>`, where the other stages are a conflict's, or
    // `<mode> blob <id>`.
    let (list, held) = if rev == ":0" {
        (git(repo, &["ls-files", "-s", "-z"])?, format!(" {id} 0"))
    } else {
        let args = ["ls-tree", "-r", "-z", "--full-tree", rev];
        (git(repo, &args)?, format!(" blob {id}"))
    };
    let found = list
        .split_terminator('\0')
        .filter_map(|line| line.split_once('\t'))
        .any(|(entry, _)| entry.ends_with(&held));
    Ok(found)
}
