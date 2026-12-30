//! The audit log ([`crate::audit`]) kept in a Git ref of a remote, for a queue
//! that runs where the disk is thrown away, such as a CI runner.
//!
//! [`AUDIT_REF`] points at a commit whose file `audit.jsonl` holds the lines
//! the local log would. Each write is a new commit on the one it extends, and
//! the ref moves by compare-and-swap, so two writers never fork the chain.
//!
//! The hash chain shows an edit. Two things show a log that was rewritten as a
//! whole, with a fresh and valid chain:
//!
//! - Every commit names, in its message, the head of the log at that time. All
//!   of them must still be in the log.
//! - A clone remembers the log as it read or wrote it last, in a ref under
//!   [`SEEN`]. The log on the remote must still start with that. Only this
//!   shows a ref that was replaced by force together with its history, and a
//!   fresh clone has nothing to compare with.

use super::error::{Context, Error, Result};
use super::git::Git;
use super::state::{exact_ref, write_blob};
use crate::audit::{
    anchor_text, hash_text, parse_anchor, seal, Anchor, AuditError, AuditLog, Entry, Query, Sealed,
    VerifyReport, GENESIS,
};

/// The ref that holds the log on a remote.
pub const AUDIT_REF: &str = "refs/yonk/audit";
/// Where a clone remembers the log of each remote, by a hash of its address.
pub const SEEN: &str = "refs/yonk/audit-seen";
/// The file in the ref's commit.
const FILE: &str = "audit.jsonl";
/// How often [`RefLog::append`] tries when other writers are faster.
const TRIES: usize = 5;

/// The audit log in [`AUDIT_REF`] of a remote.
pub struct RefLog<'a> {
    git: &'a Git,
    remote: &'a str,
}

/// A log that was read and found intact.
pub(super) struct Loaded {
    /// The commit it was read from; `None` if there is no log yet.
    pub commit: Option<String>,
    text: String,
    pub records: Vec<Sealed>,
}

