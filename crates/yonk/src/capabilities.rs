//! The agent contract (bead yonk-dff.5): what an agent can learn without
//! trial and error, and how it recovers when a call fails.
//!
//! - `yonk capabilities [--json]` lists every command (leaf subcommands such
//!   as `queue run` included) with its flags, exit codes, whether it changes
//!   files and what `--dry-run` does there, plus the error codes below.
//! - Every error in `--json` mode is a `yonk/error` document on stdout with a
//!   stable `code`, the `message`, a `next_step` and whether it is
//!   `retryable` ([`ErrorCode`]). Text mode is unchanged (stderr, exit 2).
//! - `--dry-run` is a global flag, accepted by every command. A command that
//!   writes previews instead ([`DryRun::Preview`]); a read-only command runs
//!   as usual ([`DryRun::NoOp`]); a command whose only effect is the action
//!   itself (a server, landing PRs) refuses with `dry-run-unsupported`
//!   ([`DryRun::Refused`]). [`apply_dry_run`] does the routing, so a command
//!   module only honours its own `dry_run` field.
//!
//! The [`COMMANDS`] table is checked against the CLI by a test that walks
//! every subcommand: a new command without an entry fails the build's tests.

use std::ffi::OsString;
use std::fmt;
use std::process::ExitCode;

use anyhow::Result;
use clap::Args;
use serde_json::{json, Value};
use yonk_core::claims::ClaimError;

use crate::extend::Program;
use crate::{json_out, Cmd};

#[derive(Args, Debug)]
pub struct CapabilitiesArgs {
    /// Print the `yonk/capabilities` JSON document (see docs/EMBEDDING.md).
    #[arg(long)]
    pub json: bool,
}

/// What `--dry-run` does for a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DryRun {
    /// The command writes; with `--dry-run` it reports what it would change
    /// and writes nothing.
    Preview,
    /// The command only reads; `--dry-run` changes nothing about it.
    NoOp,
    /// The command's effect is the action itself; `--dry-run` exits with
    /// `dry-run-unsupported` before doing anything.
    Refused,
}

impl DryRun {
    pub fn as_str(self) -> &'static str {
        match self {
            DryRun::Preview => "preview",
            DryRun::NoOp => "no-op",
            DryRun::Refused => "refused",
        }
    }
}

/// The contract of one command (a leaf of the subcommand tree).
pub struct CommandSpec {
    /// Space-separated path, e.g. `claim` or `queue run`.
    pub name: &'static str,
    /// What it writes when run normally; empty for read-only commands.
    pub writes: &'static str,
    pub dry_run: DryRun,
    /// What `--dry-run` does here, in a sentence.
    pub dry_run_note: &'static str,
    /// Exit codes and their meaning, ascending.
    pub exit_codes: &'static [(u8, &'static str)],
    /// A minimal valid command line (after `yonk`), for the tests.
    pub example: &'static [&'static str],
}

const OK: (u8, &str) = (0, "success");
const ERR: (u8, &str) = (2, "error (a `yonk/error` document with --json)");
const NO_OP: &str = "read-only: runs as usual and changes nothing";

