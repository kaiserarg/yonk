//! `yonk merge`: the git merge driver entry point (`yonk merge --marker-size %L %O %A %B %P`).
//!
//! Conflicts are written in git's `merge.conflictStyle` (merge, diff3 or
//! zdiff3) with markers of the length git passes as `%L` (the
//! `conflict-marker-size` attribute). git hands a merge driver `%L` but not
//! the conflict style, so the style is read from `git config` when a conflict
//! is actually written, unless `--conflict-style` names it. Clean merges never
//! spawn git. Line merges use histogram diff and join conflicts at xdiff's
//! `XDL_MERGE_ZEALOUS` level, as `git merge` does, so conflict hunks are
//! grouped as `git merge` groups them.
//!
//! The driver must never fail on these settings: git would then keep OURS
//! unchanged as the "merged" file. A bad marker size or style is reported on
//! stderr and the default used instead.
//!
//! Whose new changelog entries go first where both sides added some is
//! learned from the repo's past merges, or set with `git config
//! merge.yonk.changelogOrder` ([`crate::changelog_order`]).
//!
//! A value bumped on both sides of a structured file (a dependency in
//! `package.json`, a package in `Cargo.lock`, a pin, a `rev:`) takes the
//! higher version under `git config merge.yonk.bumps higher` (the default);
//! `conflict` keeps the conflict. Every bump taken is printed on stderr
//! (`yonk: <path>: took higher <key> (<ours> vs <theirs>)`) and recorded in
//! the merge's provenance, so `yonk explain` lists it. git config is read
//! only when a merge actually resolved a bump.
//!
//! A clean git merge of a JavaScript or TypeScript file that keeps a
//! side's new import of an npm package the other side removed from
//! `package.json` puts the import's lines in a conflict and says why on
//! stderr (bead yonk-jmjg): the `package.json` files are read from the
//! merge's commits, since git hands a driver one file at a time.
//!
//! A conflicted git merge (repo path given, OURS overwritten) also gets a
//! conflict packet at `.git/yonk/conflicts/<path>.json` (`yonk conflicts`),
//! and each opening marker of a conflict in an entity names the entity and
//! that packet (loose lines keep git's plain markers):
//! `<<<<<<< ours (yonk: total, .git/yonk/conflicts/src/app.py.json)`. The
//! annotation depends only on the merge's inputs, never on whether the
//! packet could be written, and only marker lines change.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{Context, Result};
use clap::Args;
use yonk_core::checks::crossfile_conflicts::{self, Link, RunLog};
use yonk_core::checks::npm_deps;
use yonk_core::checks::{self, FileVersions, FindingKind};
use yonk_core::line::{self, ConflictStyle};
use yonk_core::merge::{merge_files_traced, FallbackReason, MergeReport, MergeStrategy};
use yonk_core::packet::{self, PacketInput};
use yonk_core::provenance::{self, Decision, EntityProvenance, Trace};
use yonk_core::structured::bump::{BumpPolicy, ResolvedBump, Side};
use yonk_core::structured::changelog::with_side_order;
use yonk_core::structured::with_bump_policy;
use yonk_core::{Language, MergeError, MergeOptions, MergeOutcome};

use crate::bench::replay::REJECTIONS_ENV;
use crate::{conflicts_cmd, explain, json_out, stats_cmd};

/// The line diff `git merge` runs: `merge-ort` (git's default strategy)
/// hardcodes histogram, whatever `diff.algorithm` says. A merge driver
/// replaces exactly that merge, so its line merges use the same diff, or
/// files `git merge` merges cleanly could conflict under Yonk.
const GIT_MERGE_DIFF: line::DiffAlgorithm = line::DiffAlgorithm::Histogram;

/// The merge level `git merge` runs: `ll_merge` asks xdiff for
/// `XDL_MERGE_ZEALOUS`, while `git merge-file` uses `XDL_MERGE_ZEALOUS_ALNUM`.
/// Clean vs conflict is the same either way; this only changes how
/// neighbouring conflicts are grouped.
const GIT_MERGE_LEVEL: line::MergeLevel = line::MergeLevel::Zealous;