impl<'a> RefLog<'a> {
    pub fn new(git: &'a Git, remote: &'a str) -> RefLog<'a> {
        RefLog { git, remote }
    }

    /// Where the log is, for people.
    pub fn place(&self) -> String {
        format!("{AUDIT_REF} on {}", self.remote)
    }

    /// Records matching `q`, oldest first. A log that was tampered with is an
    /// error, not a silently wrong answer.
    pub fn query(&self, q: &Query) -> Result<Vec<Sealed>, AuditError> {
        Ok(q.select(self.checked()?.records))
    }

    /// Check the log end to end, against its history and what this clone saw.
    pub fn verify(&self) -> Result<VerifyReport, AuditError> {
        let records = self.checked()?.records;
        let last = records.last();
        Ok(VerifyReport {
            records: records.len() as u64,
            head: last.map_or_else(|| GENESIS.to_string(), |r| r.hash.clone()),
            anchor: last.map(|r| Anchor {
                seq: r.seq,
                hash: r.hash.clone(),
            }),
        })
    }

    /// Add `entries`, again from the start if another writer was faster.
    pub fn append(&self, entries: &[Entry]) -> Result<()> {
        for left in (0..TRIES).rev() {
            let loaded = self.load()?;
            let commit = self.extend(&loaded, entries.to_vec())?;
            let lease = lease(&loaded);
            let spec = format!("{commit}:{AUDIT_REF}");
            match self
                .git
                .run(&["push", "--quiet", &lease, self.remote, &spec])
            {
                Ok(_) => {
                    self.saw(&commit);
                    return Ok(());
                }
                Err(e) if left == 0 || self.current()? == loaded.commit => {
                    return Err(e).with_context(|| format!("writing {}", self.place()));
                }
                Err(_) => {}
            }
        }
        Ok(())
    }

    fn checked(&self) -> Result<Loaded, AuditError> {
        self.load().map_err(|e| match e {
            Error::Other(e) => match e.downcast::<AuditError>() {
                Ok(e) => *e,
                Err(e) => AuditError::Ref(self.place(), e),
            },
            e => AuditError::Ref(self.place(), Box::new(e)),
        })
    }

    /// The commit the ref is at now.
    pub(super) fn current(&self) -> Result<Option<String>> {
        let listed = self.git.run(&["ls-remote", "--", self.remote, AUDIT_REF])?;
        Ok(exact_ref(&listed, AUDIT_REF).map(str::to_string))
    }

    /// Fetch the log and check all of it.
    pub(super) fn load(&self) -> Result<Loaded> {
        // Only for its checks and the place in its errors: never read or written.
        let log = AuditLog::at(self.place().into());
        let commit = self.current()?;
        let seen_ref = self.seen_ref()?;
        let seen = self.git.rev_parse(&seen_ref)?;
        let forget =
            format!("if that was on purpose, `git update-ref -d {seen_ref}` forgets the old log");
        let Some(id) = &commit else {
            if seen.is_some() {
                let why = format!("the log this clone saw there is gone ({forget})");
                return Err(Error::other(log.tampered(1, &why)));
            }
            return Ok(Loaded {
                commit,
                text: String::new(),
                records: Vec::new(),
            });
        };
        if seen.as_ref() != Some(id) {
            let args = ["fetch", "--quiet", "--no-tags", "--no-write-fetch-head"];
            self.git
                .run(&[&args[..], &[self.remote, AUDIT_REF]].concat())?;
        }
        let text = self.text(id)?;
        let records = log.parse(&text).map_err(Error::other)?;
        // The newest commit comes first. All ancestors count: a merge must not
        // hide the log it replaced.
        let format = "--format=%B";
        let messages = self
            .git
            .run(&["log", "--no-show-signature", "-z", format, id, "--"])?;
        let place = format!("the history of {AUDIT_REF}");
        let mut lost: Option<Anchor> = None;
        for (i, message) in messages.split_terminator('\0').enumerate() {
            let body = message.split_once("\n\n").map(|(_, body)| body);
            let Some(anchor) = body.and_then(parse_anchor) else {
                let why = "a commit in its history does not say where the log ended";
                return Err(Error::other(log.tampered(records.len().max(1), why)));
            };
            if i == 0 && anchor.seq + 1 < records.len() as u64 {
                let line = usize::try_from(anchor.seq).map_or(usize::MAX, |s| s + 2);
                let why = "the commit that holds it does not name this record";
                return Err(Error::other(log.tampered(line, why)));
            }
            let kept = usize::try_from(anchor.seq)
                .ok()
                .and_then(|at| records.get(at))
                .is_some_and(|r| r.hash == anchor.hash);
            if !kept && lost.as_ref().map_or(true, |l| anchor.seq < l.seq) {
                lost = Some(anchor);
            }
        }
        if let Some(anchor) = &lost {
            log.check_anchor(&records, anchor, &place)
                .map_err(Error::other)?;
        }
        if let Some(seen) = seen.filter(|seen| seen != id) {
            let old = self.text(&seen)?;
            if !text.starts_with(&old) {
                let same = old.lines().zip(text.lines()).take_while(|(a, b)| a == b);
                let why = format!("this clone saw another log there before ({forget})");
                return Err(Error::other(log.tampered(same.count() + 1, &why)));
            }
        }
        self.saw(id);
        Ok(Loaded {
            commit,
            text,
            records,
        })
    }

    fn text(&self, commit: &str) -> Result<String> {
        self.git
            .run(&["cat-file", "blob", &format!("{commit}:{FILE}")])
    }

    /// Make the commit that adds `entries` to `loaded`, without moving a ref.
    pub(super) fn extend(&self, loaded: &Loaded, entries: Vec<Entry>) -> Result<String> {
        let (sealed, lines) = seal(loaded.records.last(), entries).map_err(Error::other)?;
        let last = sealed.last().context("nothing to record")?;
        let blob = write_blob(self.git, &format!("{}{lines}", loaded.text))?;
        let file = format!("100644 blob {blob}\t{FILE}\n");
        let tree = self.git.run_stdin(&["mktree"], file.as_bytes())?;
        let mut args = vec!["commit-tree", tree.trim(), "-F", "-"];
        if let Some(old) = &loaded.commit {
            args.extend(["-p", old]);
        }
        let message = format!("yonk audit\n\n{}", anchor_text(last));
        let commit = self.git.run_stdin(&args, message.as_bytes())?;
        Ok(commit.trim().to_string())
    }

    /// Remember that the log is at `commit`. It only makes later checks
    /// stronger, and the log may be written already: never an error.
    pub(super) fn saw(&self, commit: &str) {
        let saved = self
            .seen_ref()
            .and_then(|name| self.git.run(&["update-ref", &name, commit]));
        if let Err(e) = saved {
            eprintln!("yonk: warning: can't remember the audit log of this remote: {e}");
        }
    }

    fn seen_ref(&self) -> Result<String> {
        let url = self
            .git
            .run(&["ls-remote", "--get-url", "--", self.remote])?;
        Ok(format!("{SEEN}/{}", &hash_text(url.trim())[..16]))
    }
}

/// The option of `git push` that moves the ref only if it is still where
/// `loaded` was read, or still missing.
pub(super) fn lease(loaded: &Loaded) -> String {
    let old = loaded.commit.as_deref().unwrap_or_default();
    format!("--force-with-lease={AUDIT_REF}:{old}")
}