/// Every command's contract, in `yonk --help` order.
pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "setup",
        writes: "git config, .gitattributes and git hooks",
        dry_run: DryRun::Preview,
        dry_run_note: "prints the changes it would make and writes nothing",
        exit_codes: &[OK, ERR],
        example: &["setup"],
    },
    CommandSpec {
        name: "merge",
        writes: "OURS (or --output) and the local merge stats",
        dry_run: DryRun::Preview,
        dry_run_note: "merges in memory and reports the result (the usual `yonk/merge` \
                       document with --json); writes no file and no stats",
        exit_codes: &[(0, "clean"), (1, "conflict markers remain"), ERR],
        example: &["merge", "b", "o", "t"],
    },
    CommandSpec {
        name: "bench",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: "read-only (replays in temporary worktrees it removes): runs as usual",
        exit_codes: &[OK, ERR],
        example: &["bench"],
    },
    CommandSpec {
        name: "bench compare",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, (1, "a regression"), ERR],
        example: &["bench", "compare", "a.json", "b.json"],
    },
    CommandSpec {
        name: "bench edit",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: "read-only (edits in memory): runs as usual",
        exit_codes: &[OK, ERR],
        example: &["bench", "edit"],
    },
    CommandSpec {
        name: "bench tokens",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: "read-only (measures in a temporary worktree and scratch repos it \
                       removes): runs as usual",
        exit_codes: &[OK, ERR],
        example: &["bench", "tokens"],
    },
    CommandSpec {
        name: "claim",
        writes: "the claim board (<git-common-dir>/yonk/claims.json); with --sync, \
                 the remote's refs/yonk/claims",
        dry_run: DryRun::Preview,
        dry_run_note: "reports what it would claim or release, and the overlaps, from the \
                       local board; writes nothing and skips --sync; refused with --auto",
        exit_codes: &[
            (0, "claimed or released"),
            ERR,
            (4, "another agent holds an overlapping claim"),
        ],
        example: &["claim", "src/a.ts"],
    },
    CommandSpec {
        name: "who",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: "read-only: runs as usual; refused with --sync (which fetches)",
        exit_codes: &[
            OK,
            ERR,
            (4, "--intent: another agent's claim clashes with the plan"),
        ],
        example: &["who"],
    },
    CommandSpec {
        name: "mcp",
        writes: "the claim board, through its claim tool",
        dry_run: DryRun::Refused,
        dry_run_note: "refused: a server has nothing to preview",
        exit_codes: &[(0, "stdin closed"), ERR],
        example: &["mcp"],
    },
    CommandSpec {
        name: "stats",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: "read-only: runs as usual; refused with --output (which writes the card)",
        exit_codes: &[OK, ERR],
        example: &["stats"],
    },
    CommandSpec {
        name: "demo",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: "read-only (works in a temporary directory it removes): runs as usual",
        exit_codes: &[OK, ERR],
        example: &["demo"],
    },
    CommandSpec {
        name: "radar",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[
            (0, "clear"),
            (1, "error (a `yonk/error` document with --json)"),
            (2, "another worktree or branch changed the target"),
        ],
        example: &["radar", "src/a.ts"],
    },
    CommandSpec {
        name: "dupes",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: "read-only: runs as usual, without reading or writing its fingerprint cache",
        exit_codes: &[
            (0, "success"),
            (1, "error"),
            (2, "--check: a duplicate spans worktrees"),
        ],
        example: &["dupes"],
    },
    CommandSpec {
        name: "blame",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, ERR],
        example: &["blame", "src/a.ts::f"],
    },
    CommandSpec {
        name: "log",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, ERR],
        example: &["log"],
    },
    CommandSpec {
        name: "init",
        writes: "git config, .gitattributes, git hooks and the agent harness files",
        dry_run: DryRun::Preview,
        dry_run_note: "prints the receipt of what would change and writes nothing",
        exit_codes: &[OK, ERR],
        example: &["init"],
    },
    CommandSpec {
        name: "check",
        writes: "only with --fix: the broken callers it rewrites in the working tree",
        dry_run: DryRun::Preview,
        dry_run_note: "with --fix, prints what it would rewrite (with --json, `fixes` \
                       entries marked would-rewrite) and changes nothing; otherwise \
                       read-only and runs as usual; refused with --hook (which records \
                       the merge it cleared)",
        exit_codes: &[
            (0, "no breaks"),
            (1, "error (a `yonk/error` document with --json)"),
            (2, "breaks found"),
            (3, "--hook: the commit must stop"),
        ],
        example: &["check", "--fix"],
    },
    CommandSpec {
        name: "explain",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: "read-only: runs as usual; refused with --install-hooks (which writes \
                       git hooks)",
        exit_codes: &[OK, (1, "no yonk provenance for the commit"), ERR],
        example: &["explain"],
    },
    CommandSpec {
        name: "outline",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, ERR],
        example: &["outline", "src/a.ts"],
    },
    CommandSpec {
        name: "preview",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: "read-only (merges in memory): runs as usual",
        exit_codes: &[(0, "clean"), (1, "conflicts"), ERR],
        example: &["preview", "main"],
    },
    CommandSpec {
        name: "show",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[
            OK,
            (1, "no such entity, or an error"),
            (2, "the name is ambiguous"),
        ],
        example: &["show", "src/a.ts::f"],
    },
    CommandSpec {
        name: "edit replace",
        writes: "the target file, and a claim on the claim board unless --no-claim",
        dry_run: DryRun::Preview,
        dry_run_note: "prints the edited entity (or file region) and writes nothing, \
                       not even the claim",
        exit_codes: &[
            OK,
            (1, "not found, ambiguous, or the edit would break the file"),
            (3, "another agent holds a clashing claim on the entity"),
        ],
        example: &["edit", "replace", "src/a.ts::f"],
    },
    CommandSpec {
        name: "edit insert-after",
        writes: "the target file, and a claim on the claim board unless --no-claim",
        dry_run: DryRun::Preview,
        dry_run_note: "prints the edited entity (or file region) and writes nothing, \
                       not even the claim",
        exit_codes: &[
            OK,
            (1, "not found, ambiguous, or the edit would break the file"),
            (3, "another agent holds a clashing claim on the entity"),
        ],
        example: &["edit", "insert-after", "src/a.ts::f"],
    },
    CommandSpec {
        name: "edit insert-before",
        writes: "the target file, and a claim on the claim board unless --no-claim",
        dry_run: DryRun::Preview,
        dry_run_note: "prints the edited entity (or file region) and writes nothing, \
                       not even the claim",
        exit_codes: &[
            OK,
            (1, "not found, ambiguous, or the edit would break the file"),
            (3, "another agent holds a clashing claim on the entity"),
        ],
        example: &["edit", "insert-before", "src/a.ts::f"],
    },
    CommandSpec {
        name: "edit delete",
        writes: "the target file, and a claim on the claim board unless --no-claim",
        dry_run: DryRun::Preview,
        dry_run_note: "prints the edited entity (or file region) and writes nothing, \
                       not even the claim",
        exit_codes: &[
            OK,
            (1, "not found, ambiguous, or the edit would break the file"),
            (3, "another agent holds a clashing claim on the entity"),
        ],
        example: &["edit", "delete", "src/a.ts::f"],
    },
    CommandSpec {
        name: "edit rename",
        writes: "the target file, and a claim on the claim board unless --no-claim",
        dry_run: DryRun::Preview,
        dry_run_note: "prints the edited entity (or file region) and writes nothing, \
                       not even the claim",
        exit_codes: &[
            OK,
            (1, "not found, ambiguous, or the edit would break the file"),
            (3, "another agent holds a clashing claim on the entity"),
        ],
        example: &["edit", "rename", "src/a.ts::f", "g"],
    },
    CommandSpec {
        name: "edit patch",
        writes: "the target file, and a claim on the claim board unless --no-claim",
        dry_run: DryRun::Preview,
        dry_run_note: "prints the edited file and writes nothing, not even the claim",
        exit_codes: &[
            OK,
            (
                1,
                "not found, the old text matches nothing or several places, \
                 or the edit would break the file",
            ),
            (3, "another agent holds a clashing claim on the entity"),
        ],
        example: &["edit", "patch", "src/a.ts::f", "--old", "a", "--new", "b"],
    },
    CommandSpec {
        name: "context",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[
            OK,
            (1, "no such entity, or an error"),
            (2, "the name is ambiguous"),
        ],
        example: &["context", "src/a.ts::f"],
    },
    CommandSpec {
        name: "find",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, (1, "no entity matches"), ERR],
        example: &["find", "foo"],
    },
    CommandSpec {
        name: "verify",
        writes: "nothing itself, but it runs the affected tests",
        dry_run: DryRun::Preview,
        dry_run_note: "lists the tests it would run (as --list) and runs nothing",
        exit_codes: &[OK, (1, "a test command failed"), ERR],
        example: &["verify"],
    },
    CommandSpec {
        name: "tests-for",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, (1, "bad target, no such entity, or an error")],
        example: &["tests-for", "src/a.ts::f"],
    },
    CommandSpec {
        name: "daemon",
        writes: "a background process and its socket",
        dry_run: DryRun::Refused,
        dry_run_note: "refused, except with --status (read-only)",
        exit_codes: &[OK, (1, "--status: no daemon is running"), ERR],
        example: &["daemon"],
    },
    CommandSpec {
        name: "status",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, ERR],
        example: &["status"],
    },
    CommandSpec {
        name: "doctor",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[(0, "no check failed"), (1, "a check failed"), ERR],
        example: &["doctor"],
    },
    CommandSpec {
        name: "audit",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, ERR],
        example: &["audit"],
    },
    CommandSpec {
        name: "audit verify",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, (1, "the hash chain is broken (tampered)"), ERR],
        example: &["audit", "verify"],
    },
    CommandSpec {
        name: "policy check",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[(0, "allowed"), (1, "denied"), ERR],
        example: &["policy", "check", "--base", "main"],
    },
    CommandSpec {
        name: "ci init",
        writes: ".yonk/ci.toml; with --workflow, .github/workflows/yonk-ci.yml, and \
                 .yonk/ci.toml only if it is missing",
        dry_run: DryRun::Refused,
        dry_run_note: "refused: writing the file is the whole effect; with --workflow, \
                       prints the workflow and writes nothing",
        exit_codes: &[OK, ERR],
        example: &["ci", "init"],
    },
    CommandSpec {
        name: "ci plan",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, ERR],
        example: &["ci", "plan"],
    },
    CommandSpec {
        name: "ci run",
        writes: "claims and an environment it removes again, and whatever the pipeline's \
                 tests and commands write",
        dry_run: DryRun::Refused,
        dry_run_note: "refused: `yonk ci plan` shows the steps without running them",
        exit_codes: &[(0, "passed"), (1, "a required step did not pass"), ERR],
        example: &["ci", "run"],
    },
    CommandSpec {
        name: "ci savings",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: "read-only: runs as usual; refused with --save (which writes the history)",
        exit_codes: &[OK, ERR],
        example: &["ci", "savings"],
    },
    CommandSpec {
        name: "queue init",
        writes: ".github/workflows/yonk-queue.yml",
        dry_run: DryRun::Preview,
        dry_run_note: "prints the workflow and writes nothing",
        exit_codes: &[OK, ERR],
        example: &["queue", "init"],
    },
    CommandSpec {
        name: "queue enqueue",
        writes: "the queue ref refs/yonk/queue (and the remote's, with --remote)",
        dry_run: DryRun::Refused,
        dry_run_note: "refused: `yonk queue status` shows the queue without changing it",
        exit_codes: &[OK, ERR],
        example: &["queue", "enqueue", "--pr", "1"],
    },
    CommandSpec {
        name: "queue dequeue",
        writes: "the queue ref refs/yonk/queue (and the remote's, with --remote)",
        dry_run: DryRun::Refused,
        dry_run_note: "refused: `yonk queue status` shows the queue without changing it",
        exit_codes: &[OK, (1, "the PR is not queued"), ERR],
        example: &["queue", "dequeue", "--pr", "1"],
    },
    CommandSpec {
        name: "queue pause",
        writes: "the queue ref refs/yonk/queue (and the remote's, with --remote)",
        dry_run: DryRun::Refused,
        dry_run_note: "refused: `yonk queue status` shows the queue without changing it",
        exit_codes: &[OK, ERR],
        example: &["queue", "pause", "--reason", "release freeze"],
    },
    CommandSpec {
        name: "queue resume",
        writes: "the queue ref refs/yonk/queue (and the remote's, with --remote)",
        dry_run: DryRun::Refused,
        dry_run_note: "refused: `yonk queue status` shows the queue without changing it",
        exit_codes: &[OK, ERR],
        example: &["queue", "resume"],
    },
    CommandSpec {
        name: "queue status",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, ERR],
        example: &["queue", "status"],
    },
    CommandSpec {
        name: "queue recheck",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, (1, "a landing merges differently now"), ERR],
        example: &["queue", "recheck"],
    },
    CommandSpec {
        name: "queue stats",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, ERR],
        example: &["queue", "stats"],
    },
    CommandSpec {
        name: "queue wait",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[
            (0, "the PR landed"),
            (1, "the PR left the queue without landing (ejected or dequeued)"),
            (2, "error, such as a PR that was never queued"),
            (3, "`--timeout` passed and the PR is still queued"),
        ],
        example: &["queue", "wait", "--pr", "1"],
    },
    CommandSpec {
        name: "queue run",
        writes: "the main branch, the queue ref and throwaway worktrees",
        dry_run: DryRun::Refused,
        dry_run_note: "refused: `yonk queue run --watch-only` says what would land without \
                       changing anything",
        exit_codes: &[
            OK,
            ERR,
            (3, "PRs are held because main fails its own tests"),
            (4, "the tests could not run, such as when CI is down"),
        ],
        example: &["queue", "run"],
    },
    CommandSpec {
        name: "diff",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[
            OK,
            (
                1,
                "--entity: the file or entity has no changes, or no entities",
            ),
            ERR,
        ],
        example: &["diff"],
    },
    CommandSpec {
        name: "save",
        writes: "the index (`git add -u`, unless --staged) and a new commit on the current branch",
        dry_run: DryRun::Preview,
        dry_run_note: "prints the commit message and its trailers; stages and commits nothing",
        exit_codes: &[OK, (1, "nothing to save"), ERR],
        example: &["save", "fix: cap the cart total", "--bead", "yonk-42"],
    },
    CommandSpec {
        name: "undo",
        writes: "HEAD, the current branch, the index, worktree files and merge state (restored \
                 from the op log under refs/yonk/oplog/)",
        dry_run: DryRun::Preview,
        dry_run_note: "prints what the undo would change; changes nothing",
        exit_codes: &[OK, ERR],
        example: &["undo", "--list"],
    },
    CommandSpec {
        name: "orient",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, ERR],
        example: &["orient"],
    },
    CommandSpec {
        name: "plan",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[(0, "a plan (overlaps are advice, not failures)"), ERR],
        example: &["plan", "--tasks", "tasks.json"],
    },
    CommandSpec {
        name: "sync",
        writes: "the current branch (fetch, then merge or rebase the upstream); with --save, \
                 a stash it restores",
        dry_run: DryRun::Preview,
        dry_run_note: "prints the plan (the exact git commands) and changes nothing",
        exit_codes: &[
            (0, "clean"),
            (1, "conflicts or a semantic break"),
            (2, "refused before changing anything, or a step failed"),
        ],
        example: &["sync"],
    },
    CommandSpec {
        name: "sync-pr",
        writes: "the remote PR branch (a merge commit, pushed only when clean and checked; never \
                 forced), its remote-tracking refs and a throwaway worktree",
        dry_run: DryRun::Preview,
        dry_run_note: "merges and checks in a temporary worktree, reports, and pushes nothing",
        exit_codes: &[
            (0, "merged and pushed, or already up to date"),
            (1, "conflicts or a semantic break; nothing pushed"),
            (2, "refused, or a step failed (fetch, merge, check, push)"),
        ],
        example: &["sync-pr", "agent/x"],
    },
    CommandSpec {
        name: "land",
        writes: "the current branch (sync), the remote branch (push, never forced) and the PR \
                 (via gh)",
        dry_run: DryRun::Preview,
        dry_run_note: "prints the plan (sync, check, push, PR commands) and changes nothing",
        exit_codes: &[
            (0, "landed"),
            (1, "conflicts, a semantic break or a failing check"),
            (2, "refused before changing anything, or a step failed"),
        ],
        example: &["land"],
    },
    CommandSpec {
        name: "restack",
        writes: "the stacked branch refs (each rebased in a temporary worktree, moved only \
                 when clean; never pushed)",
        dry_run: DryRun::Preview,
        dry_run_note: "lists the rebases it would do and changes nothing",
        exit_codes: &[
            (0, "restacked (or nothing to do)"),
            (
                1,
                "stopped on a real conflict, or `yonk check` found a break in a squash-restacked result; that branch is left at its old tip",
            ),
            ERR,
        ],
        example: &["restack", "--stack"],
    },
    CommandSpec {
        name: "report",
        writes: "the repro bundle (--out, default yonk-report.tar.gz)",
        dry_run: DryRun::Refused,
        dry_run_note: "refused: the bundle is the whole effect; `yonk explain` shows the \
                       merge without writing",
        exit_codes: &[OK, ERR],
        example: &["report", "src/a.ts"],
    },
    CommandSpec {
        name: "refactor",
        writes: "the rewritten source files; with --commit, a git commit",
        dry_run: DryRun::Preview,
        dry_run_note: "prints a unified diff per file that would change and writes nothing; \
                       refused with --commit",
        exit_codes: &[
            (0, "done"),
            (1, "refused (nothing written)"),
            (
                2,
                "usage or git error (a `yonk/error` document with --json)",
            ),
        ],
        example: &["refactor", "rename", "src/a.ts::f", "g"],
    },
    CommandSpec {
        name: "lock fix",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, (1, "no lockfile found"), ERR],
        example: &["lock", "fix"],
    },
    CommandSpec {
        name: "completions",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, ERR],
        example: &["completions", "bash"],
    },
    CommandSpec {
        name: "why",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, ERR],
        example: &["why"],
    },
    CommandSpec {
        name: "conflicts",
        writes: "removes the conflict packets of resolved files under .git/yonk/conflicts",
        dry_run: DryRun::Preview,
        dry_run_note: "lists the packets and counts those it would remove, keeping them",
        exit_codes: &[OK, ERR],
        example: &["conflicts"],
    },
    CommandSpec {
        name: "resolve",
        writes: "the conflicted file, its packet under .git/yonk/conflicts, and the index \
                 (`git add`) once the file is clean",
        dry_run: DryRun::Preview,
        dry_run_note: "checks the fix and prints the outcome; writes no file and stages nothing",
        exit_codes: &[
            OK,
            (2, "the fix was refused (reasons as JSON), or an error"),
        ],
        example: &["resolve", "src/a.py::f", "--with", "fix.py"],
    },
    CommandSpec {
        name: "env hook",
        writes: "reconciles worktree services, volumes, databases and environment registries",
        dry_run: DryRun::Refused,
        dry_run_note: "refused because this command changes the environment or Git hooks",
        exit_codes: &[OK],
        example: &["env", "hook", "post-merge"],
    },
    CommandSpec {
        name: "env hooks install",
        writes: "updates Git environment hooks",
        dry_run: DryRun::Refused,
        dry_run_note: "refused because this command changes the environment or Git hooks",
        exit_codes: &[OK, ERR],
        example: &["env", "hooks", "install"],
    },
    CommandSpec {
        name: "env hooks uninstall",
        writes: "updates Git environment hooks",
        dry_run: DryRun::Refused,
        dry_run_note: "refused because this command changes the environment or Git hooks",
        exit_codes: &[OK, ERR],
        example: &["env", "hooks", "uninstall"],
    },
    CommandSpec {
        name: "env up",
        writes: "the branch's port reservations (registry at $YONK_ENV_REGISTRY, else \
                 ~/.local/state/yonk/env-ports.json), \
                 <git dir>/yonk/env/ (compose.json, ports.env) and the started compose services",
        dry_run: DryRun::Preview,
        dry_run_note: "prints the port plan (reads `docker compose config`); reserves no port, \
                       writes no file and starts nothing",
        exit_codes: &[OK, ERR],
        example: &["env", "up"],
    },
    CommandSpec {
        name: "env down",
        writes: "stops the branch's compose services; with --release, frees its port \
                 reservations",
        dry_run: DryRun::Refused,
        dry_run_note: "refused: stopping the services is the whole effect; \
                       `yonk env up --dry-run` shows the branch's ports",
        exit_codes: &[OK, ERR],
        example: &["env", "down"],
    },
    CommandSpec {
        name: "env router",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: "read-only (serves http://<branch>.localhost:<port>/ until interrupted \
                       and writes no file): runs as usual",
        exit_codes: &[OK, ERR],
        example: &["env", "router", "--list"],
    },
    CommandSpec {
        name: "run",
        writes: "whatever the test command it runs writes",
        dry_run: DryRun::Refused,
        dry_run_note: "refused: running the command is the whole effect",
        exit_codes: &[
            (0, "the command passed"),
            (
                1,
                "the command failed: every non-zero code is the command's own, passed through",
            ),
            (
                2,
                "also: yonk could not start the command (a `yonk/error` document with --json)",
            ),
        ],
        example: &["run", "--", "true"],
    },
    CommandSpec {
        name: "headsup",
        writes: "marks the printed notes delivered in this agent's heads-up queue \
                 (<git-common-dir>/yonk/headsup/); nothing with --peek or --impact",
        dry_run: DryRun::Preview,
        dry_run_note: "prints the pending notes as --peek does; marks none delivered",
        exit_codes: &[OK, ERR],
        example: &["headsup", "--peek"],
    },
    CommandSpec {
        name: "headsup scan",
        writes: "the heads-up queues of the agents whose code uses a changed function \
                 (<git-common-dir>/yonk/headsup/)",
        dry_run: DryRun::Preview,
        dry_run_note: "scans and prints how many new notes each agent would get; queues nothing",
        exit_codes: &[OK, ERR],
        example: &["headsup", "scan"],
    },
    CommandSpec {
        name: "capabilities",
        writes: "",
        dry_run: DryRun::NoOp,
        dry_run_note: NO_OP,
        exit_codes: &[OK, ERR],
        example: &["capabilities"],
    },
];