#[derive(Args, Debug)]
pub struct MergeArgs {
    base: PathBuf,
    ours: PathBuf,
    theirs: PathBuf,
    /// Path of the file in the repo (git's %P), used for language detection.
    path: Option<PathBuf>,
    /// Write the merge result here instead of overwriting OURS (for jj's `$output`).
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Length of the conflict markers (git's %L); 0 or an invalid value means 7.
    #[arg(long, value_name = "N", allow_hyphen_values = true)]
    marker_size: Option<String>,
    /// Conflict style: merge, diff3 or zdiff3. Default: git's
    /// `merge.conflictStyle`, or diff3 with `--output` (jj, whose marker
    /// parser needs the `|||||||` base section).
    #[arg(long, value_name = "STYLE")]
    conflict_style: Option<String>,
    /// Print a `yonk/merge` JSON report on stdout (see docs/EMBEDDING.md).
    #[arg(long)]
    json: bool,
    /// Set by the global `--dry-run` (`capabilities::apply_dry_run`): merge
    /// in memory and report, but write no file and no stats.
    #[arg(skip)]
    pub(crate) dry_run: bool,
}

pub fn run(args: MergeArgs) -> Result<ExitCode> {
    let read =
        |p: &Path| std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()));
    let (b, o, t) = (read(&args.base)?, read(&args.ours)?, read(&args.theirs)?);
    let logical = args.path.as_deref().unwrap_or(&args.ours);
    // Replay refactors the other side recorded (`Yonk-Refactor:` trailers)
    // onto this side's code before merging; `None` keeps the originals.
    let (b, o, t) = match crate::refactor_replay::prepare(logical, &b, &o, &t) {
        Some(p) => (p.base, p.ours, p.theirs),
        None => (b, o, t),
    };
    let dest = args.output.as_deref().unwrap_or(&args.ours);

    let marker_size = args.marker_size.as_deref().map_or(0, parse_marker_size);
    let explicit = args.conflict_style.as_deref().map(|s| {
        parse_style(s).unwrap_or_else(|| {
            eprintln!("yonk merge: unknown conflict style {s:?}, using merge");
            ConflictStyle::Merge
        })
    });
    let mut policy = BumpPolicy::Higher;
    // Whose new changelog entries go first, learned from the repo's past
    // merges when it matters (bead yonk-qb11); git runs a driver at the top
    // of the work tree.
    let order =
        crate::changelog_order::driver_order(Path::new("."), args.path.as_deref(), &b, &o, &t);
    let merge = |style, policy| {
        let opts = MergeOptions {
            line: line::MergeOptions {
                style,
                marker_size,
                diff_algorithm: GIT_MERGE_DIFF,
                level: GIT_MERGE_LEVEL,
            },
            ..MergeOptions::default()
        };
        let ((report, trace), bumps) = with_side_order(order, || {
            with_bump_policy(policy, || merge_one(logical, &b, &o, &t, &opts))
        });
        (report, trace, bumps)
    };
    // jj (`--output`) can only parse git-style markers that carry the base
    // section, so default to diff3 there; git's own default is merge.
    let default_style = if args.output.is_some() {
        ConflictStyle::Diff3
    } else {
        ConflictStyle::default()
    };
    let mut style = explicit.unwrap_or(default_style);
    let (mut report, mut trace, mut bumps) = merge(style, policy);
    if !bumps.is_empty() {
        // Only a resolved bump depends on the policy: ask git now.
        policy = git_bump_policy();
        if policy != BumpPolicy::Higher {
            (report, trace, bumps) = merge(style, policy);
        }
    }
    if report.outcome.conflicts() > 0 && explicit.is_none() && args.output.is_none() {
        // Only a conflict's text depends on the style: ask git now.
        style = git_conflict_style();
        if style != ConflictStyle::Merge {
            (report, trace, bumps) = merge(style, policy);
        }
    }
    report_bumps(logical, &bumps, &mut trace);
    // A git merge of a script: an added import of an npm package the
    // merged package.json no longer declares conflicts (bead yonk-jmjg).
    if let (Some(path), None) = (&args.path, &args.output) {
        let style = || explicit.unwrap_or_else(git_conflict_style);
        npm_dependency_breaks(path, [&b, &o, &t], &mut report, marker_size, style);
    }
    // A git merge: link this file to entities other files of the same merge
    // leave in conflict (bead yonk-slg.60); may restore git's conflict.
    let mut kept_for_link = false;
    if let (Some(path), None, false) = (&args.path, &args.output, args.dry_run) {
        claim_run_log();
        let versions = [b.as_str(), o.as_str(), t.as_str()];
        let style = || explicit.unwrap_or_else(git_conflict_style);
        kept_for_link = cross_file_links(path, versions, &mut report, marker_size, style);
    }
    let text = report.outcome.text();
    if args.dry_run {
        if args.json {
            let versions = [b.as_str(), o.as_str(), t.as_str(), text];
            let conflicts = report.outcome.conflicts();
            json_out::print_merge(logical, dest, versions, conflicts, report.strategy, true);
        } else {
            let result = match report.outcome.conflicts() {
                0 => "clean".to_string(),
                n => format!("{n} conflict(s)"),
            };
            println!("dry run: would write {} ({result})", dest.display());
        }
        return Ok(exit_code(&report.outcome));
    }
    // A git merge that conflicts: name each conflict's entity and its
    // packet in the opening markers (bead yonk-dff.25).
    let (text, core_packet): (Cow<'_, str>, _) = match (&args.path, &args.output) {
        (Some(path), None) if report.outcome.conflicts() > 0 => {
            annotate(path, [&b, &o, &t, text], marker_size)
        }
        _ => (Cow::Borrowed(text), None),
    };
    // A conflicted git merge records its conflicted entities for the files
    // merged after it, and reports the earlier ones that use them (bead
    // yonk-slg.60). A file that kept git's conflict only for such a link
    // records nothing, as before.
    if let (Some(path), None, false) = (&args.path, &args.output, kept_for_link) {
        if report.outcome.conflicts() > 0 {
            let names = conflicted_names(&report, &trace, core_packet.as_ref());
            record_conflicts(path, names);
        }
    }
    let text = text.as_ref();
    std::fs::write(dest, text).with_context(|| format!("writing {}", dest.display()))?;
    // The conflict count of git's own line merge does not depend on the style.
    let line_conflicts = || {
        let opts = line::MergeOptions {
            diff_algorithm: GIT_MERGE_DIFF,
            level: GIT_MERGE_LEVEL,
            ..Default::default()
        };
        line::merge_lines_with_options(&b, &o, &t, &Default::default(), &opts).conflicts
    };
    stats_cmd::record_merge(logical, &report, line_conflicts);
    // Conflict packets (`yonk conflicts`): only for a git merge (the repo
    // path given, OURS overwritten). Runs after the result is written and
    // can neither fail the merge nor change its text or exit code.
    if let (Some(path), None) = (&args.path, &args.output) {
        let conflicted = report.outcome.conflicts() > 0;
        let result = conflicts_cmd::MergeResult {
            base: &b,
            ours: &o,
            theirs: &t,
            merged: text,
            core: core_packet,
        };
        conflicts_cmd::after_merge(path, result, conflicted, &trace, marker_size);
    }
    explain::record_merge(logical, &report, trace, o == b);
    log_rejection(logical, &report);
    if args.json {
        let versions = [b.as_str(), o.as_str(), t.as_str(), text];
        json_out::print_merge(
            logical,
            dest,
            versions,
            report.outcome.conflicts(),
            report.strategy,
            false,
        );
    } else if report.breaks > 0 && report.outcome.conflicts() == 0 {
        warn_breaks(logical, [&b, &o, &t, text]);
    } else if let Some(line) = config_clash_warning(logical, &report) {
        eprintln!("{line}");
    }
    if report.outcome.conflicts() > 0 {
        if let Some(hint) = lockfile_hint(logical) {
            eprintln!("{hint}");
        }
    }
    Ok(exit_code(&report.outcome))
}

/// The conflicted merge result of repo path `path` with the opening marker
/// of each conflict in an entity naming it and the file's conflict packet
/// (`packet::annotate_entity_markers`), and the yonk-core packet built for it,
/// which `conflicts_cmd::after_merge` writes into the packet file (so each
/// version is parsed once). Outside a git repository, or for a path that
/// would leave the packet directory, the text is returned unchanged and no
/// packet is built.
fn annotate<'a>(
    path: &Path,
    versions: [&'a str; 4],
    marker_size: usize,
) -> (Cow<'a, str>, Option<packet::Packet>) {
    let [base, ours, theirs, merged] = versions;
    let Some(shown) = packet_display(path) else {
        return (Cow::Borrowed(merged), None);
    };
    let rel = path.to_string_lossy();
    let input = PacketInput {
        path: &rel,
        base,
        ours,
        theirs,
        merged,
        marker_size,
    };
    let built = packet::build(&input, packet::Intent::default());
    // Only blocks tied to an entity are annotated: a file merged line by
    // line (no entity parser, or loose top-level lines) keeps exactly the
    // markers `git merge` writes.
    if built.conflicts.iter().all(|c| c.entity.is_none()) {
        return (Cow::Borrowed(merged), Some(built));
    }
    // The packet is read in place (no copy) and then moved on to
    // `conflicts_cmd::after_merge`, which writes it: one build per merge.
    let text = packet::annotate_entity_markers(merged, &built, &shown);
    (Cow::Owned(text), Some(built))
}

/// Where the packet of repo path `path` is written, as shown in a marker:
/// relative to the current directory (the top of the work tree, where git
/// runs a merge driver) when it is under it, with `/` separators. `None`
/// when there is no git directory or the path would leave the packet
/// directory (then no packet is written either).
fn packet_display(path: &Path) -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    let git_dir_env = std::env::var_os("GIT_DIR").map(PathBuf::from);
    let git_dir = provenance::find_git_dir(&cwd, git_dir_env.as_deref())?;
    let rel = path.to_str()?;
    let file = packet::packet_file(&git_dir, rel)?;
    let shown = file.strip_prefix(&cwd).unwrap_or(&file);
    Some(shown.to_string_lossy().replace('\\', "/"))
}