/// The contracts of `queue init` to `queue run`, for an extension that replaces `queue`.
pub const QUEUE_COMMANDS: &[CommandSpec] = {
    const fn is_queue(spec: &CommandSpec) -> bool {
        matches!(
            spec.name.as_bytes(),
            [b'q', b'u', b'e', b'u', b'e', b' ', ..]
        )
    }
    let mut specs = COMMANDS;
    while let [first, rest @ ..] = specs {
        if is_queue(first) {
            break;
        }
        specs = rest;
    }
    while let [rest @ .., last] = specs {
        if is_queue(last) {
            break;
        }
        specs = rest;
    }
    specs
};

/// Look up a built-in command's contract by its space-separated path.
pub fn spec(name: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|c| c.name == name)
}

// --- Error codes --------------------------------------------------------------

/// A stable error code. Codes are only ever added; an agent can branch on
/// them without parsing messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    Usage,
    InvalidArgument,
    NotARepo,
    NotFound,
    PermissionDenied,
    BoardLocked,
    BoardCorrupt,
    DryRunUnsupported,
    Io,
    Failed,
}

impl ErrorCode {
    pub const ALL: [ErrorCode; 10] = [
        ErrorCode::Usage,
        ErrorCode::InvalidArgument,
        ErrorCode::NotARepo,
        ErrorCode::NotFound,
        ErrorCode::PermissionDenied,
        ErrorCode::BoardLocked,
        ErrorCode::BoardCorrupt,
        ErrorCode::DryRunUnsupported,
        ErrorCode::Io,
        ErrorCode::Failed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::Usage => "usage",
            ErrorCode::InvalidArgument => "invalid-argument",
            ErrorCode::NotARepo => "not-a-repo",
            ErrorCode::NotFound => "not-found",
            ErrorCode::PermissionDenied => "permission-denied",
            ErrorCode::BoardLocked => "board-locked",
            ErrorCode::BoardCorrupt => "board-corrupt",
            ErrorCode::DryRunUnsupported => "dry-run-unsupported",
            ErrorCode::Io => "io",
            ErrorCode::Failed => "failed",
        }
    }

    /// What to do next, as one imperative sentence.
    pub fn next_step(self) -> &'static str {
        match self {
            ErrorCode::Usage => {
                "fix the command line; `yonk <command> --help` or `yonk capabilities --json` \
                 lists the flags and arguments"
            }
            ErrorCode::InvalidArgument => {
                "fix the value named in the message (targets are <path> or <path>::<symbol>, \
                 durations look like 30m or 2h) and run the command again"
            }
            ErrorCode::NotARepo => {
                "run the command inside a git repository (or pass its --repo flag), or \
                 `git init` first"
            }
            ErrorCode::NotFound => {
                "check that the path, entity or revision in the message exists (`ls <path>`, \
                 `yonk outline <path>`, `git rev-parse --verify <rev>`), then run the command \
                 again"
            }
            ErrorCode::PermissionDenied => {
                "make the file in the message readable and writable for this user, or run \
                 from a directory you own"
            }
            ErrorCode::BoardLocked => {
                "another yonk process holds the claim board lock: wait a few seconds and run \
                 the same command again"
            }
            ErrorCode::BoardCorrupt => {
                "move the claim board file named in the message aside (it is rebuilt empty) \
                 and claim again"
            }
            ErrorCode::DryRunUnsupported => {
                "run without --dry-run, or use the read-only alternative named in the message"
            }
            ErrorCode::Io => {
                "check the file or directory named in the message (disk space, mounts), then \
                 run the command again"
            }
            ErrorCode::Failed => {
                "read the message; if it looks like a yonk bug, report it with the command \
                 line at https://github.com/kaiserarg/yonk/issues"
            }
        }
    }

    /// Whether running the same command again, unchanged, may succeed.
    pub fn retryable(self) -> bool {
        matches!(self, ErrorCode::BoardLocked)
    }
}

/// An error that carries its own code (e.g. a refused `--dry-run`).
#[derive(Debug)]
pub struct ContractError {
    pub code: ErrorCode,
    pub message: String,
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ContractError {}

/// The stable code for an error: an explicit [`ContractError`] first, then
/// known error types anywhere in the chain, then a few well-known messages.
pub fn classify(err: &anyhow::Error) -> ErrorCode {
    for cause in err.chain() {
        if let Some(c) = cause.downcast_ref::<ContractError>() {
            return c.code;
        }
        if let Some(c) = cause.downcast_ref::<ClaimError>() {
            match c {
                ClaimError::LockTimeout(_) => return ErrorCode::BoardLocked,
                ClaimError::Corrupt { .. } => return ErrorCode::BoardCorrupt,
                ClaimError::BadTarget(_)
                | ClaimError::BadDuration(_)
                | ClaimError::BadIntent(_) => return ErrorCode::InvalidArgument,
                ClaimError::Io { .. } => {}
            }
        }
    }
    let text = format!("{err:#}");
    if text.contains("not a git repository") || text.contains("not inside a git repository") {
        return ErrorCode::NotARepo;
    }
    for cause in err.chain() {
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            return match io.kind() {
                std::io::ErrorKind::NotFound => ErrorCode::NotFound,
                std::io::ErrorKind::PermissionDenied => ErrorCode::PermissionDenied,
                _ => ErrorCode::Io,
            };
        }
    }
    if [
        "unknown revision",
        "bad revision",
        "Needed a single revision",
    ]
    .iter()
    .any(|m| text.contains(m))
    {
        return ErrorCode::NotFound;
    }
    ErrorCode::Failed
}