/// Say on stderr, which git shows, which bumps the merge resolved by taking
/// the higher version, and add each to the trace as a `bump` entry so the
/// provenance note (`yonk explain`) lists it.
fn report_bumps(path: &Path, bumps: &[ResolvedBump], trace: &mut Trace) {
    if bumps.is_empty() {
        return;
    }
    let shown = path.to_string_lossy().replace('\\', "/");
    for b in bumps {
        eprintln!("{}", bump_line(&shown, b));
        let taken = |side, v: &str| {
            if b.taken == side {
                format!("{v} (higher, taken)")
            } else {
                v.to_owned()
            }
        };
        trace.entities.push(EntityProvenance {
            kind: "bump".to_owned(),
            name: b.key.clone(),
            decision: Decision::Combined,
            ours: taken(Side::Ours, &b.ours),
            theirs: taken(Side::Theirs, &b.theirs),
        });
    }
}

/// `yonk: <path>: took higher <key> (<ours> vs <theirs>)`.
fn bump_line(path: &str, b: &ResolvedBump) -> String {
    format!(
        "yonk: {path}: took higher {} ({} vs {})",
        b.key, b.ours, b.theirs
    )
}

/// For a lockfile left with conflict markers: point at `yonk lock fix`,
/// which prints the command that regenerates it (bead yonk-1wbu), since
/// hand-editing lockfile markers is the wrong fix. `None` for other files.
fn lockfile_hint(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    if !crate::lock_cmd::is_lockfile(name) {
        return None;
    }
    let shown = path.to_string_lossy().replace('\\', "/");
    Some(format!(
        "yonk merge: {shown}: lockfile conflict; regenerate it instead of editing the markers: \
         `yonk lock fix {}` prints the command",
        crate::lock_cmd::shell_quote(&shown)
    ))
}

/// 0 when clean, 1 when conflict markers remain (git's merge-driver contract).
fn exit_code(outcome: &MergeOutcome) -> ExitCode {
    match outcome {
        MergeOutcome::Clean(_) => ExitCode::SUCCESS,
        MergeOutcome::Conflict { .. } => ExitCode::from(1),
    }
}

/// A clean merge that keeps git's result although it breaks a reference
/// (one side deleted a definition the other side's new code still uses,
/// bead yonk-7f1z, where no rule forces a conflict: a new call, member read
/// or value read conflicts instead, beads yonk-pxp6, yonk-1a81 and
/// yonk-7l79): never worse than git, so not a
/// conflict, but said on stderr, which git shows, so the break is not merged
/// silently. Only runs when the merge counted a break, so a plain merge
/// parses nothing more.
fn warn_breaks(path: &Path, versions: [&str; 4]) {
    let Some(lang) = Language::from_path(path) else {
        return;
    };
    let [base, ours, theirs, merged] = versions;
    let breaks: Vec<_> = checks::check(lang, base, ours, theirs, merged)
        .into_iter()
        .filter(|f| f.kind != FindingKind::BothEdited)
        .collect();
    if breaks.is_empty() {
        return;
    }
    let path = path.display();
    eprintln!("yonk merge: {path}: merged cleanly, as git does, but the result may be broken:");
    for f in &breaks {
        eprintln!("  {}: {}", f.kind.label(), f.message);
    }
    eprintln!("  review it, or run `yonk check` after the merge");
}

/// For a config file whose key-level merge found a key both sides changed
/// differently while git's line merge was clean (`MergeReport::config_clash`,
/// bead yonk-xb7k): Yonk keeps git's result, never worse than git, but says
/// on stderr, which git shows, which key to review. `None` otherwise.
fn config_clash_warning(path: &Path, report: &MergeReport) -> Option<String> {
    let key = report.config_clash.as_deref()?;
    if report.outcome.conflicts() > 0 {
        return None;
    }
    let shown = path.to_string_lossy().replace('\\', "/");
    let what = if key.is_empty() {
        "a key".to_owned()
    } else {
        format!("`{key}`")
    };
    Some(format!(
        "yonk merge: {shown}: merged cleanly, as git does, but both sides changed {what} \
         differently; review it"
    ))
}

/// The file of the current merge's [`RunLog`]: `.git/yonk/merge-run` in
/// the work tree's git dir, and the merge's key. `None` outside a git merge:
/// no git dir, or no `GITHEAD_<commit>` variable (git sets one for each
/// commit `git merge` merges), so a lone driver run never links files.
fn merge_run() -> Option<(PathBuf, String)> {
    let mut heads: Vec<String> = std::env::vars_os()
        .filter_map(|(k, v)| {
            let k = k.to_str()?;
            k.starts_with("GITHEAD_")
                .then(|| format!("{k}={}", v.to_string_lossy()))
        })
        .collect();
    if heads.is_empty() {
        return None;
    }
    heads.sort();
    let cwd = std::env::current_dir().ok()?;
    let git_dir_env = std::env::var_os("GIT_DIR").map(PathBuf::from);
    let git_dir = provenance::find_git_dir(&cwd, git_dir_env.as_deref())?;
    let common_env = std::env::var_os("GIT_COMMON_DIR").map(PathBuf::from);
    let common = yonk_core::stats::find_git_common_dir(&cwd, common_env.as_deref(), Some(&git_dir))
        .unwrap_or_else(|| git_dir.clone());
    let head = provenance::read_head(&git_dir, &common).unwrap_or_default();
    // The git process running the drivers, where it can be found: tells a
    // re-run of the same merge (after `git merge --abort`) from the first.
    // Off Linux, the index lock git holds for the run (bead yonk-58bj).
    let git_run = git_process_id()
        .map(|p| format!(" pid={p}"))
        .or_else(|| index_lock_stamp(&git_dir).map(|s| format!(" lock={s}")))
        .unwrap_or_default();
    let key = format!("{head} {}{git_run}", heads.join(" "));
    // Compare as the log stores it.
    let key = key.replace(['\t', '\n', '\r'], " ");
    Some((git_dir.join("yonk").join("merge-run"), key))
}