/// Whether the command line asks for JSON: a `--json` before any `--`.
/// Read from argv so even a command line clap rejects gets a JSON error.
pub fn json_requested(args: impl IntoIterator<Item = OsString>) -> bool {
    args.into_iter()
        .skip(1)
        .take_while(|a| a != "--")
        .any(|a| a == "--json")
}

/// Report a failed command: the text on stderr as always and, with `json`,
/// a `yonk/error` document on stdout. Returns `exit`.
pub fn report_error(prefix: &str, err: &anyhow::Error, json: bool, exit: u8) -> ExitCode {
    eprintln!("{prefix}: {err:#}");
    if json {
        json_out::print(&json_out::error(classify(err), &format!("{err:#}"), exit));
    }
    ExitCode::from(exit)
}

/// Handle a command line clap rejected. Help and version output, and every
/// error in text mode, behave exactly as before.
pub fn parse_error(err: clap::Error, json: bool) -> ExitCode {
    use clap::error::ErrorKind;
    let informational = matches!(
        err.kind(),
        ErrorKind::DisplayHelp
            | ErrorKind::DisplayVersion
            | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    );
    if !json || informational {
        err.exit();
    }
    let _ = err.print();
    let rendered = err.render().to_string();
    let message = rendered
        .lines()
        .next()
        .unwrap_or_default()
        .trim_start_matches("error: ")
        .trim();
    json_out::print(&json_out::error(ErrorCode::Usage, message, 2));
    ExitCode::from(2)
}

// --- --dry-run ----------------------------------------------------------------

pub(crate) fn refuse(cmd: &str, alternative: &str) -> anyhow::Error {
    ContractError {
        code: ErrorCode::DryRunUnsupported,
        message: format!("`yonk {cmd}` has no dry run: {alternative}"),
    }
    .into()
}

/// Route the global `--dry-run` flag: set the command's own dry-run field
/// where it writes, leave read-only commands alone, and refuse the rest
/// before anything runs. Without `--dry-run`, returns `cmd` unchanged.
pub fn apply_dry_run(cmd: Cmd, dry_run: bool) -> Result<Cmd> {
    if !dry_run {
        return Ok(cmd);
    }
    use crate::queue::QueueCmd;
    Ok(match cmd {
        Cmd::Setup(mut a) => {
            a.dry_run = true;
            Cmd::Setup(a)
        }
        Cmd::Init(mut a) => {
            a.dry_run = true;
            Cmd::Init(a)
        }
        Cmd::Merge(mut a) => {
            a.dry_run = true;
            Cmd::Merge(a)
        }
        Cmd::Conflicts(mut a) => {
            a.dry_run = true;
            Cmd::Conflicts(a)
        }
        Cmd::Resolve(mut a) => {
            a.dry_run = true;
            Cmd::Resolve(a)
        }
        Cmd::Claim(a) if a.auto.auto => {
            return Err(refuse(
                "claim --auto",
                "`yonk status` lists the changed entities it would claim",
            ))
        }
        Cmd::Claim(mut a) => {
            a.dry_run = true;
            Cmd::Claim(a)
        }
        Cmd::Dupes(mut a) => {
            a.no_cache = true;
            Cmd::Dupes(a)
        }
        Cmd::Edit(mut a) => {
            edit_common(&mut a.op).dry_run = true;
            Cmd::Edit(a)
        }
        Cmd::Refactor(a) if a.commit => {
            return Err(refuse(
                "refactor --commit",
                "drop --commit to print the diff without writing or committing",
            ))
        }
        Cmd::Refactor(mut a) => {
            a.dry_run = true;
            Cmd::Refactor(a)
        }
        Cmd::Verify(mut a) => {
            a.list = true;
            Cmd::Verify(a)
        }
        Cmd::Who(a) if a.sync.sync || a.sync.remote.is_some() => {
            return Err(refuse(
                "who --sync",
                "drop --sync to read the local board without fetching",
            ))
        }
        Cmd::Stats(a) if a.output.is_some() => {
            return Err(refuse(
                "stats --output",
                "drop --output to print the card on stdout",
            ))
        }
        Cmd::Check(a) if a.hook.is_some() => {
            return Err(refuse(
                "check --hook",
                "drop --hook to check the merge without recording it",
            ))
        }
        Cmd::Check(mut a) if a.fix => {
            a.dry_run = true;
            Cmd::Check(a)
        }
        Cmd::Explain(a) if a.install_hooks || a.record => {
            return Err(refuse(
                "explain --install-hooks",
                "drop --install-hooks to read a merge's provenance without writing hooks",
            ))
        }
        Cmd::Ci(mut a) if matches!(a.cmd, crate::ci_cmd::CiCmd::Init { workflow: true, .. }) => {
            if let crate::ci_cmd::CiCmd::Init { dry_run, .. } = &mut a.cmd {
                *dry_run = true;
            }
            Cmd::Ci(a)
        }
        Cmd::Ci(a) if matches!(a.cmd, crate::ci_cmd::CiCmd::Init { .. }) => {
            return Err(refuse(
                "ci init",
                "writing .yonk/ci.toml is the whole effect",
            ))
        }
        Cmd::Ci(a) if matches!(&a.cmd, crate::ci_cmd::CiCmd::Savings(s) if s.save.is_some()) => {
            return Err(refuse(
                "ci savings --save",
                "`yonk ci savings` without --save writes nothing",
            ))
        }
        Cmd::Ci(a) if matches!(a.cmd, crate::ci_cmd::CiCmd::Run(_)) => {
            return Err(refuse(
                "ci run",
                "`yonk ci plan` shows the steps without running them",
            ))
        }
        Cmd::Report(_) => {
            return Err(refuse(
                "report",
                "the bundle is the whole effect; `yonk explain` shows the merge without writing",
            ))
        }
        Cmd::Sync(mut a) => {
            a.opts.dry_run = true;
            Cmd::Sync(a)
        }
        Cmd::Land(mut a) => {
            a.opts.dry_run = true;
            Cmd::Land(a)
        }
        Cmd::SyncPr(mut a) => {
            a.dry_run = true;
            Cmd::SyncPr(a)
        }
        Cmd::Restack(mut a) => {
            a.dry_run = true;
            Cmd::Restack(a)
        }
        Cmd::Save(mut a) => {
            a.dry_run = true;
            Cmd::Save(a)
        }
        Cmd::Undo(mut a) => {
            a.dry_run = true;
            Cmd::Undo(a)
        }
        Cmd::Env(mut a) => {
            match a.cmd {
                crate::env_cmd::EnvCmd::Up(ref mut up) => {
                    up.dry_run = true;
                    Cmd::Env(a)
                }
                crate::env_cmd::EnvCmd::Hook { .. } | crate::env_cmd::EnvCmd::Hooks { .. } => {
                    return Err(refuse("env hooks", "inspect the installed Git hooks instead"))
                }
                crate::env_cmd::EnvCmd::Down(_) => return Err(refuse(
                    "env down",
                    "`yonk env up --dry-run` shows the branch's ports without changing anything",
                )),
                crate::env_cmd::EnvCmd::Router(_) => Cmd::Env(a),
            }
        }
        Cmd::Headsup(mut a) => {
            match a.cmd {
                Some(crate::headsup_cmd::HeadsupCmd::Scan(ref mut s)) => s.dry_run = true,
                None => a.dry_run = true,
            }
            Cmd::Headsup(a)
        }
        Cmd::Mcp(_) => return Err(refuse("mcp", "a server has nothing to preview")),
        Cmd::Run(_) => {
            return Err(refuse(
                "run",
                "drop --dry-run to run the command; `yonk verify --list` lists affected tests without running them",
            ))
        }
        Cmd::Daemon(a) if !a.status => {
            return Err(refuse(
                "daemon",
                "`yonk daemon --status` reports the daemon without starting or stopping it",
            ))
        }
        Cmd::Queue(mut a) => {
            match &mut a.cmd {
                QueueCmd::Init(init) => {
                    init.dry_run = true;
                    Cmd::Queue(a)
                }
                QueueCmd::Status { .. }
                | QueueCmd::Stats(..)
                | QueueCmd::Wait(..)
                | QueueCmd::Recheck(..) => Cmd::Queue(a),
                QueueCmd::Run { .. } => {
                    return Err(refuse(
                        "queue run",
                        "`yonk queue run --watch-only` tests the queue and says what would \
                         land, without changing anything",
                    ))
                }
                _ => return Err(refuse(
                    "queue",
                    "`yonk queue status` shows the queue and the next batch without changing it",
                )),
            }
        }
        other => other,
    })
}

/// The flags every `yonk edit` operation shares.
fn edit_common(op: &mut crate::edit_cmd::EditOp) -> &mut crate::edit_cmd::CommonArgs {
    use crate::edit_cmd::EditOp;
    match op {
        EditOp::Replace(a) | EditOp::InsertAfter(a) | EditOp::InsertBefore(a) => &mut a.common,
        EditOp::Delete(a) => a,
        EditOp::Rename(a) => &mut a.common,
        EditOp::Patch(a) => &mut a.common,
    }
}

// --- `yonk capabilities` ----------------------------------------------------

pub fn run(args: CapabilitiesArgs) -> Result<ExitCode> {
    let doc = document(crate::extend::program());
    if args.json {
        json_out::print(&doc);
    } else {
        print!("{}", text(&doc));
    }
    Ok(ExitCode::SUCCESS)
}

/// The CLI with global flags propagated, as clap parses it.
fn built_cli(program: &Program) -> clap::Command {
    let mut cli = program.cli();
    cli.build();
    cli
}

/// Every leaf subcommand as (`space path`, command), in `--help` order.
fn leaves(cli: &clap::Command) -> Vec<(String, clap::Command)> {
    fn walk(prefix: &str, cmd: &clap::Command, out: &mut Vec<(String, clap::Command)>) {
        for sub in cmd.get_subcommands() {
            if sub.get_name() == "help" || sub.is_hide_set() {
                continue;
            }
            let name = if prefix.is_empty() {
                sub.get_name().to_string()
            } else {
                format!("{prefix} {}", sub.get_name())
            };
            // A command with its own arguments is a leaf even when it also
            // has subcommands (`yonk bench` replays; `bench compare` compares).
            let runs_itself = !sub.is_subcommand_required_set();
            if sub.has_subcommands() {
                if runs_itself {
                    out.push((name.clone(), sub.clone()));
                }
                walk(&name, sub, out);
            } else {
                out.push((name, sub.clone()));
            }
        }
    }
    let mut out = Vec::new();
    walk("", cli, &mut out);
    out
}

/// The long flags of a command, `--name` or `--name <VALUE>`.
fn flags(cmd: &clap::Command) -> Vec<String> {
    cmd.get_arguments()
        .filter(|a| !a.is_hide_set())
        .filter_map(|a| {
            let long = a.get_long()?;
            if matches!(long, "help" | "version") {
                return None;
            }
            let value = a.get_num_args().is_some_and(|n| n.takes_values()).then(|| {
                a.get_value_names()
                    .and_then(|v| v.first())
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| a.get_id().as_str().to_uppercase())
            });
            Some(match value {
                Some(v) => format!("--{long} <{v}>"),
                None => format!("--{long}"),
            })
        })
        .collect()
}

/// The `yonk/capabilities` document.
pub fn document(program: &Program) -> Value {
    let cli = built_cli(program);
    let mut commands = Vec::new();
    for (name, cmd) in leaves(&cli) {
        let Some(spec) = program.spec(&name) else {
            // Kept out of the document; the contract test fails instead.
            continue;
        };
        let usage = cmd.clone().render_usage().to_string();
        let usage = usage.trim().trim_start_matches("Usage:").trim().to_string();
        let flags = flags(&cmd);
        commands.push(json!({
            "name": name,
            "about": cmd.get_about().map(|a| a.to_string()).unwrap_or_default(),
            "usage": usage,
            "json": flags.iter().any(|f| f == "--json"),
            "flags": flags,
            "changes_files": !spec.writes.is_empty(),
            "writes": if spec.writes.is_empty() { Value::Null } else { json!(spec.writes) },
            "dry_run": spec.dry_run.as_str(),
            "dry_run_note": spec.dry_run_note,
            "exit_codes": spec.exit_codes.iter()
                .map(|(c, m)| (c.to_string(), json!(m)))
                .collect::<serde_json::Map<_, _>>(),
        }));
    }
    json_out::capabilities(env!("CARGO_PKG_VERSION"), commands, &ErrorCode::ALL)
}