/// The id of the git process that runs this driver: the parent, or the
/// parent's parent when git started the driver through `sh -c`. Linux only
/// (`/proc`); `None` elsewhere.
fn git_process_id() -> Option<u32> {
    #[cfg(unix)]
    {
        let parent = std::os::unix::process::parent_id();
        let stat = std::fs::read_to_string(format!("/proc/{parent}/stat")).ok()?;
        // `pid (comm) state ppid ...`; comm may hold spaces, so split after ')'.
        let (head, rest) = stat.rsplit_once(')')?;
        let comm = head.split_once('(')?.1;
        if comm.starts_with("git") {
            return Some(parent);
        }
        rest.split_whitespace().nth(1)?.parse().ok()
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// When the index lock git holds through a merge run was made, in
/// nanoseconds since the epoch (bead yonk-58bj). Git creates
/// `<index>.lock` before it merges and writes it only after every driver
/// has run, so the stamp is the same for all drivers of one run and new for
/// the next run of the same merge. It stands in for git's pid where
/// [`git_process_id`] finds none. `$GIT_INDEX_FILE` names the index when
/// set; `None` without a lock or a modification time.
fn index_lock_stamp(git_dir: &Path) -> Option<u128> {
    let index = std::env::var_os("GIT_INDEX_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| git_dir.join("index"));
    let mut lock = index.into_os_string();
    lock.push(".lock");
    file_stamp(Path::new(&lock))
}

/// `file`'s modification time in nanoseconds since the epoch, if it has one.
fn file_stamp(file: &Path) -> Option<u128> {
    let modified = std::fs::metadata(file).ok()?.modified().ok()?;
    Some(
        modified
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos(),
    )
}

/// Claim the cross-file record for this git run (bead yonk-jqn7): a
/// record whose key is not this run's (another merge, or an aborted run of
/// the same merge, told apart by git's pid or index lock in the key) is
/// replaced by an empty one, on every driver run of a git merge, code file
/// or not. Without it a re-run that records nothing (Yonk drives no code file, or none
/// conflicts) would leave the aborted run's links for `yonk conflicts`.
/// Best effort; no record yet means nothing to claim.
fn claim_run_log() {
    let Some((file, key)) = merge_run() else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(&file) else {
        return;
    };
    if !record_is_current(&text, &key) {
        save_run_log(
            &file,
            &RunLog {
                key,
                ..RunLog::default()
            },
        );
    }
}

/// Whether the record `text` belongs to the run keyed `key`.
fn record_is_current(text: &str, key: &str) -> bool {
    RunLog::parse(text).is_some_and(|l| l.key == key)
}

/// The current merge's [`RunLog`] and its file, for the code file at repo
/// path `rel` (`/` separators). `None` outside a git merge, or for a file
/// the cross-file rule skips (`crossfile_conflicts::is_code_path`: a
/// changelog's prose naming an entity is no use of it, bead yonk-d6fw). A
/// missing or unreadable log, or one of an earlier merge, starts afresh.
fn run_log_for(rel: &str) -> Option<(PathBuf, RunLog)> {
    if !crossfile_conflicts::is_code_path(rel) {
        return None;
    }
    let (file, key) = merge_run()?;
    let log = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| RunLog::parse(&t))
        .filter(|l| l.key == key)
        .unwrap_or_else(|| RunLog {
            key,
            ..RunLog::default()
        });
    Some((file, log))
}

/// Write `log` back to `file`; best effort, a failure is noted on stderr.
fn save_run_log(file: &Path, log: &RunLog) {
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(file, log.render()) {
        eprintln!("yonk merge: could not record cross-file conflicts: {e}");
    }
}

/// The names of the entities a conflicted merge leaves in conflict, for the
/// cross-file record: the entity merge's conflicted entities (its trace),
/// and, for a file that fell back to the line merge, the entities its
/// conflict blocks fall in, as the conflict packet attributes them (bead
/// yonk-h25e). A line merge has no trace entries, so without the packet
/// such a file's conflicts would link no user. Imports and loose lines name
/// no entity a use could spell. A file with no packet (no git dir) names
/// only what the trace has. A file whose versions do not all parse (a
/// `ParseError` fallback) is named from the versions that do (bead
/// yonk-lyo6); only when none parses are its blocks all loose.
fn conflicted_names(
    report: &MergeReport,
    trace: &Trace,
    packet: Option<&packet::Packet>,
) -> Vec<String> {
    let mut names: Vec<String> = trace
        .entities
        .iter()
        .filter(|e| e.decision == Decision::Conflict && e.kind != "import")
        .map(|e| e.name.clone())
        .collect();
    if let (MergeStrategy::Line(_), Some(packet)) = (report.strategy, packet) {
        let attributed = packet
            .conflicts
            .iter()
            .filter(|c| c.kind != "import")
            .filter_map(|c| c.entity.as_ref());
        for name in attributed {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
    }
    names
}

/// The conflicted side of the cross-file links (bead yonk-slg.60, rule in
/// `checks::crossfile_conflicts`): record `names`, the entities repo path
/// `path` leaves in conflict ([`conflicted_names`]), so a file merged later
/// whose new code uses one keeps git's conflict, and report the files
/// merged earlier whose new code uses one. Every link found is kept in the
/// log ([`Link`]), so `yonk conflicts` lists the linked file next to the
/// conflict (bead yonk-0hko). Best effort: an I/O error changes nothing.
fn record_conflicts(path: &Path, names: Vec<String>) {
    let rel = path.to_string_lossy().replace('\\', "/");
    if names.is_empty() {
        return;
    }
    let Some((file, mut log)) = run_log_for(&rel) else {
        return;
    };
    let users: Vec<Link> = log
        .clean_users_of(&rel, &names)
        .into_iter()
        .map(|(clean, name)| {
            eprintln!(
                "yonk merge: {clean}: merged cleanly, but its new code uses `{name}`, \
                 which conflicts in {rel}; review it when you resolve {rel}"
            );
            Link {
                path: clean.to_owned(),
                conflict: rel.clone(),
                entity: name.to_owned(),
                kept_conflict: false,
            }
        })
        .collect();
    // Kept for `yonk conflicts`, which lists them next to this file.
    let mut changed = false;
    for link in users {
        changed |= log.add_link(link);
    }
    let before = log.conflicts.len();
    for name in names {
        if !log.conflicts.iter().any(|(p, n)| *p == rel && *n == name) {
            log.conflicts.push((rel.clone(), name));
        }
    }
    if changed || log.conflicts.len() != before {
        save_run_log(&file, &log);
    }
}

/// The clean side of the cross-file links (bead yonk-slg.60, rule in
/// `checks::crossfile_conflicts`). A clean file whose sides' added lines
/// use an entity another file left in conflict keeps git's line-merge
/// conflict when git conflicts it, and is reported on stderr otherwise. A
/// file Yonk merged cleanly where git conflicts is recorded so a later
/// conflict can report it ([`record_conflicts`]). Best effort: any I/O
/// error leaves the merge as it is, and only a conflict git itself writes
/// is ever added. Only code files take part
/// (`crossfile_conflicts::is_code_path`): docs and changelogs are skipped.
/// Every link found is also kept in the log ([`Link`]), so `yonk conflicts`
/// lists the linked file next to the conflict (bead yonk-0hko). `true` when
/// it kept git's conflict; a conflicted `report` is left to
/// [`record_conflicts`].
fn cross_file_links(
    path: &Path,
    versions: [&str; 3],
    report: &mut MergeReport,
    marker_size: usize,
    style: impl FnOnce() -> ConflictStyle,
) -> bool {
    if report.outcome.conflicts() > 0 {
        return false;
    }
    let rel = path.to_string_lossy().replace('\\', "/");
    let [b, o, t] = versions;
    // Cheap checks first: most clean merges add no names at all.
    if !crossfile_conflicts::is_code_path(&rel) {
        return false;
    }
    let used = crossfile_conflicts::added_by_either(b, o, t);
    if used.is_empty() {
        return false;
    }
    let Some((file, mut log)) = run_log_for(&rel) else {
        return false;
    };
    let git_merge = |style| {
        let opts = line::MergeOptions {
            style,
            marker_size,
            diff_algorithm: GIT_MERGE_DIFF,
            level: GIT_MERGE_LEVEL,
        };
        line::merge_lines_with_options(b, o, t, &Default::default(), &opts)
    };
    // Git's merge-style line merge, when run here, so the kept conflict
    // below reuses it instead of merging again.
    let mut merged_once = None;
    let kept_conflict = git_conflicts(report, || {
        let lm = git_merge(ConflictStyle::Merge);
        let n = lm.conflicts;
        merged_once = Some(lm);
        n
    });
    // Whether `report` became git's conflict for a link.
    let mut kept = false;
    let changed = if let Some((other, name)) = log.conflict_used_by(&rel, &used) {
        let (other, name) = (other.to_owned(), name.to_owned());
        if kept_conflict {
            kept = true;
            let merged = match (style(), merged_once) {
                (ConflictStyle::Merge, Some(lm)) => lm,
                (style, _) => git_merge(style),
            };
            eprintln!(
                "yonk merge: {rel}: kept git's conflict: its new code uses `{name}`, \
                 which conflicts in {other}"
            );
            *report = MergeReport {
                outcome: MergeOutcome::Conflict {
                    merged: merged.text,
                    conflicts: merged.conflicts.max(1),
                },
                strategy: MergeStrategy::Line(FallbackReason::Ambiguous),
                entities: None,
                import_sets: 0,
                line_conflicts: Some(merged.conflicts),
                breaks: 0,
                refused_clean: false,
                config_clash: None,
            };
        } else {
            eprintln!(
                "yonk merge: {rel}: merged cleanly, as git does, but its new code uses \
                 `{name}`, which conflicts in {other}; review it when you resolve {other}"
            );
        }
        // Kept for `yonk conflicts`, which lists this file next to
        // `other`'s conflict (bead yonk-0hko).
        log.add_link(Link {
            path: rel,
            conflict: other,
            entity: name,
            kept_conflict,
        })
    } else {
        if !kept_conflict {
            return false;
        }
        log.clean.retain(|(p, _)| *p != rel);
        log.clean.push((rel, used.into_iter().collect()));
        true
    };
    if changed {
        save_run_log(&file, &log);
    }
    kept
}

/// The cross-file npm dependency break at merge time (bead yonk-jmjg; the
/// rule is `checks::npm_deps`, which `yonk check` also runs). A clean
/// merge of the JavaScript or TypeScript file at repo path `path` that
/// keeps a side's new import of a package which no `package.json` above
/// the file declares after the merge (the other side removed it) gets the
/// import's lines put in a conflict, and the finding on stderr. git hands
/// a driver one file, so the `package.json` files are read from the
/// merge's commits (HEAD, the merged head, their merge base) in one
/// `git cat-file --batch`, and merged here; an unchanged one that still
/// declares the package (a workspace root) keeps the merge clean.
///
/// Only a `git merge` (one `GITHEAD_<commit>` variable) whose sides add a
/// line that looks like an import is looked at, so most merges spawn no
/// git. When the manifests cannot be read or the file cannot be analyzed,
/// a clean entity merge gives way to git's line merge: never a crash, and
/// never a clean entity merge that was not checked.
fn npm_dependency_breaks(
    path: &Path,
    versions: [&str; 3],
    report: &mut MergeReport,
    marker_size: usize,
    style: impl FnOnce() -> ConflictStyle,
) {
    if report.outcome.conflicts() > 0 {
        return;
    }
    let rel = path.to_string_lossy().replace('\\', "/");
    let [b, o, t] = versions;
    if !npm_deps::may_add_package_import(&rel, b, o, t) {
        return;
    }
    let Some(theirs) = merge_head() else {
        return;
    };
    let found = read_manifests(&rel, &theirs).ok().and_then(|manifests| {
        let merged: Vec<String> = manifests
            .iter()
            .map(|(_, [mb, mo, mt])| merged_manifest(mb, mo, mt))
            .collect();
        let files: Vec<FileVersions> = manifests
            .iter()
            .zip(&merged)
            .map(|((p, [mb, mo, mt]), m)| FileVersions {
                path: p,
                base: mb,
                ours: mo,
                theirs: mt,
                merged: m,
            })
            .collect();
        let script = FileVersions {
            path: &rel,
            base: b,
            ours: o,
            theirs: t,
            merged: report.outcome.text(),
        };
        npm_deps::script_missing_imports(&script, &files)
    });
    let Some(found) = found else {
        if matches!(report.strategy, MergeStrategy::Entity) {
            eprintln!(
                "yonk merge: {rel}: could not check its new imports against package.json; \
                 keeping git's line merge"
            );
            *report = git_line_report(versions, marker_size, style);
        }
        return;
    };
    if found.is_empty() {
        return;
    }
    for m in &found {
        eprintln!(
            "yonk merge: {rel}: {}; the import is left in conflict: keep it and declare \
             `{}` in package.json, or drop it",
            m.finding.message, m.finding.symbol
        );
    }
    let (text, blocks) =
        npm_deps::conflict_imports(report.outcome.text(), &found, style(), marker_size);
    report.outcome = MergeOutcome::Conflict {
        merged: text,
        conflicts: blocks.max(1),
    };
}

/// git's line merge of `versions` as a report, written in `style` when it
/// conflicts.
fn git_line_report(
    versions: [&str; 3],
    marker_size: usize,
    style: impl FnOnce() -> ConflictStyle,
) -> MergeReport {
    let [b, o, t] = versions;
    let run = |style| {
        let opts = line::MergeOptions {
            style,
            marker_size,
            diff_algorithm: GIT_MERGE_DIFF,
            level: GIT_MERGE_LEVEL,
        };
        line::merge_lines_with_options(b, o, t, &Default::default(), &opts)
    };
    let mut merged = run(ConflictStyle::Merge);
    if merged.conflicts > 0 {
        let style = style();
        if style != ConflictStyle::Merge {
            merged = run(style);
        }
    }
    let conflicts = merged.conflicts;
    MergeReport {
        outcome: if conflicts == 0 {
            MergeOutcome::Clean(merged.text)
        } else {
            MergeOutcome::Conflict {
                merged: merged.text,
                conflicts,
            }
        },
        strategy: MergeStrategy::Line(FallbackReason::Ambiguous),
        entities: None,
        import_sets: 0,
        line_conflicts: Some(conflicts),
        breaks: 0,
        refused_clean: false,
        config_clash: None,
    }
}

/// The commit `git merge` merges into HEAD: the one `GITHEAD_<commit>`
/// variable git sets for a driver. `None` outside a git merge, or for an
/// octopus merge.
fn merge_head() -> Option<String> {
    let mut heads = std::env::vars_os().filter_map(|(k, _)| {
        let id = k.to_str()?.strip_prefix("GITHEAD_")?.to_owned();
        let hex = matches!(id.len(), 40 | 64) && id.bytes().all(|c| c.is_ascii_hexdigit());
        hex.then_some(id)
    });
    let head = heads.next()?;
    heads.next().is_none().then_some(head)
}

/// Each `package.json` that may govern the script at `rel`
/// (`npm_deps::manifest_paths`) as `[base, ours, theirs]`, read from the
/// merge base of HEAD and `theirs`, HEAD and `theirs`; empty where a
/// version lacks it, and left out when every version does.
fn read_manifests(rel: &str, theirs: &str) -> Result<Vec<(String, [String; 3])>> {
    let paths = npm_deps::manifest_paths(rel);
    let repo = Path::new(".");
    let base = crate::gitread::git(repo, &["merge-base", "HEAD", theirs])?;
    let base = base.trim();
    if base.is_empty() || !base.bytes().all(|c| c.is_ascii_hexdigit()) {
        anyhow::bail!("no merge base");
    }
    let revs = [base, "HEAD", theirs];
    let mut out = manifest_batch(repo, paths, revs)?;
    let roots: Vec<_> = out
        .iter()
        .flat_map(|(path, versions)| {
            versions
                .iter()
                .filter_map(|text| npm_deps::Workspace::from_manifest(text))
                .map(move |workspace| (path, workspace))
        })
        .collect();
    if !roots.is_empty() {
        let mut members = std::collections::BTreeSet::new();
        for rev in revs {
            for path in crate::gitread::package_manifests(repo, rev)? {
                if !out.iter().any(|(p, _)| p == &path)
                    && roots.iter().any(|(root, w)| w.includes(root, &path))
                {
                    members.insert(path);
                }
            }
        }
        if !members.is_empty() {
            out.extend(manifest_batch(repo, members.into_iter().collect(), revs)?);
        }
    }
    Ok(out)
}

fn manifest_batch(
    repo: &Path,
    paths: Vec<String>,
    revs: [&str; 3],
) -> Result<Vec<(String, [String; 3])>> {
    if paths.iter().any(|p| p.contains(char::is_whitespace)) {
        anyhow::bail!("a path git cat-file cannot name");
    }
    let specs: Vec<String> = paths
        .iter()
        .flat_map(|p| revs.map(|rev| format!("{rev}:{p}")))
        .collect();
    let ids: Vec<&str> = specs.iter().map(String::as_str).collect();
    let mut blobs = crate::gitread::cat_blobs(repo, &ids)?;
    let mut out = Vec::new();
    for (p, specs) in paths.into_iter().zip(specs.chunks(3)) {
        let mut text = |i: usize| blobs.remove(specs[i].as_str()).flatten();
        let versions = [text(0), text(1), text(2)];
        if versions.iter().all(Option::is_none) {
            continue;
        }
        out.push((p, versions.map(Option::unwrap_or_default)));
    }
    Ok(out)
}

/// A `package.json` merged as the merge driver merges it; markers when it
/// conflicts (then `npm_deps` takes its packages as unknown).
fn merged_manifest(base: &str, ours: &str, theirs: &str) -> String {
    if ours == theirs || base == theirs {
        return ours.to_owned();
    }
    if base == ours {
        return theirs.to_owned();
    }
    let opts = MergeOptions::default();
    match yonk_core::merge_files(Path::new("package.json"), base, ours, theirs, &opts) {
        Ok(outcome) => outcome.text().to_owned(),
        Err(_) => {
            line::merge_lines_with_options(base, ours, theirs, &Default::default(), &opts.line).text
        }
    }
}

/// Whether git's line merge conflicts where `report`'s entity merge is
/// clean (only an entity merge can be). `line_conflicts` runs that line
/// merge and is called only when the entity merge did not already count its
/// conflicts; the count is kept in `report.line_conflicts`, so the stats
/// record (`stats_cmd::record_merge`) reuses it instead of merging the file
/// a second time (bead yonk-e8v9).
fn git_conflicts(report: &mut MergeReport, line_conflicts: impl FnOnce() -> usize) -> bool {
    if !matches!(report.strategy, MergeStrategy::Entity) {
        return false;
    }
    *report.line_conflicts.get_or_insert_with(line_conflicts) > 0
}

/// Entity merge, with the whole-file line merge as the fallback; also
/// which side won in each entity.
fn merge_one(path: &Path, b: &str, o: &str, t: &str, opts: &MergeOptions) -> (MergeReport, Trace) {
    let mut trace = Trace::default();
    let report = match merge_files_traced(path, b, o, t, opts, Some(&mut trace)) {
        Ok(mut report) => {
            if let MergeOutcome::Conflict { conflicts, .. } = &mut report.outcome {
                // Never report a conflicted text as clean.
                *conflicts = (*conflicts).max(1);
            }
            report
        }
        // Fallback is sacred: any entity-level failure goes to the line merge.
        Err(MergeError::NotImplemented) => {
            let merged = line::merge_lines_with_options(b, o, t, &Default::default(), &opts.line);
            let conflicts = merged.conflicts;
            let outcome = if conflicts == 0 {
                MergeOutcome::Clean(merged.text)
            } else {
                MergeOutcome::Conflict {
                    merged: merged.text,
                    conflicts,
                }
            };
            MergeReport {
                outcome,
                strategy: MergeStrategy::Line(FallbackReason::ParseError),
                entities: None,
                import_sets: 0,
                line_conflicts: Some(conflicts),
                breaks: 0,
                refused_clean: false,
                config_clash: None,
            }
        }
    };
    (report, trace)
}

/// For `yonk bench`: append `<reason>\t<path>` to the file named by
/// [`REJECTIONS_ENV`] when validation rejected this merge's clean entity
/// result. Best effort: the merge itself must never fail on it.
fn log_rejection(path: &Path, report: &MergeReport) {
    let MergeStrategy::Line(FallbackReason::InvalidResult(why)) = report.strategy else {
        return;
    };
    let Some(log) = std::env::var_os(REJECTIONS_ENV) else {
        return;
    };
    let line = format!("{}\t{}\n", why.label(), path.display());
    let appended = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
    if let Err(e) = appended {
        eprintln!("yonk merge: could not log a validation rejection: {e}");
    }
}

/// `%L` as git passes it; anything unparsable means the default.
fn parse_marker_size(s: &str) -> usize {
    s.trim().parse().unwrap_or_else(|_| {
        eprintln!("yonk merge: invalid marker size {s:?}, using the default");
        0
    })
}

/// A `merge.conflictStyle` value, as git spells it.
fn parse_style(s: &str) -> Option<ConflictStyle> {
    match s.trim().to_ascii_lowercase().as_str() {
        "merge" => Some(ConflictStyle::Merge),
        "diff3" => Some(ConflictStyle::Diff3),
        "zdiff3" => Some(ConflictStyle::Zdiff3),
        _ => None,
    }
}

/// A `merge.yonk.bumps` value.
fn parse_bump_policy(s: &str) -> Option<BumpPolicy> {
    match s.trim().to_ascii_lowercase().as_str() {
        "higher" => Some(BumpPolicy::Higher),
        "conflict" => Some(BumpPolicy::Conflict),
        _ => None,
    }
}

/// `git config merge.yonk.bumps` in the current directory. Unset, unknown,
/// or no git at all: [`BumpPolicy::Higher`], the default.
fn git_bump_policy() -> BumpPolicy {
    let Some(value) = git_config("merge.yonk.bumps") else {
        return BumpPolicy::Higher;
    };
    parse_bump_policy(&value).unwrap_or_else(|| {
        eprintln!("yonk merge: unknown merge.yonk.bumps {value:?}, using higher");
        BumpPolicy::Higher
    })
}

/// `git config --get <key>`, trimmed; `None` when unset, empty, or git is
/// missing.
fn git_config(key: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["config", "--get", key])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let value = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && !value.is_empty()).then_some(value)
}

/// `git config merge.conflictStyle` in the current directory (git runs a
/// merge driver at the top of the work tree). Unset, unknown, or no git at
/// all: the default merge style.
fn git_conflict_style() -> ConflictStyle {
    let Some(value) = git_config("merge.conflictStyle") else {
        return ConflictStyle::Merge;
    };
    parse_style(&value).unwrap_or_else(|| {
        eprintln!("yonk merge: unknown merge.conflictStyle {value:?}, using merge");
        ConflictStyle::Merge
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_record_of_this_git_run_is_current() {
        let run = "aaa GITHEAD_bbb=theirs pid=42";
        let text = "key\taaa GITHEAD_bbb=theirs pid=42\nlink\tb.go\ta.go\tParse\tclean\n";
        assert!(record_is_current(text, run));
        // The same merge run again (another git pid), another merge, a
        // record without a pid, or no record at all: claimed afresh.
        assert!(!record_is_current(text, "aaa GITHEAD_bbb=theirs pid=43"));
        assert!(!record_is_current(text, "ccc GITHEAD_bbb=theirs pid=42"));
        assert!(!record_is_current("key\taaa GITHEAD_bbb=theirs\n", run));
        assert!(!record_is_current("", run));
        assert!(!record_is_current("garbage", run));
    }

    /// Bead yonk-58bj: off Linux the run key falls back to the index lock's
    /// stamp, which is stable while git holds the lock and new once git
    /// makes the lock again for a re-run; no lock, no stamp.
    #[test]
    fn the_index_lock_stamp_tells_one_git_run_from_the_next() {
        let dir = std::env::temp_dir().join(format!("yonk-58bj-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join("index.lock");
        let _ = std::fs::remove_file(&lock);
        assert_eq!(file_stamp(&lock), None);
        std::fs::write(&lock, "").unwrap();
        let first = file_stamp(&lock).unwrap();
        assert_eq!(file_stamp(&lock), Some(first));
        std::fs::remove_file(&lock).unwrap();
        // A later run's lock: set its time explicitly, as a coarse clock
        // could give the same stamp.
        let file = std::fs::File::create(&lock).unwrap();
        let later = std::time::UNIX_EPOCH
            + std::time::Duration::from_nanos(u64::try_from(first).unwrap() + 1_000);
        file.set_modified(later).unwrap();
        drop(file);
        assert_ne!(file_stamp(&lock), Some(first));
        let run = |stamp: u128| format!("aaa GITHEAD_bbb=theirs lock={stamp}");
        let text = format!("key\t{}\nlink\tb.go\ta.go\tParse\tclean\n", run(first));
        assert!(record_is_current(&text, &run(first)));
        assert!(!record_is_current(&text, &run(file_stamp(&lock).unwrap())));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn report(strategy: MergeStrategy, line_conflicts: Option<usize>) -> MergeReport {
        MergeReport {
            outcome: MergeOutcome::Clean(String::new()),
            strategy,
            entities: None,
            import_sets: 0,
            line_conflicts,
            breaks: 0,
            refused_clean: false,
            config_clash: None,
        }
    }

    /// Bead yonk-xb7k: a config key clash git merged cleanly is warned
    /// about, by key when the format names it; nothing for a conflict or a
    /// merge without a clash.
    #[test]
    fn config_clash_is_warned_on_a_clean_merge_only() {
        let path = Path::new("cfg/tsconfig.json");
        let mut r = report(
            MergeStrategy::Line(FallbackReason::UnsupportedLanguage),
            Some(0),
        );
        assert_eq!(config_clash_warning(path, &r), None);
        r.config_clash = Some("compilerOptions.target".into());
        let w = config_clash_warning(path, &r).unwrap();
        assert!(
            w.starts_with("yonk merge: cfg/tsconfig.json: merged cleanly"),
            "{w}"
        );
        assert!(w.contains("`compilerOptions.target`"), "{w}");
        r.config_clash = Some(String::new());
        assert!(config_clash_warning(path, &r)
            .unwrap()
            .contains("changed a key"));
        r.outcome = MergeOutcome::Conflict {
            merged: String::new(),
            conflicts: 1,
        };
        assert_eq!(config_clash_warning(path, &r), None);
    }

    /// Bead yonk-h25e: a file that fell back to the line merge has no
    /// conflicted entities in its trace; the entities its conflict blocks
    /// fall in (the conflict packet's attribution) are recorded instead, so
    /// a later file using one is linked. An entity merge keeps its trace's
    /// names only, and imports and loose lines name nothing.
    #[test]
    fn line_fallback_conflicts_are_named_from_the_packet() {
        let base = "package p\n\nfunc init() {}\n\nfunc Parse(s string) int {\n\treturn 0\n}\n\nfunc Other() int {\n\treturn 5\n}\n\nfunc init() {}\n";
        // Ours moves `Parse` below `Other` (a move next to duplicate
        // `init`s: the entity merge gives up) and changes it; theirs
        // changes it in place.
        let ours = "package p\n\nfunc init() {}\n\nfunc Other() int {\n\treturn 5\n}\n\nfunc Parse(s string) int {\n\treturn 1\n}\n\nfunc init() {}\n";
        let theirs = base.replace("return 0", "return 2");
        let (r, trace) = merge_one(
            Path::new("p.go"),
            base,
            ours,
            &theirs,
            &MergeOptions::default(),
        );
        assert!(
            matches!(r.strategy, MergeStrategy::Line(_)),
            "{:?}",
            r.strategy
        );
        assert!(r.outcome.conflicts() > 0);
        assert!(trace
            .entities
            .iter()
            .all(|e| e.decision != Decision::Conflict));
        let input = PacketInput {
            path: "p.go",
            base,
            ours,
            theirs: &theirs,
            merged: r.outcome.text(),
            marker_size: 0,
        };
        let built = packet::build(&input, packet::Intent::default());
        assert_eq!(conflicted_names(&r, &trace, Some(&built)), ["Parse"]);
        // No packet (no git dir): nothing to name.
        assert!(conflicted_names(&r, &trace, None).is_empty());

        // An entity merge: the trace decides, the packet adds nothing.
        let mut entity = r.clone();
        entity.strategy = MergeStrategy::Entity;
        let traced = Trace {
            entities: vec![
                EntityProvenance {
                    kind: "function".into(),
                    name: "Traced".into(),
                    decision: Decision::Conflict,
                    ours: "modified".into(),
                    theirs: "modified".into(),
                },
                EntityProvenance {
                    kind: "import".into(),
                    name: "fmt".into(),
                    decision: Decision::Conflict,
                    ours: "modified".into(),
                    theirs: "modified".into(),
                },
            ],
        };
        assert_eq!(conflicted_names(&entity, &traced, Some(&built)), ["Traced"]);
        // A line fallback joins both, without repeats.
        let mut both = built.clone();
        both.conflicts.extend(built.conflicts.iter().cloned());
        if let Some(c) = both.conflicts.last_mut() {
            c.entity = None;
            c.kind = "lines".into();
        }
        assert_eq!(
            conflicted_names(&r, &traced, Some(&both)),
            ["Traced", "Parse"]
        );
    }

    /// Bead yonk-lyo6: a file that fell back to the line merge because a
    /// version does not parse is named from the versions that do, so its
    /// users in other files are linked too. The merged text and conflict
    /// count are git's line merge, as before.
    #[test]
    fn parse_error_fallback_conflicts_are_named_from_the_parsed_versions() {
        let base = "package p\n\nfunc Parse(s string) int {\n\treturn 0\n}\n\nfunc Other() int {\n\treturn 5\n}\n";
        // Ours breaks the syntax inside `Parse`; theirs changes it.
        let ours = base.replace("return 0", "return (1");
        let theirs = base.replace("return 0", "return 2");
        let opts = MergeOptions::default();
        let (r, trace) = merge_one(Path::new("p.go"), base, &ours, &theirs, &opts);
        assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::ParseError));
        let git =
            line::merge_lines_with_options(base, &ours, &theirs, &Default::default(), &opts.line);
        assert_eq!(r.outcome.text(), git.text);
        assert_eq!(r.outcome.conflicts(), git.conflicts.max(1));
        assert!(git.conflicts > 0);
        let input = PacketInput {
            path: "p.go",
            base,
            ours: &ours,
            theirs: &theirs,
            merged: r.outcome.text(),
            marker_size: 0,
        };
        let built = packet::build(&input, packet::Intent::default());
        assert_eq!(conflicted_names(&r, &trace, Some(&built)), ["Parse"]);
    }

    /// Bead yonk-e8v9: the line merge run to record a cross-file candidate
    /// is kept in the report, so the stats record never runs it again.
    #[test]
    fn git_conflicts_runs_the_line_merge_at_most_once() {
        for (git, want) in [(0, false), (3, true)] {
            let mut r = report(MergeStrategy::Entity, None);
            let mut runs = 0;
            assert_eq!(
                git_conflicts(&mut r, || {
                    runs += 1;
                    git
                }),
                want
            );
            assert_eq!(r.line_conflicts, Some(git));
            // A second ask (and the stats record) reuses the count.
            assert_eq!(git_conflicts(&mut r, || unreachable!()), want);
            assert_eq!(runs, 1);
        }
    }

    #[test]
    fn git_conflicts_skips_the_line_merge_when_it_is_known_or_moot() {
        // The entity merge already counted git's conflicts.
        let mut r = report(MergeStrategy::Entity, Some(2));
        assert!(git_conflicts(&mut r, || unreachable!()));
        let mut r = report(MergeStrategy::Entity, Some(0));
        assert!(!git_conflicts(&mut r, || unreachable!()));
        // Only an entity merge can be clean where git conflicts.
        for strategy in [
            MergeStrategy::Trivial,
            MergeStrategy::GitIdentical,
            MergeStrategy::Line(FallbackReason::Ambiguous),
        ] {
            let mut r = report(strategy, None);
            assert!(!git_conflicts(&mut r, || unreachable!()));
            assert_eq!(r.line_conflicts, None);
        }
    }

    #[test]
    fn hints_yonk_lock_fix_only_for_lockfiles() {
        for (path, want) in [
            ("Cargo.lock", Some("`yonk lock fix Cargo.lock`")),
            (
                "web/package-lock.json",
                Some("`yonk lock fix web/package-lock.json`"),
            ),
            ("a b/yarn.lock", Some("`yonk lock fix 'a b/yarn.lock'`")),
            ("go.sum", Some("`yonk lock fix go.sum`")),
            ("uv.lock", Some("`yonk lock fix uv.lock`")),
            ("src/main.rs", None),
            ("package.json", None),
            ("Cargo.lock.bak", None),
            ("", None),
        ] {
            let hint = lockfile_hint(Path::new(path));
            match want {
                Some(cmd) => {
                    let hint = hint.unwrap_or_default();
                    assert!(hint.contains(cmd), "{path:?}: {hint}");
                    assert!(hint.starts_with("yonk merge: "), "{path:?}: {hint}");
                }
                None => assert_eq!(hint, None, "{path:?}"),
            }
        }
    }

    #[test]
    fn parses_marker_sizes_leniently() {
        for (input, want) in [
            ("7", 7),
            ("10", 10),
            (" 12\n", 12),
            ("0", 0),
            ("", 0),
            ("-3", 0),
            ("ten", 0),
            ("99999999999999999999999", 0),
        ] {
            assert_eq!(parse_marker_size(input), want, "{input:?}");
        }
    }

    #[test]
    fn parses_bump_policies() {
        for (input, want) in [
            ("higher", Some(BumpPolicy::Higher)),
            ("conflict", Some(BumpPolicy::Conflict)),
            ("Conflict\n", Some(BumpPolicy::Conflict)),
            ("lower", None),
            ("", None),
        ] {
            assert_eq!(parse_bump_policy(input), want, "{input:?}");
        }
    }

    #[test]
    fn bump_line_names_path_key_and_both_values() {
        let b = ResolvedBump {
            key: "dependencies.express".into(),
            ours: "^4.18.2".into(),
            theirs: "^4.21.0".into(),
            taken: Side::Theirs,
        };
        assert_eq!(
            bump_line("web/package.json", &b),
            "yonk: web/package.json: took higher dependencies.express (^4.18.2 vs ^4.21.0)"
        );
    }

    #[test]
    fn parses_conflict_styles() {
        use ConflictStyle::{Diff3, Merge, Zdiff3};
        for (input, want) in [
            ("merge", Some(Merge)),
            ("diff3", Some(Diff3)),
            ("zdiff3", Some(Zdiff3)),
            ("zdiff3\n", Some(Zdiff3)),
            ("DIFF3", Some(Diff3)),
            ("diff4", None),
            ("", None),
        ] {
            assert_eq!(parse_style(input), want, "{input:?}");
        }
    }
}