/// The text form: one line per command, then the error codes.
fn text(doc: &Value) -> String {
    let mut out = String::from("Commands (dry-run mode, exit codes); `--json` for details:\n");
    for c in doc["commands"].as_array().into_iter().flatten() {
        let codes: Vec<String> = c["exit_codes"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or_default()))
            .collect();
        out.push_str(&format!(
            "  yonk {:<14} {:<8} {}\n",
            c["name"].as_str().unwrap_or_default(),
            c["dry_run"].as_str().unwrap_or_default(),
            codes.join("; ")
        ));
    }
    out.push_str("Error codes (with --json, a `yonk/error` document on stdout):\n");
    for e in doc["error_codes"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "  {:<20} {}{}\n",
            e["code"].as_str().unwrap_or_default(),
            if e["retryable"] == json!(true) {
                "(retryable) "
            } else {
                ""
            },
            e["next_step"].as_str().unwrap_or_default()
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::path::PathBuf;

    /// The command that rewrites the capabilities snapshot (the same one that
    /// regenerates the agent docs after a subcommand change).
    const REGENERATE: &str = "UPDATE_AGENT_DOCS=1 cargo test -p yonk --lib agent_docs";

    fn parse(argv: &[&str]) -> crate::Cli {
        crate::Cli::try_parse_from(std::iter::once("yonk").chain(argv.iter().copied()))
            .unwrap_or_else(|e| panic!("{argv:?} does not parse: {e}"))
    }

    #[test]
    fn the_queue_commands_are_all_of_them_and_no_others() {
        let queue = |specs: &[CommandSpec]| {
            let names = specs.iter().map(|s| s.name);
            names
                .filter(|n| n.starts_with("queue "))
                .collect::<Vec<_>>()
        };
        assert!(QUEUE_COMMANDS.len() > 5);
        assert_eq!(queue(QUEUE_COMMANDS).len(), QUEUE_COMMANDS.len());
        assert_eq!(queue(QUEUE_COMMANDS), queue(COMMANDS));
    }

    /// Every command in the CLI has a contract entry, accepts `--dry-run`,
    /// and `--dry-run` routes as its entry says. A new subcommand without an
    /// entry (or one that skips `--dry-run`) fails here.
    #[test]
    fn every_subcommand_has_a_contract_and_a_dry_run() {
        let cli = built_cli(&Program::YONK);
        let names: Vec<String> = leaves(&cli).into_iter().map(|(n, _)| n).collect();
        for (name, cmd) in leaves(&cli) {
            let spec = spec(&name)
                .unwrap_or_else(|| panic!("`yonk {name}` has no entry in capabilities::COMMANDS"));
            assert!(
                cmd.get_arguments().any(|a| a.get_long() == Some("dry-run")),
                "`yonk {name}` does not accept --dry-run"
            );
            assert!(spec.example.join(" ").starts_with(&name), "{name}");
            assert_eq!(
                spec.writes.is_empty(),
                spec.dry_run == DryRun::NoOp,
                "`yonk {name}`: a command that writes must preview or refuse, \
                 and a read-only one is a no-op"
            );
            assert!(spec.exit_codes.iter().any(|(c, _)| *c == 0), "{name}");

            // Without --dry-run nothing changes; with it, the routing matches.
            assert!(apply_dry_run(parse(spec.example).command, false).is_ok());
            // After a `--` (`yonk run -- <command>`), a trailing `--dry-run`
            // belongs to the wrapped command, so only the leading form applies.
            let wraps = spec.example.contains(&"--");
            for argv in [
                [&["--dry-run"], spec.example].concat(),
                [spec.example, &["--dry-run"]].concat(),
            ] {
                if wraps && argv[0] != "--dry-run" {
                    continue;
                }
                let cli = parse(&argv);
                assert!(cli.dry_run, "{argv:?}");
                let routed = apply_dry_run(cli.command, true);
                match spec.dry_run {
                    DryRun::Refused => {
                        let err = routed.err().unwrap_or_else(|| panic!("{argv:?} ran"));
                        assert_eq!(classify(&err), ErrorCode::DryRunUnsupported);
                    }
                    DryRun::NoOp => assert!(routed.is_ok(), "{argv:?}"),
                    DryRun::Preview => assert!(
                        previews(&routed.unwrap_or_else(|e| panic!("{argv:?}: {e}"))),
                        "{argv:?} does not reach the command's own dry run"
                    ),
                }
            }
        }
        // And no stale entries.
        for spec in COMMANDS {
            assert!(names.iter().any(|n| n == spec.name), "stale: {}", spec.name);
        }
    }

    /// The exit codes a help text names: the numbers in a sentence, from the
    /// word "exit" or "exits" on ("Exits 0 when done, 2 on an error").
    fn codes_in(help: &str) -> Vec<u8> {
        let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
        help.split(". ")
            .flat_map(|sentence| {
                sentence
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .skip_while(|w| !["exit", "exits"].contains(&w.to_ascii_lowercase().as_str()))
                    .filter_map(|w| w.parse().ok())
            })
            .collect()
    }

    /// An agent reads the exit codes here and a person in `--help`.
    #[test]
    fn exit_codes_named_in_the_help_are_listed() {
        let cli = built_cli(&Program::YONK);
        let (mut named, mut missing) = (Vec::new(), Vec::new());
        for (name, cmd) in leaves(&cli) {
            let help = cmd.get_long_about().or(cmd.get_about());
            let codes = codes_in(&help.map(ToString::to_string).unwrap_or_default());
            // `yonk audit` also tells what `yonk audit verify` exits with.
            let sub = format!("{name} ");
            let listed: Vec<u8> = COMMANDS
                .iter()
                .filter(|s| s.name == name || s.name.starts_with(&sub))
                .flat_map(|s| s.exit_codes.iter().map(|(c, _)| *c))
                .collect();
            for code in &codes {
                if !listed.contains(code) {
                    missing.push(format!("yonk {name}: {code}"));
                }
            }
            named.push((name, codes));
        }
        assert_eq!(missing, [""; 0], "in --help, but not in the entry");
        // The help is really read.
        let of = |name: &str| named.iter().find(|(n, _)| n == name).unwrap().1.clone();
        assert_eq!(of("queue run"), [0, 2, 3, 4]);
        assert_eq!(of("queue wait"), [0, 1, 2, 3]);
    }

    /// Whether the routed command will preview instead of writing.
    fn previews(cmd: &Cmd) -> bool {
        match cmd {
            Cmd::Setup(a) => a.dry_run,
            Cmd::Queue(a) => matches!(&a.cmd, crate::queue::QueueCmd::Init(i) if i.dry_run),
            Cmd::Init(a) => a.dry_run,
            Cmd::Merge(a) => a.dry_run,
            Cmd::Conflicts(a) => a.dry_run,
            Cmd::Resolve(a) => a.dry_run,
            Cmd::Claim(a) => a.dry_run,
            Cmd::Verify(a) => a.list,
            Cmd::Refactor(a) => a.dry_run,
            Cmd::Save(a) => a.dry_run,
            Cmd::Undo(a) => a.dry_run,
            Cmd::Check(a) => a.dry_run,
            Cmd::Sync(a) => a.opts.dry_run,
            Cmd::Land(a) => a.opts.dry_run,
            Cmd::SyncPr(a) => a.dry_run,
            Cmd::Restack(a) => a.dry_run,
            Cmd::Env(a) => match &a.cmd {
                crate::env_cmd::EnvCmd::Up(up) => up.dry_run,
                crate::env_cmd::EnvCmd::Hook { .. }
                | crate::env_cmd::EnvCmd::Hooks { .. }
                | crate::env_cmd::EnvCmd::Down(_)
                | crate::env_cmd::EnvCmd::Router(_) => false,
            },
            Cmd::Headsup(a) => match &a.cmd {
                Some(crate::headsup_cmd::HeadsupCmd::Scan(s)) => s.dry_run,
                None => a.dry_run,
            },
            Cmd::Edit(a) => {
                use crate::edit_cmd::EditOp;
                match &a.op {
                    EditOp::Replace(t) | EditOp::InsertAfter(t) | EditOp::InsertBefore(t) => {
                        t.common.dry_run
                    }
                    EditOp::Delete(c) => c.dry_run,
                    EditOp::Rename(r) => r.common.dry_run,
                    EditOp::Patch(p) => p.common.dry_run,
                }
            }
            _ => false,
        }
    }

    #[test]
    fn dry_run_refuses_side_effecting_modes_of_read_only_commands() {
        for argv in [
            &["--dry-run", "who", "--sync"][..],
            &["--dry-run", "stats", "--card", "--output", "x.svg"],
            &["--dry-run", "check", "--hook", "post-merge"],
            &["--dry-run", "claim", "--auto"],
            &["--dry-run", "daemon", "--stop"],
            &["--dry-run", "explain", "--install-hooks"],
            &[
                "--dry-run",
                "refactor",
                "rename",
                "a.ts::f",
                "g",
                "--commit",
            ],
        ] {
            let cli = parse(argv);
            let err = apply_dry_run(cli.command, true).err().expect("refused");
            assert_eq!(classify(&err), ErrorCode::DryRunUnsupported, "{argv:?}");
            assert!(err.to_string().contains("drop") || err.to_string().contains("`yonk"));
        }
        let cli = parse(&["--dry-run", "daemon", "--status"]);
        assert!(apply_dry_run(cli.command, true).is_ok());
    }

    #[test]
    fn dry_run_previews_only_the_workflow_of_ci_init() {
        use crate::ci_cmd::CiCmd;
        let routed = apply_dry_run(
            parse(&["--dry-run", "ci", "init", "--workflow"]).command,
            true,
        );
        let Ok(Cmd::Ci(a)) = routed else {
            panic!("`ci init --workflow --dry-run` was refused");
        };
        assert!(matches!(a.cmd, CiCmd::Init { dry_run: true, .. }));

        let plain = apply_dry_run(parse(&["--dry-run", "ci", "init"]).command, true);
        let err = plain.err().expect("refused");
        assert_eq!(classify(&err), ErrorCode::DryRunUnsupported);
    }

    #[test]
    fn subcommand_dry_run_flags_still_work() {
        // `setup` and `init` had their own --dry-run before it went global.
        for argv in [&["setup", "--dry-run"][..], &["init", "--dry-run"]] {
            let routed = apply_dry_run(parse(argv).command, false).unwrap();
            assert!(previews(&routed), "{argv:?}");
        }
    }

    #[test]
    fn classify_known_errors() {
        use std::io::{Error, ErrorKind};
        let table: Vec<(anyhow::Error, ErrorCode)> = vec![
            (
                anyhow::Error::new(ClaimError::LockTimeout(PathBuf::from("x.lock"))),
                ErrorCode::BoardLocked,
            ),
            (
                anyhow::Error::new(ClaimError::BadTarget("".into())).context("claiming"),
                ErrorCode::InvalidArgument,
            ),
            (
                anyhow::Error::new(ClaimError::BadDuration("x".into())),
                ErrorCode::InvalidArgument,
            ),
            (
                anyhow::Error::new(ClaimError::Corrupt {
                    path: "b.json".into(),
                    source: serde_json::from_str::<Value>("{").unwrap_err(),
                }),
                ErrorCode::BoardCorrupt,
            ),
            (
                anyhow::Error::new(ClaimError::Io {
                    path: "b.json".into(),
                    source: Error::new(ErrorKind::PermissionDenied, "no"),
                }),
                ErrorCode::PermissionDenied,
            ),
            (
                anyhow::Error::new(Error::new(ErrorKind::NotFound, "gone")).context("reading a.ts"),
                ErrorCode::NotFound,
            ),
            (anyhow::Error::new(Error::other("disk full")), ErrorCode::Io),
            (
                anyhow::anyhow!("git failed").context("not inside a git repository"),
                ErrorCode::NotARepo,
            ),
            (
                anyhow::anyhow!("fatal: not a git repository (or any of the parent directories)"),
                ErrorCode::NotARepo,
            ),
            (
                anyhow::anyhow!("fatal: ambiguous argument 'nope': unknown revision"),
                ErrorCode::NotFound,
            ),
            (refuse("mcp", "nothing"), ErrorCode::DryRunUnsupported),
            (
                ContractError {
                    code: ErrorCode::Usage,
                    message: "x".into(),
                }
                .into(),
                ErrorCode::Usage,
            ),
            (anyhow::anyhow!("something odd"), ErrorCode::Failed),
        ];
        for (err, want) in table {
            assert_eq!(classify(&err), want, "{err:#}");
        }
    }

    #[test]
    fn error_codes_are_unique_and_only_lock_waits_retry() {
        let mut seen = std::collections::BTreeSet::new();
        for c in ErrorCode::ALL {
            assert!(seen.insert(c.as_str()), "duplicate {}", c.as_str());
            assert!(!c.next_step().is_empty());
            assert_eq!(c.retryable(), c == ErrorCode::BoardLocked, "{c:?}");
        }
    }

    #[test]
    fn json_is_detected_before_the_separator_only() {
        let os = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(json_requested(os(&["yonk", "who", "--json"])));
        assert!(json_requested(os(&["yonk", "--json", "nope"])));
        assert!(!json_requested(os(&["yonk", "who"])));
        assert!(!json_requested(os(&["yonk", "merge", "--", "--json"])));
        assert!(!json_requested(os(&["--json"])), "argv[0] is the program");
    }

    /// The workflow commands agents chain (yonk-1j1a): `sync` and `land`
    /// write and preview under the global `--dry-run`; `diff` is read-only.
    /// Each is listed in the text and JSON forms.
    #[test]
    fn workflow_commands_are_registered() {
        let doc = document(&Program::YONK);
        let t = text(&doc);
        let listed: Vec<&str> = doc["commands"]
            .as_array()
            .expect("commands array")
            .iter()
            .filter_map(|c| c["name"].as_str())
            .collect();
        for (name, mode) in [
            ("sync", DryRun::Preview),
            ("land", DryRun::Preview),
            ("diff", DryRun::NoOp),
        ] {
            let s = spec(name).unwrap_or_else(|| panic!("`yonk {name}` is not registered"));
            assert_eq!(s.dry_run, mode, "{name}");
            assert!(listed.contains(&name), "{name} missing from --json");
            assert!(
                t.contains(&format!("yonk {name} ")),
                "{name} missing from text"
            );
        }
    }

    /// The per-branch environment commands (yonk-8wls): `env up` previews
    /// under the global `--dry-run`, `env down` refuses it (stopping is the
    /// whole effect) and `env router` is read-only. Each is listed in the
    /// text and JSON forms, and `--dry-run` routes as its entry says.
    #[test]
    fn env_commands_are_registered() {
        let doc = document(&Program::YONK);
        let t = text(&doc);
        let listed: Vec<&str> = doc["commands"]
            .as_array()
            .expect("commands array")
            .iter()
            .filter_map(|c| c["name"].as_str())
            .collect();
        for (name, mode, argv) in [
            ("env up", DryRun::Preview, &["--dry-run", "env", "up"][..]),
            ("env down", DryRun::Refused, &["--dry-run", "env", "down"]),
            (
                "env router",
                DryRun::NoOp,
                &["--dry-run", "env", "router", "--list"],
            ),
        ] {
            let s = spec(name).unwrap_or_else(|| panic!("`yonk {name}` is not registered"));
            assert_eq!(s.dry_run, mode, "{name}");
            assert!(listed.contains(&name), "{name} missing from --json");
            assert!(
                t.contains(&format!("yonk {name} ")),
                "{name} missing from text"
            );
            let routed = apply_dry_run(parse(argv).command, true);
            match mode {
                DryRun::Preview => assert!(previews(&routed.expect("routed")), "{name}"),
                DryRun::Refused => assert_eq!(
                    classify(&routed.err().expect("refused")),
                    ErrorCode::DryRunUnsupported,
                    "{name}"
                ),
                DryRun::NoOp => assert!(routed.is_ok(), "{name}"),
            }
        }
    }

    #[test]
    fn text_form_lists_every_command_and_error_code() {
        let doc = document(&Program::YONK);
        let t = text(&doc);
        for spec in COMMANDS {
            assert!(t.contains(&format!("yonk {}", spec.name)), "{}", spec.name);
        }
        for c in ErrorCode::ALL {
            assert!(t.contains(c.as_str()), "{}", c.as_str());
        }
    }

    fn snapshot_path() -> PathBuf {
        crate::test_support::manifest_dir().join("tests/fixtures/capabilities.json")
    }

    /// Snapshot of `yonk capabilities --json` (pretty, version masked).
    /// Named `agent_docs_*` so the agent-docs regeneration command, which
    /// every subcommand change already needs, rewrites it too.
    #[test]
    fn agent_docs_capabilities_snapshot() {
        let mut doc = document(&Program::YONK);
        assert_eq!(doc["schema"], json!("yonk/capabilities"));
        assert_eq!(doc["schema_version"], json!(json_out::SCHEMA_VERSION));
        assert_eq!(doc["yonk_version"], json!(env!("CARGO_PKG_VERSION")));
        doc["yonk_version"] = json!("<version>");
        let got = serde_json::to_string_pretty(&doc).unwrap() + "\n";
        let path = snapshot_path();
        if std::env::var_os("UPDATE_AGENT_DOCS").is_some() {
            std::fs::write(&path, &got).unwrap();
        }
        let want = std::fs::read_to_string(&path).unwrap_or_default();
        if got != want {
            let line = got
                .lines()
                .zip(want.lines())
                .position(|(a, b)| a != b)
                .unwrap_or_else(|| got.lines().count().min(want.lines().count()));
            panic!(
                "{} is out of date with the CLI (first difference at line {}).\n\
                 Regenerate it in one step:\n\n    {REGENERATE}\n",
                path.display(),
                line + 1
            );
        }
        // Every command is present, and the printed document is one line.
        let listed = doc["commands"].as_array().unwrap().len();
        assert_eq!(listed, COMMANDS.len());
        assert!(!document(&Program::YONK).to_string().contains('\n'));
    }
}
