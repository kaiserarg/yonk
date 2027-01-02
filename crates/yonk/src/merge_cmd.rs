//! `yonk merge`: the git merge driver entry point
//! (`yonk merge --marker-size %L %O %A %B %P`).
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
//! stderr and the default used instead. A text file that is not UTF-8 is
//! merged line by line, byte for byte ([`merge_bytes`]).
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
//! merge's commits, since git hands a driver one file at a time. Rebase
//! and cherry-pick merges are checked the same way (bead yonk-wvho):
//! git sets no `GITHEAD_<commit>` for them, so the driver command `yonk
//! setup` writes passes git's label for the other side (`--theirs-label=%Y`), which
//! for a pick names the picked commit, and the manifests are read from
//! the picked commit's parent — git's base for a pick, where a merge's
//! base is the branches' merge base.
//!
//! A git merge also keeps git's conflict in a code file where a side's new
//! code calls a method the other side deleted in another file (bead
//! yonk-zerh0), read from the merge's commits like the manifests. Rebase
//! and cherry-pick merges too (bead yonk-3ud2r), where the picked commit is
//! known as above and has the versions git handed the driver. The same goes for
//! new C# code that uses the old name of a type the other side renamed.
//!
//! With `--output` these checks read the merge git is in too, when it holds
//! the versions given; the JSON report names those that could not
//! ([`other_files`]).
//!
//! A conflicted git merge (repo path given, OURS overwritten) also gets a
//! conflict packet at `.git/yonk/conflicts/<path>.json` (`yonk conflicts`),
//! and each opening marker of a conflict in an entity names the entity and
//! that packet (loose lines keep git's plain markers):
//! `<<<<<<< ours (yonk: total, .git/yonk/conflicts/src/app.py.json)`. The
//! annotation depends only on the merge's inputs, never on whether the
//! packet could be written, and only marker lines change. A merge git keeps
//! in memory (`git merge-tree`) gets neither ([`in_memory`]).
//!
//! A conflict in a generated file (a header on both sides, or
//! `linguist-generated`, see [`generated`]) also says on stderr to regenerate the
//! file once its sources have merged, instead of editing the markers (bead
//! yonk-cw5k9.18). The merge itself is the same as without the header.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;

use anyhow::{bail, Context, Result};
use clap::Args;
use yonk_core::checks::crossfile_conflicts::{self, DeletedCall, Link, RivalTests, RunLog};
use yonk_core::checks::npm_deps;
use yonk_core::checks::{self, FileVersions, FindingKind, MergeSide, RenamedType};
use yonk_core::driver::{merged_manifest, npm_check, Manifest, NpmCheck};
use yonk_core::line::{self, ConflictStyle};
use yonk_core::merge::{merge_files_traced, FallbackReason, MergeReport, MergeStrategy};
use yonk_core::packet::{self, PacketInput};
use yonk_core::provenance::{self, Decision, EntityProvenance, Trace};
use yonk_core::structured::bump::{BumpPolicy, ResolvedBump, Side};
use yonk_core::structured::changelog::with_side_order;
use yonk_core::structured::with_bump_policy;
use yonk_core::{Language, MergeError, MergeOptions, MergeOutcome};

use crate::bench::replay::REJECTIONS_ENV;
use crate::gitread::TreeFiles;
use crate::{conflicts_cmd, explain, json_out, stats_cmd};

#[path = "generated.rs"]
pub(crate) mod generated;
pub(crate) mod in_memory;
mod other_files;

use other_files::OtherFiles;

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
    /// Git's label for the other side, when supplied
    /// (`--theirs-label=%Y`): names the picked commit of a cherry-pick or
    /// a commit a rebase replays (`<abbrev> (<subject>)`), which git sets
    /// no `GITHEAD_<commit>` for. Read by the npm dependency check and the
    /// deleted-method rule.
    /// Hidden: git fills it in, nobody types it.
    #[arg(long, value_name = "LABEL", hide = true)]
    theirs_label: Option<String>,
    /// Set by the global `--dry-run` (`capabilities::apply_dry_run`): merge
    /// in memory and report, but write no file and no stats.
    #[arg(skip)]
    pub(crate) dry_run: bool,
}

pub fn run(args: MergeArgs) -> Result<ExitCode> {
    // The merge, its rules and its packets all read the trees of a few texts.
    yonk_core::parse::reuse_trees_until_exit(|| merge_file(args))
}

fn merge_file(args: MergeArgs) -> Result<ExitCode> {
    let read = |p: &Path| std::fs::read(p).with_context(|| format!("reading {}", p.display()));
    let bytes = [read(&args.base)?, read(&args.ours)?, read(&args.theirs)?];
    let [b, o, t] = match bytes.each_ref().map(|v| std::str::from_utf8(v)) {
        [Ok(b), Ok(o), Ok(t)] => [b, o, t].map(str::to_owned),
        _ => return merge_bytes(&args, bytes.each_ref().map(Vec::as_slice)),
    };
    let logical = args.path.as_deref().unwrap_or(&args.ours);
    // What every driver run of this `git merge` would otherwise ask git
    // again (bead yonk-lzj8f): only where replay would ask.
    let facts = if args.output.is_none() && b != o && b != t && may_replay(logical) {
        run_facts(args.dry_run)
    } else {
        None
    };
    // Replay refactors the other side recorded (`Yonk-Refactor:` trailers)
    // onto this side's code before merging; `None` keeps the originals.
    // Skipped only when git is known to have answered that neither side
    // recorded any.
    let prepared = match &facts {
        Some(f) if !f.replay => None,
        _ => crate::refactor_replay::prepare(logical, &b, &o, &t),
    };
    let (b, o, t) = match prepared {
        Some(p) => (p.base, p.ours, p.theirs),
        None => (b, o, t),
    };
    let dest = args.output.as_deref().unwrap_or(&args.ours);

    let marker_size = args.marker_size.as_deref().map_or(0, parse_marker_size);
    let explicit = explicit_style(&args);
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
    // What the merge's other files say. `--output` asks the same, where the
    // merge that git is doing can be read; the report names what can't be.
    let known_base = facts.as_ref().map(|f| f.base.as_str());
    let others = OtherFiles::new(&args, [&bytes[1], &bytes[2]], known_base);
    let versions = [b.as_str(), o.as_str(), t.as_str()];
    let style = || match (explicit, &args.output) {
        (Some(style), _) => style,
        (None, Some(_)) => default_style,
        (None, None) => git_conflict_style(),
    };
    // An added import of an npm package the merged package.json no longer
    // declares conflicts (bead yonk-jmjg; rebase and cherry-pick merges too,
    // bead yonk-wvho).
    npm_dependency_breaks(logical, versions, &mut report, marker_size, style, &others);
    // New code that calls a method the other side deleted in another file, or
    // names a C# type it renamed, keeps git's conflict (bead yonk-zerh0; rebase
    // and cherry-pick merges too, bead yonk-3ud2r). Before the links below,
    // which would record the file as clean.
    let mut kept_for_link =
        uses_of_gone_code(logical, versions, &mut report, marker_size, style, &others);
    // Link this file to entities other files of the same merge leave in
    // conflict (bead yonk-slg.60); may restore git's conflict.
    if args.path.is_some() && !args.dry_run {
        claim_run_log();
    }
    kept_for_link |= cross_file_links(logical, versions, &mut report, marker_size, style, &others);
    let text = report.outcome.text();
    if args.dry_run {
        if args.json {
            let versions = [b.as_str(), o.as_str(), t.as_str(), text];
            let conflicts = report.outcome.conflicts();
            let how = (report.strategy, report.git_text_taken);
            let not_run = others.not_run();
            json_out::print_merge(logical, dest, versions, conflicts, how, &not_run, true);
        } else {
            print_dry_run(dest, report.outcome.conflicts());
        }
        return Ok(exit_code(&report.outcome));
    }
    // A git merge that conflicts: name each conflict's entity and its
    // packet in the opening markers (bead yonk-dff.25).
    // Not for a merge git keeps in memory, which leaves no file to resolve.
    let in_memory = in_memory::is_in_memory(&args.ours);
    let (text, core_packet): (Cow<'_, str>, _) = match (&args.path, &args.output) {
        (Some(path), None) if report.outcome.conflicts() > 0 && !in_memory => {
            annotate(path, [&b, &o, &t, text], marker_size)
        }
        // The packet names the conflicts for the record below; the markers
        // of `--output` stay plain.
        (Some(path), Some(_)) if report.outcome.conflicts() > 0 && others.driver_with_output() => {
            let (_, packet) = annotate(path, [&b, &o, &t, text], marker_size);
            (Cow::Borrowed(text), packet)
        }
        _ => (Cow::Borrowed(text), None),
    };
    // A conflicted git merge records its conflicted entities for the files
    // merged after it, and reports the earlier ones that use them (bead
    // yonk-slg.60). A file that kept git's conflict only for such a link
    // records nothing, as before.
    if let (Some(path), false) = (&args.path, kept_for_link) {
        if report.outcome.conflicts() > 0 && (args.output.is_none() || others.driver_with_output())
        {
            let names = conflicted_names(&report, &trace, core_packet.as_ref());
            record_conflicts(path, names);
        }
    }
    // Tests both sides changed that depend on a conflict elsewhere (bead
    // yonk-s7emb): a report only, however this file merged.
    if let (Some(path), None) = (&args.path, &args.output) {
        record_rival_tests(path, [&b, &o, &t]);
    }
    let text = text.as_ref();
    std::fs::write(dest, text).with_context(|| format!("writing {}", dest.display()))?;
    stats_cmd::record_merge(logical, &report, || git_line_conflicts([&b, &o, &t]));
    // Conflict packets (`yonk conflicts`): only for a git merge (the repo
    // path given, OURS overwritten). Runs after the result is written and
    // can neither fail the merge nor change its text or exit code.
    if let (Some(path), None, false) = (&args.path, &args.output, in_memory) {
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
    if !keeps_result_in_memory(&args.ours) {
        explain::record_merge(logical, &report, trace, o == b, text == o);
    }
    log_rejection(logical, &report);
    if args.json {
        let versions = [b.as_str(), o.as_str(), t.as_str(), text];
        json_out::print_merge(
            logical,
            dest,
            versions,
            report.outcome.conflicts(),
            (report.strategy, report.git_text_taken),
            &others.not_run(),
            false,
        );
    } else if report.breaks > 0 && report.outcome.conflicts() == 0 {
        warn_breaks(logical, [&b, &o, &t, text]);
    } else if let Some(w) = config_break_warning(logical, &report) {
        eprintln!("{w}");
    } else if let Some(line) = config_clash_warning(logical, &report) {
        eprintln!("{line}");
    }
    if report.outcome.conflicts() > 0 {
        if let Some(hint) = lockfile_hint(logical) {
            eprintln!("{hint}");
        } else if let Some(header) = generated_header(logical, &o, &t) {
            let shown = logical.to_string_lossy().replace('\\', "/");
            // `yonk why` reads git's index: only a git merge has one to read.
            let why = (args.path.is_some() && args.output.is_none())
                .then(|| crate::lock_cmd::shell_quote(&shown));
            let hint = generated::driver_hint(&header, &shown, why.as_deref());
            eprintln!("{hint}");
        }
    }
    Ok(exit_code(&report.outcome))
}

/// The generated-file header of a conflicted file. Git is asked about the
/// attribute only when Go's header hasn't answered.
fn generated_header(path: &Path, ours: &str, theirs: &str) -> Option<generated::Header> {
    let header = generated::both(ours, theirs);
    if header.as_ref().is_some_and(|h| !h.loose) {
        return header;
    }
    let mark = generated::marked(&path.to_string_lossy().replace('\\', "/"));
    generated::with_mark(header, mark)
}

/// `--conflict-style`, if given; an unknown one is reported and means merge.
fn explicit_style(args: &MergeArgs) -> Option<ConflictStyle> {
    args.conflict_style.as_deref().map(|s| {
        parse_style(s).unwrap_or_else(|| {
            eprintln!("yonk merge: unknown conflict style {s:?}, using merge");
            ConflictStyle::Merge
        })
    })
}

fn print_dry_run(dest: &Path, conflicts: usize) {
    let result = match conflicts {
        0 => "clean".to_string(),
        n => format!("{n} conflict(s)"),
    };
    println!("dry run: would write {} ({result})", dest.display());
}

/// How far into a file git looks for a NUL byte to call it binary
/// (`buffer_is_binary`).
const BINARY_PROBE: usize = 8000;

/// The driver for versions that are not all UTF-8 (a Latin-1 comment, say):
/// git's line merge, byte for byte. Failing instead would make git keep OURS
/// as the "merged" file with no markers in it. Each byte is merged as the
/// char of the same value, which maps back without loss. A binary file (git's
/// own test) is still an error: git then reports the conflict itself.
/// No packet, stats or provenance is recorded, since those hold text.
fn merge_bytes(args: &MergeArgs, versions: [&[u8]; 3]) -> Result<ExitCode> {
    let logical = args.path.as_deref().unwrap_or(&args.ours);
    let binary = |v: &[u8]| v.iter().take(BINARY_PROBE).any(|b| *b == 0);
    if versions.into_iter().any(binary) {
        anyhow::bail!("{}: cannot merge a binary file", logical.display());
    }
    let [b, o, t] = versions.map(|v| v.iter().map(|b| char::from(*b)).collect::<String>());
    let marker_size = args.marker_size.as_deref().map_or(0, parse_marker_size);
    let explicit = explicit_style(args);
    let merge = |style| {
        let opts = line::MergeOptions {
            style,
            marker_size,
            diff_algorithm: GIT_MERGE_DIFF,
            level: GIT_MERGE_LEVEL,
        };
        line::merge_lines_with_options(&b, &o, &t, &Default::default(), &opts)
    };
    // As in `run`: diff3 for jj, else git's style, asked for only on a conflict.
    let default_style = if args.output.is_some() {
        ConflictStyle::Diff3
    } else {
        ConflictStyle::default()
    };
    let mut merged = merge(explicit.unwrap_or(default_style));
    if merged.conflicts > 0 && explicit.is_none() && args.output.is_none() {
        let style = git_conflict_style();
        if style != ConflictStyle::Merge {
            merged = merge(style);
        }
    }
    let line::LineMerge { text, conflicts } = merged;
    let dest = args.output.as_deref().unwrap_or(&args.ours);
    if !args.dry_run {
        // Every char came from a byte or is an ASCII marker.
        let bytes = text
            .chars()
            .map(u8::try_from)
            .collect::<Result<Vec<u8>, _>>()
            .context("mapping the merge back to bytes")?;
        std::fs::write(dest, bytes).with_context(|| format!("writing {}", dest.display()))?;
    }
    if args.json {
        let strategy = MergeStrategy::Line(FallbackReason::ParseError);
        let versions = [b.as_str(), o.as_str(), t.as_str(), text.as_str()];
        json_out::print_merge(
            logical,
            dest,
            versions,
            conflicts,
            (strategy, false),
            &[],
            args.dry_run,
        );
    } else if args.dry_run {
        print_dry_run(dest, conflicts);
    }
    Ok(if conflicts == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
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

/// For a TOML file whose clean git line merge defines a key twice
/// (`MergeReport::config_break`): Yonk kept a conflict; name the key on
/// stderr like `warn_breaks` does for code. `None` otherwise.
fn config_break_warning(path: &Path, report: &MergeReport) -> Option<String> {
    let f = report.config_break_finding()?;
    let shown = path.to_string_lossy().replace('\\', "/");
    Some(format!(
        "yonk merge: {shown}: git merges this cleanly, but its result is not valid TOML, so Yonk kept a conflict:\n  {}: {}",
        f.kind.label(),
        f.message
    ))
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
    file_stamp(&in_memory::lock_of(&in_memory::index_file(git_dir)))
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

/// What git answers the same for every file of one `git merge`: looked up by
/// the first driver run that needs it and kept for the others (bead
/// yonk-lzj8f), as each lookup walks the history.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RunFacts {
    /// The merge base of HEAD and the merged commit.
    base: String,
    /// Whether either side recorded a `Yonk-Refactor:` operation since.
    replay: bool,
}

/// `facts` as the file for the run keyed `key` holds them.
fn render_facts(key: &str, facts: &RunFacts) -> String {
    let replay = u8::from(facts.replay);
    format!("key\t{key}\nbase\t{}\nreplay\t{replay}\n", facts.base)
}

/// The facts `text` holds for the run keyed `key`. `None` for another run's
/// facts and for anything [`render_facts`] would not have written: a wrong
/// base could hide a removed npm package, a wrong `replay` skip a replay.
fn parse_facts(text: &str, key: &str) -> Option<RunFacts> {
    let mut lines = text.strip_suffix('\n')?.split('\n');
    if lines.next()?.strip_prefix("key\t")? != key {
        return None;
    }
    let base = lines.next()?.strip_prefix("base\t")?;
    let replay = match lines.next()?.strip_prefix("replay\t")? {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    (lines.next().is_none() && full_hex(base)).then(|| RunFacts {
        base: base.to_owned(),
        replay,
    })
}

/// The facts for the run keyed `key`: from `file` when it holds them, else
/// from `compute`, whose answer is then kept there (not when `dry_run`).
/// Best effort: a failed write only means the next file looks them up again,
/// and a failed lookup (`None`) is never kept.
fn facts_at(
    file: &Path,
    key: &str,
    dry_run: bool,
    compute: impl FnOnce() -> Option<RunFacts>,
) -> Option<RunFacts> {
    let kept = std::fs::read_to_string(file).ok();
    if let Some(facts) = kept.and_then(|text| parse_facts(&text, key)) {
        return Some(facts);
    }
    let facts = compute()?;
    if !dry_run {
        // Renamed into place, so no reader sees half a file.
        let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
        let written = std::fs::write(&tmp, render_facts(key, &facts))
            .and_then(|()| std::fs::rename(&tmp, file));
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    Some(facts)
}

/// The [`RunFacts`] of the `git merge` this driver run is part of, kept in
/// `yonk-merge-facts` in the work tree's git dir. `None` means unknown, never
/// "nothing recorded": outside a `git merge` of one commit, when the run
/// cannot be told from a re-run (neither git's pid nor its index lock is in
/// the key), or when git fails. The caller then asks git itself.
fn run_facts(dry_run: bool) -> Option<RunFacts> {
    let mut heads = git_heads();
    let theirs = heads.next()?;
    if heads.next().is_some() {
        return None;
    }
    let (run_log, key) = merge_run()?;
    let ours = key.split(' ').next().filter(|id| full_hex(id))?;
    // The last word: a branch or revision name in the key may hold these too.
    let run = key.rsplit(' ').next()?;
    if !run.starts_with("pid=") && !run.starts_with("lock=") {
        return None;
    }
    let file = run_log.parent()?.parent()?.join("yonk-merge-facts");
    facts_at(&file, &key, dry_run, || {
        let repo = Path::new(".");
        let base = merge_base(repo, &theirs).ok().filter(|b| full_hex(b))?;
        let recorded = |side| crate::refactor_replay::recorded(repo, &base, side);
        let replay = !recorded(ours)?.is_empty() || !recorded(&theirs)?.is_empty();
        Some(RunFacts { base, replay })
    })
}

/// Whether `refactor_replay::prepare` could replay onto the file at repo path
/// `logical`: a supported language, and `YONK_REPLAY` not set at all.
fn may_replay(logical: &Path) -> bool {
    std::env::var_os(yonk_core::driver::ENV_DISABLE).is_none()
        && logical
            .to_str()
            .is_some_and(|p| yonk_core::refactor::is_supported_path(&p.replace('\\', "/")))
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
pub(crate) fn conflicted_names(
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
/// conflict (bead yonk-0hko). Rival tests in files merged earlier are
/// reported too ([`rivals_merged_earlier`]). Best effort: an I/O error
/// changes nothing.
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
    changed |= rivals_merged_earlier(&mut log, &rel);
    if changed || log.conflicts.len() != before {
        save_run_log(&file, &log);
    }
}

/// Add `pair`, found in the test file `rel`, to `log` and report it on
/// stderr, unless the log has it already; `true` when it was added.
fn report_rival(log: &mut RunLog, rel: &str, pair: RivalTests) -> bool {
    let message = pair.message(rel);
    let added = log.add_rival(rel, pair);
    if added {
        eprintln!("yonk merge: {message}");
    }
    added
}

/// The test side of the rival-test report (bead yonk-s7emb, rule in
/// `RunLog::rival_tests`): report a pair of tests, one from each side, that
/// both use an entity a file merged earlier left in conflict, and record the
/// names this file's tests share for the files merged later
/// ([`rivals_merged_earlier`]). It never changes the merge: only stderr and
/// the log.
fn record_rival_tests(path: &Path, [b, o, t]: [&str; 3]) {
    let rel = path.to_string_lossy().replace('\\', "/");
    let shared = crossfile_conflicts::shared_test_names(&rel, b, o, t);
    if shared.is_empty() {
        return;
    }
    let Some((file, mut log)) = run_log_for(&rel) else {
        return;
    };
    for pair in log.rival_tests_by_conflict(&rel, b, o, t) {
        report_rival(&mut log, &rel, pair);
    }
    log.tests.retain(|(p, _)| *p != rel);
    log.tests.push((rel, shared));
    save_run_log(&file, &log);
}

/// The code side of the rival-test report: `rel` has just recorded its
/// conflicts in `log`, and git may have merged the tests that use them
/// before it. Those files' versions are read from the merge's commits, only
/// when a recorded name matches. `true` when a pair was added; any git error
/// reports nothing.
fn rivals_merged_earlier(log: &mut RunLog, rel: &str) -> bool {
    let own = log.rival_view(rel);
    let in_conflict: Vec<&str> = own
        .conflicts
        .iter()
        .filter_map(|(_, name)| crossfile_conflicts::short_name(name))
        .collect();
    let paths: Vec<String> = log
        .tests
        .iter()
        .filter(|(p, names)| {
            // `manifest_batch` can't name a path with whitespace.
            p != rel
                && !p.contains(char::is_whitespace)
                && names.iter().any(|n| in_conflict.contains(&n.as_str()))
        })
        .map(|(p, _)| p.clone())
        .collect();
    if paths.is_empty() {
        return false;
    }
    let mut heads = git_heads();
    let (Some(theirs), None) = (heads.next(), heads.next()) else {
        return false;
    };
    let repo = Path::new(".");
    let Ok(files) = merge_base(repo, &theirs)
        .and_then(|base| manifest_batch(repo, paths, [&base, "HEAD", &theirs]))
    else {
        return false;
    };
    let mut added = false;
    for (test, [b, o, t]) in files {
        if let Some(pair) = own.rival_tests(&test, &b, &o, &t) {
            added |= report_rival(log, &test, pair);
        }
    }
    added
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
    others: &OtherFiles,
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
    let Some((file, mut log)) = others.run_log(&rel) else {
        if others.reports() && git_conflicts(report, || git_line_conflicts(versions)) {
            others.did_not_run(other_files::CROSS_FILE_CONFLICT);
        }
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
            *report = kept_link_report(merged);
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
    if let (true, Some(file)) = (changed, file) {
        save_run_log(&file, &log);
    }
    kept
}

/// Keep git's conflict in a file whose new code calls a method the other
/// side deleted in another file (bead yonk-zerh0; the rule is in
/// `checks::crossfile_conflicts`), or uses the old name of a C# type the other
/// side renamed (`checks::use_of_renamed_type`). Only a merge of one commit or a
/// pick ([`OtherFiles::merge`]; bead yonk-3ud2r), and only where git's line merge
/// conflicts and the entity merge is clean, so a conflict git does not have is
/// never added, and git is not run for a file it merges cleanly. Any error
/// leaves the merge as it is. `true` when it kept git's conflict.
fn uses_of_gone_code(
    path: &Path,
    versions: [&str; 3],
    report: &mut MergeReport,
    marker_size: usize,
    style: impl FnOnce() -> ConflictStyle,
    others: &OtherFiles,
) -> bool {
    if report.outcome.conflicts() > 0 {
        return false;
    }
    let rel = path.to_string_lossy().replace('\\', "/");
    let [b, o, t] = versions;
    // Cheap checks first: this runs for every clean merge.
    if !crossfile_conflicts::is_code_path(&rel) {
        return false;
    }
    let calls = [o, t].map(|side| crossfile_conflicts::added_calls(b, side));
    // The checks that apply, by their names in the report.
    let has_calls = calls.iter().any(|names| !names.is_empty());
    let csharp = Language::from_path(Path::new(&rel)).is_some_and(|l| l.name() == "csharp");
    let has_names = csharp && !crossfile_conflicts::added_by_either(b, o, t).is_empty();
    if !has_calls && !has_names {
        return false;
    }
    let none_ran = || {
        if has_calls {
            others.did_not_run(other_files::DELETED_METHOD);
        }
        if has_names {
            others.did_not_run(other_files::RENAMED_TYPE);
        }
    };
    let merge = others.merge();
    if merge.is_none() && !others.reports() {
        return false;
    }
    if !git_conflicts(report, || git_line_conflicts(versions)) {
        return false;
    }
    let Some(merge) = merge else {
        none_ran();
        return false;
    };
    let caller = FileVersions {
        path: &rel,
        base: b,
        ours: o,
        theirs: t,
        merged: report.outcome.text(),
    };
    let repo = merge.repo.as_path();
    let Ok(changed) = ChangedFiles::read(repo, &caller, &merge.ctx, others.known_base) else {
        none_ran();
        return false;
    };
    let name = |side| match side {
        MergeSide::Ours => "ours",
        MergeSide::Theirs => "theirs",
    };
    let mut why = None;
    if has_calls {
        match find_deleted_call(repo, &caller, &calls, &changed) {
            Ok(Some(call)) => {
                let side = name(call.side);
                why = Some(format!(
                    "calls `{}`, which {side} deleted in {}",
                    call.name, call.file
                ));
            }
            Ok(None) => {}
            Err(_) => others.did_not_run(other_files::DELETED_METHOD),
        }
    }
    if has_names && why.is_none() {
        match find_renamed_type(repo, &caller, &changed) {
            Ok(Some(found)) => {
                let (side, to) = (name(found.side), found.to.join("` and `"));
                why = Some(format!(
                    "uses the type `{}`, which {side} renamed to `{to}`",
                    found.name
                ));
            }
            Ok(None) => {}
            Err(_) => others.did_not_run(other_files::RENAMED_TYPE),
        }
    }
    let Some(why) = why else {
        return false;
    };
    eprintln!("yonk merge: {rel}: kept git's conflict: its new code {why}");
    *report = MergeReport {
        strategy: MergeStrategy::Line(FallbackReason::CrossFileConflict),
        ..git_line_report(versions, marker_size, style)
    };
    true
}

/// The other files of a merge that a side changed, in the language of one of
/// its files (TypeScript, TSX and JavaScript count as one).
struct ChangedFiles {
    /// The commit that both sides started from.
    base: String,
    family: Vec<Language>,
    /// By path, the text in base, ours and theirs: empty where there is none.
    files: BTreeMap<String, [Rc<str>; 3]>,
}

impl ChangedFiles {
    /// Those of the merge `ctx`, for its file `caller`. An error means unknown:
    /// also a picked commit that does not hold the caller's versions, since the
    /// sequencer state still names the last pick when a rebase applies its
    /// autostash.
    fn read(
        repo: &Path,
        caller: &FileVersions,
        ctx: &MergeContext,
        known_base: Option<&str>,
    ) -> Result<Self> {
        use crate::gitread::{cat_blobs, diff_raw, git, parse_raw, Renames};
        let lang = Language::from_path(Path::new(caller.path)).context("not code")?;
        let family = crossfile_conflicts::family(lang);
        let (base, ours, theirs) = merge_revs(repo, ctx, known_base)?;
        // Whether the picked commit is still to be matched with the caller, which
        // it has under another name (ours renamed the file).
        let mut unmatched = false;
        if let MergeContext::Pick { .. } = ctx {
            let specs = [&base, &theirs].map(|rev| format!("{rev}:{}", caller.path));
            let blobs = cat_blobs(repo, &specs.each_ref().map(String::as_str))?;
            let text = |spec: &String| blobs.get(spec.as_str()).and_then(Option::as_deref);
            let [picked_base, picked] = specs.each_ref().map(text);
            if picked_base.is_some_and(|text| text != caller.base)
                || picked.is_some_and(|text| text != caller.theirs)
            {
                bail!("git is not merging the picked commit");
            }
            unmatched = picked.is_none();
        }
        // The blob ids of each other file a side changed: base, ours, theirs. A
        // side that did not change the file has base's.
        let mut ids: BTreeMap<String, [Option<String>; 3]> = BTreeMap::new();
        let by_ours = if ours == ":0" {
            // The index is no tree. A pick merges into it, not into HEAD (`-n`).
            let options = ["--cached", "--raw", "-z", "--no-renames", "--no-abbrev"];
            let args = [&["diff-index"], &options[..], &[&base, "--"]].concat();
            parse_raw(&git(repo, &args)?)?
        } else {
            diff_raw(repo, &base, ours, Renames::Off)?
        };
        let by_theirs = diff_raw(repo, &base, &theirs, Renames::Off)?;
        for (v, entries) in [(1, by_ours), (2, by_theirs)] {
            for e in entries {
                let ours_kind =
                    Language::from_path(Path::new(&e.path)).is_some_and(|l| family.contains(&l));
                if !ours_kind || e.path == caller.path {
                    continue;
                }
                let versions = ids
                    .entry(e.path)
                    .or_insert_with(|| [e.old.clone(), e.old.clone(), e.old]);
                versions[v] = e.new;
            }
        }
        let wanted: BTreeSet<&str> = ids
            .values()
            .flatten()
            .flatten()
            .map(String::as_str)
            .collect();
        let blobs = cat_blobs(repo, &wanted.into_iter().collect::<Vec<_>>())?;
        let blobs: HashMap<&str, Option<Rc<str>>> = blobs
            .into_iter()
            .map(|(id, text)| (id, text.map(Rc::from)))
            .collect();
        let text = |id: &Option<String>| match id {
            None => Ok(Rc::from("")),
            Some(id) => blobs
                .get(id.as_str())
                .and_then(Clone::clone)
                .context("a changed file that can't be read"),
        };
        let mut files = BTreeMap::new();
        for (path, [b, o, t]) in &ids {
            files.insert(path.clone(), [text(b)?, text(o)?, text(t)?]);
        }
        if unmatched
            && !files
                .values()
                .any(|[b, _, t]| **b == *caller.base && **t == *caller.theirs)
        {
            bail!("git is not merging the picked commit");
        }
        Ok(Self {
            base,
            family,
            files,
        })
    }

    /// Each path with its base, ours and theirs.
    fn texts(&self) -> Vec<(&str, [&str; 3])> {
        let files = self.files.iter();
        files
            .map(|(path, texts)| (path.as_str(), texts.each_ref().map(|t| &**t)))
            .collect()
    }
}

/// The C# type, renamed by one side, whose old name the other side's new code
/// in `caller` uses. An error means unknown.
fn find_renamed_type(
    repo: &Path,
    caller: &FileVersions,
    changed: &ChangedFiles,
) -> Result<Option<RenamedType>, checks::Unread> {
    let merge = |path: &str, [b, o, t]: [&str; 3]| {
        let (report, _) = merge_one(Path::new(path), b, o, t, &MergeOptions::default());
        (report.outcome.conflicts() == 0).then(|| report.outcome.text().to_owned())
    };
    let unchanged = TreeFiles {
        repo,
        rev: &changed.base,
        skip: &|path| path == caller.path || changed.files.contains_key(path),
    };
    checks::use_of_renamed_type(caller, &changed.texts(), &merge, &unchanged)
}

/// The first call `caller`'s sides added (`calls`: ours', theirs') to a
/// method the other side of the merge deleted in another file, and that
/// nothing the caller can reach still defines. An error means unknown.
fn find_deleted_call(
    repo: &Path,
    caller: &FileVersions,
    calls: &[BTreeSet<String>; 2],
    others: &ChangedFiles,
) -> Result<Option<DeletedCall>> {
    use crate::gitread::{cat_blobs, git};
    let ChangedFiles {
        base,
        family,
        files: changed,
    } = others;
    let mut files = others.texts();
    // Called by one side and mentioned less by the other: may be deleted.
    let [by_ours, by_theirs] = calls;
    let mut lost = BTreeSet::new();
    let (mut left_ours, mut left_theirs) = (by_ours.clone(), by_theirs.clone());
    for (_, [b, o, t]) in &files {
        let mut new = crossfile_conflicts::lost_names(b, o, &left_theirs);
        new.extend(crossfile_conflicts::lost_names(b, t, &left_ours));
        for name in &new {
            left_ours.remove(name);
            left_theirs.remove(name);
        }
        lost.append(&mut new);
    }
    if lost.is_empty() {
        return Ok(None);
    }
    // Most of them are a library's methods, or still have another definition,
    // and hundreds of files may call them. Merge and compare only the files
    // that mention a method that is known to be gone.
    let lost = [by_ours, by_theirs].map(|calls| calls.intersection(&lost).cloned().collect());
    let deleted = crossfile_conflicts::deleted_methods(&files, &lost);
    if deleted.is_empty() {
        return Ok(None);
    }
    files.retain(|(_, texts)| {
        texts
            .iter()
            .any(|text| crossfile_conflicts::mentions_any(text, &deleted))
    });
    let merged: Vec<Cow<str>> = files
        .iter()
        .map(|&(path, [b, o, t])| {
            if o == t || t == b {
                Cow::Borrowed(o)
            } else if o == b || o.is_empty() {
                Cow::Borrowed(t)
            } else if t.is_empty() {
                Cow::Borrowed(o)
            } else {
                let (report, _) = merge_one(Path::new(path), b, o, t, &MergeOptions::default());
                Cow::Owned(report.outcome.text().to_owned())
            }
        })
        .collect();
    let others: Vec<FileVersions> = files
        .iter()
        .zip(&merged)
        .map(|(&(path, [base, ours, theirs]), merged)| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    let globs: Vec<String> = family
        .iter()
        .flat_map(|l| {
            let by_extension = l.extensions().iter().map(|e| format!("*.{e}"));
            by_extension.chain(l.filenames().iter().map(|f| format!(":(glob)**/{f}")))
        })
        .collect();
    for call in crossfile_conflicts::calls_to_deleted_methods(caller, &others) {
        let after = others.iter().find(|f| f.path == call.file);
        let after = after.map_or("", |f| match call.side {
            MergeSide::Ours => f.ours,
            MergeSide::Theirs => f.theirs,
        });
        // In base, not HEAD: the deleted method is there, so grep always
        // finds something (no match is an error exit).
        let mut args = vec!["grep", "--no-color", "--no-recurse-submodules"];
        args.extend(["-l", "-z", "-I", "-w", "-F", "-e", &call.name, base, "--"]);
        args.extend(globs.iter().map(String::as_str));
        let hits = git(repo, &args)?;
        let prefix = format!("{base}:");
        let unchanged: Vec<&str> = hits
            .split_terminator('\0')
            .filter(|spec| {
                spec.strip_prefix(&prefix)
                    .map_or(true, |p| p != caller.path && !changed.contains_key(p))
            })
            .collect();
        let texts = cat_blobs(repo, &unchanged)?;
        let readers = [caller.merged, after];
        let defined = unchanged.iter().any(|spec| {
            let path = spec.strip_prefix(&prefix).unwrap_or(spec);
            match texts.get(spec).and_then(Option::as_deref) {
                Some(text) => crossfile_conflicts::defines_for(&call.name, path, text, &readers),
                None => true, // Unknown.
            }
        });
        if !defined {
            return Ok(Some(call));
        }
    }
    Ok(None)
}

pub(crate) fn kept_link_report(merged: line::LineMerge) -> MergeReport {
    MergeReport {
        outcome: MergeOutcome::Conflict {
            merged: merged.text,
            conflicts: merged.conflicts.max(1),
        },
        strategy: MergeStrategy::Line(FallbackReason::CrossFileConflict),
        entities: None,
        import_sets: 0,
        line_conflicts: Some(merged.conflicts),
        breaks: 0,
        refused_clean: false,
        config_clash: None,
        config_break: None,
        git_text_taken: false,
    }
}

/// The cross-file npm dependency break at merge time (bead yonk-jmjg; the
/// rule is `checks::npm_deps`, which `yonk check` also runs). A clean
/// merge of the JavaScript or TypeScript file at repo path `path` that
/// keeps a side's new import of a package which no `package.json` above
/// the file declares after the merge (the other side removed it) gets the
/// import's lines put in a conflict, and the finding on stderr. git hands
/// a driver one file, so the `package.json` files are read from the
/// commits and (for picks) the pre-merge index in one `git cat-file --batch`, and merged here; an
/// unchanged one that still declares the package (a workspace root)
/// keeps the merge clean.
///
/// `git merge`, `git cherry-pick` and `git rebase` are all checked
/// (bead yonk-wvho): the merge's commits come from [`merge_context`] — an
/// ordinary merge sets one `GITHEAD_<commit>` variable, a pick (which sets
/// none) is named by git's label for the other side, `label`, from the
/// optional `--theirs-label=%Y`. Only a merge whose sides add a
/// line that looks like an import is looked at, so most merges spawn no
/// git. When no operation is identifiable (a standalone driver run, an
/// octopus merge, a label git does not name a commit with, and no
/// sequencer state), nothing is read, as before. When the operation is
/// known but the manifests cannot be read (an unresolvable label, a
/// picked commit with no single parent, a git failure), or the file
/// cannot be analyzed, a clean entity merge gives way to git's line
/// merge: never a crash, and never a clean entity merge that was not
/// checked.
fn npm_dependency_breaks(
    path: &Path,
    versions: [&str; 3],
    report: &mut MergeReport,
    marker_size: usize,
    style: impl Fn() -> ConflictStyle,
    others: &OtherFiles,
) {
    if report.outcome.conflicts() > 0 {
        return;
    }
    let rel = path.to_string_lossy().replace('\\', "/");
    let [b, o, t] = versions;
    if !npm_deps::may_add_package_import(&rel, b, o, t) {
        return;
    }
    let Some(merge) = others.merge() else {
        others.did_not_run(other_files::NPM_DEPENDENCY);
        return;
    };
    let read = read_manifests(&merge.repo, &rel, &merge.ctx, others.known_base);
    let manifests: Option<Vec<Manifest>> = read.ok().map(|manifests| {
        manifests
            .into_iter()
            .map(|(path, [base, ours, theirs])| {
                let merged = merged_manifest(&base, &ours, &theirs);
                (path, [base, ours, theirs, merged])
            })
            .collect()
    });
    // The style of a fallback is asked of git below, only if it conflicts.
    let opts = MergeOptions {
        line: line::MergeOptions {
            style: ConflictStyle::Merge,
            marker_size,
            diff_algorithm: GIT_MERGE_DIFF,
            level: GIT_MERGE_LEVEL,
        },
        ..MergeOptions::default()
    };
    match npm_check(manifests.as_deref(), &rel, versions, report, &style, &opts) {
        NpmCheck::Passed => {}
        NpmCheck::Unchecked => {
            eprintln!(
                "yonk merge: {rel}: could not check its new imports against package.json; \
                 keeping git's line merge"
            );
            if report.outcome.conflicts() > 0 {
                *report = git_line_report(versions, marker_size, style);
            } else {
                others.did_not_run(other_files::NPM_DEPENDENCY);
            }
        }
        NpmCheck::Broke(found) => {
            for m in &found {
                eprintln!(
                    "yonk merge: {rel}: {}; the import is left in conflict: keep it and declare \
                     `{}` in package.json, or drop it",
                    m.finding.message, m.finding.symbol
                );
            }
        }
    }
}

/// How many conflicts git's line merge of `versions` has, in any style.
fn git_line_conflicts([b, o, t]: [&str; 3]) -> usize {
    let opts = line::MergeOptions {
        diff_algorithm: GIT_MERGE_DIFF,
        level: GIT_MERGE_LEVEL,
        ..Default::default()
    };
    line::merge_lines_with_options(b, o, t, &Default::default(), &opts).conflicts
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
        config_break: None,
        git_text_taken: false,
    }
}

/// What git is merging, for reading other files of the merge
/// ([`read_manifests`], [`ChangedFiles::read`]): an ordinary `git merge`, or a pick — a
/// cherry-pick, or a commit a rebase replays — whose base is the picked
/// commit's parent, not the branches' merge base.
enum MergeContext {
    /// `git merge <commit>`: theirs is the merged head; the files are
    /// read from the merge base of HEAD and theirs.
    Merge { theirs: String },
    /// A pick: theirs is the picked commit; the files are read from
    /// the picked commit's parent, git's own base for a pick. Ours is the
    /// pre-merge index (`:0`) while git runs the pick, and HEAD once it
    /// has stopped.
    Pick { picked: String, ours: &'static str },
}

/// The merge this driver run is part of. An ordinary `git merge` sets one
/// `GITHEAD_<commit>` variable, which names the merged head; more than
/// one (an octopus merge) reads nothing. A pick sets none: git's
/// label for the other side (`label`, from the
/// `--theirs-label=%Y` argument) then names the picked commit, and where
/// that label is absent (a driver command without the argument, or a git
/// older than 2.44 that leaves the literal `%Y`) or is the bare subject
/// `git rebase --apply` gives, the sequencer state git keeps while a pick
/// runs stands in for it.
/// `None` when no operation is identifiable: nothing is read, as before.
fn merge_context(label: Option<&str>) -> Option<MergeContext> {
    let mut heads = git_heads();
    if let Some(head) = heads.next() {
        return heads
            .next()
            .is_none()
            .then_some(MergeContext::Merge { theirs: head });
    }
    let picked = match label.map(str::trim) {
        None | Some("%Y") => sequencer_pick()?,
        Some(value) => match pick_label_rev(Some(value)) {
            Some(rev) => rev.to_owned(),
            None => apply_rebase_pick()?,
        },
    };
    Some(MergeContext::Pick { picked, ours: ":0" })
}

/// The commits `git merge` merges, from the `GITHEAD_<commit>` variables
/// git sets for a driver: the key names each head's full commit id.
pub(crate) fn git_heads() -> impl Iterator<Item = String> {
    std::env::vars_os().filter_map(|(k, _)| {
        let id = k.to_str()?.strip_prefix("GITHEAD_")?.to_owned();
        let hex = matches!(id.len(), 40 | 64) && id.bytes().all(|c| c.is_ascii_hexdigit());
        hex.then_some(id)
    })
}

/// The commit git's label for the other side names, when it names a
/// picked commit: `<abbrev> (<subject>)`, optionally followed by
/// `:path` for a rename. Git uses this form for a
/// cherry-pick, a commit a rebase replays and a squash. Only the
/// id is resolved by object prefix, ignoring refs; the subject is never
/// passed to git, and no abbreviation length is assumed, since git's
/// grows with the repository. `None` for every other label: a branch
/// name, `git am --3way`'s bare subject, a revert's
/// `parent of <abbrev> (...)` (its theirs is the parent's tree, so the
/// named commit is not what git merged), the literal `%Y` a git older
/// than 2.44 hands the driver, and anything else without the
/// parentheses.
fn pick_label_rev(label: Option<&str>) -> Option<&str> {
    let label = label?.trim();
    if label == "%Y" {
        return None;
    }
    let (rev, subject) = label.split_once(' ')?;
    let known_hex = (4..=64).contains(&rev.len()) && rev.bytes().all(|c| c.is_ascii_hexdigit());
    (known_hex && subject.starts_with('(') && (subject.ends_with(')') || subject.contains("):")))
        .then_some(rev)
}

/// The commit a pick without a usable label merges, from the sequencer
/// state git keeps while the pick runs (a driver registered without
/// `--theirs-label`, or a git too old to expand `%Y`). A rebase appends
/// the entry it is running to `rebase-merge/done`, so its last line names
/// the commit; a multi-pick cherry-pick keeps the entry it is running
/// first in `sequencer/todo`, abbreviated (read so only outside a rebase,
/// which can leave an older cherry-pick's todo behind); `CHERRY_PICK_HEAD` and `REBASE_HEAD`, which
/// git writes only once a pick stops (so at most some git versions have
/// them yet), name it where they exist. A standalone cherry-pick leaves
/// none of these: nothing is read, and the merge is not checked, as it
/// never was. Every entry is validated, and only a pick, squash or fixup
/// counts (each merges the named commit into HEAD the way a pick does);
/// a revert, reword, exec, break or merge entry, or a malformed id, is
/// never guessed at. Worktree-specific: read from the git dir the
/// driver's own work tree uses.
fn sequencer_pick() -> Option<String> {
    sequencer_pick_in(&driver_git_dir()?)
}

/// `git rebase --apply` labels the other side with the commit's bare
/// subject, so only its state names the commit. Under any other operation a
/// label that names no commit (a revert's, a stash's) reads nothing.
fn apply_rebase_pick() -> Option<String> {
    let git_dir = driver_git_dir()?;
    let rebasing = git_dir.join("rebase-apply").join("rebasing").is_file();
    rebasing.then(|| sequencer_pick_in(&git_dir))?
}

/// Whether git runs this driver for a merge it keeps in memory (`git
/// merge-tree`, `git show --remerge-diff`), which no commit concludes. It
/// matters while a rebase makes a merge commit again: `yonk explain` would
/// count a run by one of its commit hooks to that merge. At other times
/// `explain::record_merge` skips such a run by itself, as git names no heads.
/// Git doesn't tell a driver, but every command that merges into the work tree
/// holds the index lock while its drivers run, and `git merge` also names its
/// heads.
/// A run by hand holds no lock either: only git names OURS `.merge_file_*`.
fn keeps_result_in_memory(ours: &Path) -> bool {
    let gits_own = ours
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with(".merge_file_"));
    gits_own
        && git_heads().next().is_none()
        && driver_git_dir().is_some_and(|dir| !index_is_locked(&dir))
}

/// Whether git holds the lock of this run's index. Git locks the file that a
/// symlinked index names.
fn index_is_locked(git_dir: &Path) -> bool {
    let index = std::env::var_os("GIT_INDEX_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| git_dir.join("index"));
    let real = index.canonicalize().ok();
    [Some(index), real].into_iter().flatten().any(|index| {
        let mut lock = index.into_os_string();
        lock.push(".lock");
        Path::new(&lock).exists()
    })
}

fn driver_git_dir() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    let git_dir_env = std::env::var_os("GIT_DIR").map(PathBuf::from);
    provenance::find_git_dir(&cwd, git_dir_env.as_deref())
}

/// [`sequencer_pick`] with the git dir given, so the state parsing is
/// testable without a repository.
fn sequencer_pick_in(git_dir: &Path) -> Option<String> {
    let done = std::fs::read_to_string(git_dir.join("rebase-merge").join("done"))
        .ok()
        .as_deref()
        .and_then(|t| t.lines().rev().find(|l| !l.trim().is_empty()))
        .and_then(|l| pick_entry(l, full_hex));
    if done.is_some() {
        return done;
    }
    let rebasing = ["rebase-merge", "rebase-apply"]
        .iter()
        .any(|d| git_dir.join(d).exists());
    let todo_id = if rebasing { full_hex } else { abbrev_hex };
    let todo = std::fs::read_to_string(git_dir.join("sequencer").join("todo"))
        .ok()
        .as_deref()
        .and_then(|t| t.lines().find(|l| !l.trim().is_empty()))
        .and_then(|l| pick_entry(l, todo_id));
    if todo.is_some() {
        return todo;
    }
    for name in ["CHERRY_PICK_HEAD", "REBASE_HEAD"] {
        if let Ok(text) = std::fs::read_to_string(git_dir.join(name)) {
            let id = text.trim();
            if full_hex(id) {
                return Some(id.to_owned());
            }
        }
    }
    None
}

/// The commit a sequencer `todo` or `done` line names, when the line is
/// a pick (or a squash or fixup, which merge the named commit the same
/// way) with an id `id_ok` takes. [`pick_commit`] resolves it.
fn pick_entry(line: &str, id_ok: fn(&str) -> bool) -> Option<String> {
    let mut words = line.split_whitespace();
    match words.next()? {
        "pick" | "squash" | "fixup" => {}
        _ => return None,
    }
    let id = words.next()?;
    id_ok(id).then(|| id.to_owned())
}

/// A full commit id, as git writes one in its state files.
fn full_hex(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|c| c.is_ascii_hexdigit())
}

/// A commit id as git abbreviates one in `sequencer/todo`: never shorter
/// than the 4 digits `core.abbrev` allows.
fn abbrev_hex(id: &str) -> bool {
    (4..=64).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_hexdigit())
}

/// Resolve only object IDs. A ref can shadow an abbreviation, and new
/// blobs written during the pick can share its prefix. Never peel tags.
fn pick_commit(repo: &Path, prefix: &str) -> Result<String> {
    use std::io::Write;
    let candidates =
        crate::gitread::git(repo, &["rev-parse", &format!("--disambiguate={prefix}")])?;
    anyhow::ensure!(
        !candidates.is_empty() && candidates.lines().all(full_hex),
        "invalid pick candidates"
    );
    let mut child = Command::new("git")
        .current_dir(repo)
        .args(["cat-file", "--batch-check=%(objectname) %(objecttype)"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().context("git cat-file stdin")?;
    // Drain output concurrently even for a short prefix with many matches.
    let writer = std::thread::spawn(move || input.write_all(candidates.as_bytes()));
    let output = child.wait_with_output()?;
    writer
        .join()
        .map_err(|_| anyhow::anyhow!("git cat-file writer failed"))??;
    anyhow::ensure!(output.status.success(), "git cat-file failed");
    let mut commit = None;
    for line in std::str::from_utf8(&output.stdout)?.lines() {
        let (id, kind) = line.split_once(' ').context("invalid object type")?;
        anyhow::ensure!(full_hex(id) && kind != "missing", "unknown object");
        if kind == "commit" {
            anyhow::ensure!(commit.is_none(), "ambiguous pick");
            commit = Some(id.to_owned());
        }
    }
    commit.context("no matching commit")
}

/// The revisions `ctx` merges: base, ours, theirs. Ordinary merges use the
/// merge base and HEAD. Picks use the picked commit's only parent and, while
/// git runs them, the pre-merge stage-0 index (`:0`, which names files but is
/// not a tree), which can differ from HEAD with -n. `known_base` is an
/// ordinary merge's base when [`run_facts`] has it; a pick, whose base is
/// another commit, never uses it.
fn merge_revs(
    repo: &Path,
    ctx: &MergeContext,
    known_base: Option<&str>,
) -> Result<(String, &'static str, String)> {
    Ok(match ctx {
        MergeContext::Merge { theirs } => {
            let base = match known_base {
                Some(base) => base.to_owned(),
                None => merge_base(repo, theirs)?,
            };
            (base, "HEAD", theirs.clone())
        }
        MergeContext::Pick { picked, ours } => {
            let picked = pick_commit(repo, picked)?;
            (pick_parent(repo, &picked)?, *ours, picked)
        }
    })
}

/// Read each governing manifest as [base, ours, theirs], from the revisions
/// of [`merge_revs`]. Missing entries (including staged deletions) count as
/// empty.
fn read_manifests(
    repo: &Path,
    rel: &str,
    ctx: &MergeContext,
    known_base: Option<&str>,
) -> Result<Vec<(String, [String; 3])>> {
    let paths = npm_deps::manifest_paths(rel);
    let (base, ours, theirs) = merge_revs(repo, ctx, known_base)?;
    let revs = [base.as_str(), ours, theirs.as_str()];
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
            for path in manifest_list(repo, rev)? {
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

// A pick merges against the index, which can contain newly staged members.
fn manifest_list(repo: &Path, rev: &str) -> Result<Vec<String>> {
    if rev != ":0" {
        return crate::gitread::package_manifests(repo, rev);
    }
    let files = crate::gitread::git(repo, &["ls-files", "-z", "--cached", "--full-name"])?;
    Ok(files
        .split_terminator('\0')
        .filter(|p| p.ends_with("/package.json") || *p == "package.json")
        .filter(|p| !p.split('/').any(|part| part == "node_modules"))
        .map(str::to_owned)
        .collect())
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
    let blobs = crate::gitread::cat_blobs(repo, &ids)?;
    let mut out = Vec::new();
    for (p, specs) in paths.into_iter().zip(specs.chunks(3)) {
        // Not a `remove`: the same rev can appear twice (theirs an
        // ancestor of HEAD, where git's merge base is theirs itself), and
        // a second read of it must not come back empty.
        let text = |i: usize| blobs.get(specs[i].as_str()).cloned().flatten();
        let versions = [text(0), text(1), text(2)];
        if versions.iter().all(Option::is_none) {
            continue;
        }
        out.push((p, versions.map(Option::unwrap_or_default)));
    }
    Ok(out)
}

/// The merge base of HEAD and `theirs`, as git takes it for a merge.
fn merge_base(repo: &Path, theirs: &str) -> Result<String> {
    let base = crate::gitread::git(repo, &["merge-base", "HEAD", theirs])?;
    let base = base.trim();
    if base.is_empty() || !base.bytes().all(|c| c.is_ascii_hexdigit()) {
        anyhow::bail!("no merge base");
    }
    Ok(base.to_owned())
}

/// The picked commit's only parent: git's base for a pick. A root commit
/// has none, and a merge commit has two (`git cherry-pick -m` keeps its
/// mainline), so what git merged against cannot be said: an error, which
/// leaves the merge unchecked rather than checked against a guess.
fn pick_parent(repo: &Path, picked: &str) -> Result<String> {
    let line = crate::gitread::git(repo, &["rev-list", "--parents", "-n", "1", picked])?;
    let parents: Vec<&str> = line.split_whitespace().skip(1).collect();
    let [parent] = parents[..] else {
        anyhow::bail!("the picked commit has no single parent");
    };
    if !full_hex(parent) {
        anyhow::bail!("no parent id");
    }
    Ok(parent.to_owned())
}

/// Whether git's line merge conflicts where `report`'s entity merge is
/// clean (only an entity merge can be). `line_conflicts` runs that line
/// merge and is called only when the entity merge did not already count its
/// conflicts; the count is kept in `report.line_conflicts`, so the stats
/// record (`stats_cmd::record_merge`) reuses it instead of merging the file
/// a second time (bead yonk-e8v9).
pub(crate) fn git_conflicts(
    report: &mut MergeReport,
    line_conflicts: impl FnOnce() -> usize,
) -> bool {
    if !matches!(report.strategy, MergeStrategy::Entity) {
        return false;
    }
    *report.line_conflicts.get_or_insert_with(line_conflicts) > 0
}

/// Entity merge, with the whole-file line merge as the fallback; also
/// which side won in each entity.
pub(crate) fn merge_one(
    path: &Path,
    b: &str,
    o: &str,
    t: &str,
    opts: &MergeOptions,
) -> (MergeReport, Trace) {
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
                config_break: None,
                git_text_taken: false,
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
pub(crate) fn parse_style(s: &str) -> Option<ConflictStyle> {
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
    fn kept_link_reports_cross_file_conflict_in_json() {
        let report = kept_link_report(line::LineMerge {
            text: "conflicted".into(),
            conflicts: 1,
        });
        assert_eq!(
            report.strategy,
            MergeStrategy::Line(FallbackReason::CrossFileConflict)
        );
        assert_eq!(report.outcome.conflicts(), 1);
        let path = Path::new("features_test.go");
        let doc = crate::json_out::merge(&crate::json_out::MergeDoc {
            path,
            output: path,
            strategy: report.strategy,
            conflicts: report.outcome.conflicts(),
            git_text_taken: false,
            findings: &[],
            checks_not_run: &[],
            dry_run: false,
        });
        assert_eq!(doc["fallback_reason"], "cross-file-conflict");
    }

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
            config_break: None,
            git_text_taken: false,
        }
    }

    /// Bead yonk-xb7k: a config key clash git merged cleanly is warned
    /// about, by key when the format names it; nothing for a conflict or a
    /// merge without a clash.
    #[test]
    fn config_break_is_warned_on_a_conflict_only() {
        let path = Path::new("a\\Cargo.toml");
        let mut r = MergeReport {
            outcome: MergeOutcome::Conflict {
                merged: String::new(),
                conflicts: 1,
            },
            strategy: MergeStrategy::Entity,
            entities: None,
            import_sets: 0,
            line_conflicts: Some(0),
            breaks: 1,
            refused_clean: false,
            config_clash: None,
            config_break: None,
            git_text_taken: false,
        };
        assert_eq!(config_break_warning(path, &r), None);
        r.config_break = Some("a.z".into());
        let w = config_break_warning(path, &r).unwrap();
        assert!(w.contains("a/Cargo.toml") && w.contains("`a.z`"), "{w}");
        assert!(w.contains("duplicate-definition"), "{w}");
        r.config_break = Some(String::new());
        assert!(config_break_warning(path, &r)
            .unwrap()
            .contains("a TOML key"));
        r.outcome = MergeOutcome::Clean(String::new());
        assert_eq!(config_break_warning(path, &r), None);
    }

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

    fn facts(replay: bool) -> RunFacts {
        RunFacts {
            base: "0123456789abcdef0123456789abcdef01234567".into(),
            replay,
        }
    }

    /// Bead yonk-lzj8f: only this run's facts, whole and well formed, count.
    #[test]
    fn merge_facts_are_read_only_for_their_own_run() {
        let key = "aaa GITHEAD_bbb=theirs pid=42";
        for replay in [false, true] {
            let text = render_facts(key, &facts(replay));
            assert_eq!(parse_facts(&text, key), Some(facts(replay)));
        }
        let good = render_facts(key, &facts(false));
        for other in [
            "aaa GITHEAD_bbb=theirs pid=43",
            "aaa GITHEAD_bbb=theirs pid=4",
            "aaa GITHEAD_bbb=theirs",
            "ccc GITHEAD_bbb=theirs pid=42",
            "aaa GITHEAD_ccc=theirs pid=42",
            "",
        ] {
            assert_eq!(parse_facts(&good, other), None, "key {other:?}");
        }
        // Cut anywhere, even just before the last newline: not used.
        for end in 0..good.len() {
            assert_eq!(parse_facts(&good[..end], key), None, "cut at {end}");
        }
        for (name, text) in [
            ("short base", good.replace("base\t0123", "base\t")),
            ("base not hex", good.replace("base\t0", "base\tg")),
            ("unknown replay", good.replace("replay\t0", "replay\t2")),
            ("an extra line", format!("{good}more\n")),
            ("an empty extra line", format!("{good}\n")),
            ("CRLF", good.replace('\n', "\r\n")),
        ] {
            assert_eq!(parse_facts(&text, key), None, "{name}");
        }
    }

    #[test]
    fn merge_facts_are_looked_up_once_per_run() {
        let dir = crate::test_support::TempDir::new("merge-facts");
        let file = dir.path().join("yonk-merge-facts");
        let calls = std::cell::Cell::new(0);
        let get = |file: &Path, key: &str, dry_run, answer: Option<RunFacts>| {
            facts_at(file, key, dry_run, || {
                calls.set(calls.get() + 1);
                answer
            })
        };
        // A failed lookup is not kept, and a dry run writes nothing.
        assert_eq!(get(&file, "k pid=1", false, None), None);
        assert!(!file.exists());
        assert_eq!(
            get(&file, "k pid=1", true, Some(facts(true))),
            Some(facts(true))
        );
        assert!(!file.exists());
        assert_eq!(calls.get(), 2);
        // One lookup for two files of a run; the kept answer is returned.
        for _ in 0..2 {
            assert_eq!(
                get(&file, "k pid=1", false, Some(facts(true))),
                Some(facts(true))
            );
        }
        assert_eq!(get(&file, "k pid=1", true, None), Some(facts(true)));
        assert_eq!(calls.get(), 3);
        // Another run looks them up again, and so does a corrupt file.
        assert_eq!(
            get(&file, "k pid=2", false, Some(facts(false))),
            Some(facts(false))
        );
        assert_eq!(calls.get(), 4);
        std::fs::write(&file, b"key\tk pid=2\nbase\t\xff\n").unwrap();
        assert_eq!(
            get(&file, "k pid=2", false, Some(facts(true))),
            Some(facts(true))
        );
        assert_eq!(calls.get(), 5);
        // Nowhere to write: still answered. No temporary file is left.
        let nowhere = dir.path().join("missing").join("yonk-merge-facts");
        assert_eq!(
            get(&nowhere, "k pid=1", false, Some(facts(false))),
            Some(facts(false))
        );
        assert_eq!(calls.get(), 6);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// Bead yonk-lzj8f: a file replay cannot touch asks git for nothing.
    #[test]
    fn merge_facts_are_only_for_files_replay_supports() {
        if std::env::var_os(yonk_core::driver::ENV_DISABLE).is_some() {
            return;
        }
        for (path, expected) in [
            ("src/a.ts", true),
            ("src\\a.ts", true),
            ("README.md", false),
            ("Makefile", false),
        ] {
            assert_eq!(may_replay(Path::new(path)), expected, "{path}");
        }
    }

    /// Bead yonk-lzj8f: a known merge base stands in for git's answer in a
    /// merge, and is never used for a pick.
    #[test]
    fn manifests_use_a_known_base_for_a_merge_only() {
        let dir = crate::test_support::TempDir::new("known-base");
        let repo = dir.path();
        // Not `gitread::git`: under a git hook, an inherited GIT_DIR would
        // point these writes at the real repository.
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(repo)
                .args(args)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "commit.gpgsign", "false"]);
        let commit = |dep: &str| {
            let text = format!("{{\"dependencies\": {{\"{dep}\": \"1\"}}}}\n");
            std::fs::write(repo.join("package.json"), text).unwrap();
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", dep]);
            git(&["rev-parse", "HEAD"])
        };
        let older = commit("older");
        let base = commit("base");
        git(&["checkout", "-q", "-b", "side"]);
        let theirs = commit("theirs");
        git(&["checkout", "-q", "main"]);
        commit("ours");

        let read = |ctx: &MergeContext, known| {
            let found = read_manifests(repo, "src/a.ts", ctx, known).unwrap();
            assert_eq!(found.len(), 1);
            found.into_iter().next().unwrap().1
        };
        let merge = MergeContext::Merge {
            theirs: theirs.clone(),
        };
        let asked = read(&merge, None);
        for (text, dep) in asked.iter().zip(["base", "ours", "theirs"]) {
            assert!(text.contains(dep), "{dep}: {text}");
        }
        assert_eq!(read(&merge, Some(&base)), asked);
        // It is what is read, not looked up again.
        assert!(read(&merge, Some(&older))[0].contains("older"));
        let pick = MergeContext::Pick {
            picked: theirs,
            ours: ":0",
        };
        assert_eq!(read(&pick, Some(&older)), read(&pick, None));
        assert!(read(&pick, Some(&older))[0].contains("base"));
    }

    /// Bead yonk-wvho: git's label for the other side of a pick names the
    /// picked commit as `<abbrev> (<subject>)`, whatever the abbreviation
    /// length and the subject; every other label — a branch name, `git am
    /// --3way`'s bare subject, a revert's `parent of ...`, the literal
    /// `%Y` a git older than 2.44 hands the driver — names no pick.
    #[test]
    fn pick_labels_name_only_a_picked_commit() {
        let full = "0123456789abcdef0123456789abcdef01234567";
        for (label, want) in [
            ("1234567 (pick me)", Some("1234567")),
            ("1234567 (add import):lib/w.ts", Some("1234567")),
            ("1234567 (a (b)):lib/v.ts", Some("1234567")),
            ("parent of 1234567 (x):lib/w.ts", None),
            ("1234567 x):p", None),
            ("1234 ()", Some("1234")),
            ("abcd (s) (t)", Some("abcd")),
            ("f0710a4 (pick me: subject (with parens))", Some("f0710a4")),
            ("  f0710a4 (padded)  ", Some("f0710a4")),
        ] {
            assert_eq!(pick_label_rev(Some(label)), want, "{label:?}");
        }
        assert_eq!(
            pick_label_rev(Some(&format!("{full} (a full id)"))),
            Some(full)
        );
        let sha256 = "1234".repeat(16);
        assert_eq!(
            pick_label_rev(Some(&format!("{sha256} (a sha-256 id)"))),
            Some(sha256.as_str())
        );
        for (label, want) in [
            ("%Y", None),
            ("  %Y  ", None),
            ("feature", None),
            ("HEAD", None),
            ("origin/main", None),
            ("updated upstream", None),
            ("patched commit", None),
            ("parent of 1234567 (revert me)", None),
            ("1234567 no parentheses", None),
            ("not-hex (subject)", None),
            ("123 (too short)", None),
            ("1234567", None),
            ("(1234567) (backwards)", None),
            ("", None),
        ] {
            assert_eq!(pick_label_rev(Some(label)), want, "{label:?}");
        }
        assert_eq!(pick_label_rev(None), None);
    }

    /// Bead yonk-wvho: a pick whose driver was registered without
    /// `--theirs-label` is read from the sequencer state git keeps while
    /// the pick runs — the last `done` entry of a rebase, the first
    /// `todo` entry of a multi-pick cherry-pick, then the heads git
    /// writes once a pick stops — and only when the entry is a pick with
    /// a full id (`todo`'s may be abbreviated); any other operation, or a malformed id, names nothing.
    #[test]
    fn the_sequencer_state_names_only_the_pick_in_progress() {
        let dir = std::env::temp_dir().join(format!("yonk-pick-state-{}", std::process::id()));
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let other = "89abcdef0123456789abcdef0123456789abcdef";
        let state = |files: &[(&str, &str)]| -> Option<String> {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join(".git")).unwrap();
            for (path, text) in files {
                let file = dir.join(".git").join(path);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, text).unwrap();
            }
            sequencer_pick_in(&dir.join(".git"))
        };
        // A rebase: the current entry is the last line of `done`.
        assert_eq!(
            state(&[("rebase-merge/done", &format!("pick {sha} pick A\n"))]),
            Some(sha.to_string())
        );
        assert_eq!(
            state(&[(
                "rebase-merge/done",
                &format!("pick {other} pick A\npick {sha} pick B\n\n"),
            )]),
            Some(sha.to_string())
        );
        // A squash or fixup merges the named commit the same way.
        for command in ["squash", "fixup"] {
            assert_eq!(
                state(&[("rebase-merge/done", &format!("{command} {sha} pick B\n"))]),
                Some(sha.to_string()),
                "{command}"
            );
        }
        // Any other current entry, or a malformed id, names nothing.
        for line in [
            "exec make test\n".to_string(),
            format!("revert {sha} revert A\n"),
            format!("reword {sha} reword A\n"),
            format!("edit {sha} edit A\n"),
            "break\n".to_string(),
            format!("merge -C {sha} label-1\n"),
            "label branch-1\n".to_string(),
            format!("reset {sha}\n"),
            format!("p {sha} pick A\n"),
            "pick 123 pick A\n".to_string(),
            "pick topic pick A\n".to_string(),
            "revert 1234567 revert A\n".to_string(),
            format!("pick {sha}g pick A\n"),
            "pick\n".to_string(),
        ] {
            assert_eq!(
                state(&[("rebase-merge/done", &line)]),
                None,
                "done: {line:?}"
            );
            assert_eq!(state(&[("sequencer/todo", &line)]), None, "todo: {line:?}");
        }
        // Git abbreviates the ids in `sequencer/todo`, never in `done`.
        let short = "pick 1234567 pick A\n";
        assert_eq!(
            state(&[("sequencer/todo", short)]),
            Some("1234567".to_string())
        );
        assert_eq!(state(&[("rebase-merge/done", short)]), None);
        // A todo a cherry-pick left behind does not stand in for a rebase.
        for rebase in ["rebase-merge/done", "rebase-apply/rebasing"] {
            let files = [(rebase, ""), ("sequencer/todo", short)];
            assert_eq!(state(&files), None, "{rebase}");
        }
        // A multi-pick cherry-pick: the current entry is the first line
        // of `sequencer/todo`.
        assert_eq!(
            state(&[(
                "sequencer/todo",
                &format!("pick {sha} pick A\npick {other} pick B\n"),
            )]),
            Some(sha.to_string())
        );
        // A rebase in progress wins over a leftover cherry-pick todo.
        assert_eq!(
            state(&[
                ("rebase-merge/done", &format!("pick {sha} pick A\n")),
                ("sequencer/todo", &format!("pick {other} pick B\n")),
            ]),
            Some(sha.to_string())
        );
        // The heads git writes once a pick stops, where a git version
        // has them already.
        for name in ["CHERRY_PICK_HEAD", "REBASE_HEAD"] {
            assert_eq!(state(&[(name, &format!("{sha}\n"))]), Some(sha.to_string()));
            assert_eq!(state(&[(name, "1234567\n")]), None, "{name}");
        }
        // No state at all: a standalone cherry-pick leaves nothing.
        assert_eq!(state(&[]), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Only a full commit id, as git writes one in its state files.
    #[test]
    fn full_ids_are_40_or_64_hex_digits() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        assert!(full_hex(sha));
        assert!(full_hex(&"1234".repeat(16)));
        assert!(!full_hex("1234567"));
        assert!(!full_hex(""));
        assert!(!full_hex(&sha[..39]));
        assert!(!full_hex(&format!("{sha}g")));
        assert!(!full_hex(&format!("{sha}\n")));
    }
}

/// Bead yonk-spmzq: git trusts the driver's exit code and the file it
/// leaves, so check the pair for arbitrary versions of a file.
#[cfg(test)]
mod driver_property {
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;
    use std::collections::HashSet;

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    const CHILD: &str = "YONK_DRIVER_PROPERTY";

    /// Run `body` in a child process whose current directory is an empty git
    /// repo with no outside git config: the driver reads git config and
    /// writes packets under the current directory, which a test must not
    /// change for the whole process. `name` is the calling test's. The parent
    /// gets the child's stdout, the child `None`.
    fn isolated(name: &str, body: impl FnOnce()) -> Option<String> {
        if std::env::var_os(CHILD).is_some() {
            body();
            return None;
        }
        let dir = TempDir::new("driver-property");
        let clean = |program: &Path| {
            let mut cmd = Command::new(program);
            for (key, _) in std::env::vars_os() {
                let k = key.to_string_lossy();
                if k.starts_with("GIT") || k.starts_with("YONK") {
                    cmd.env_remove(&key);
                }
            }
            cmd.current_dir(&dir)
                .stdin(Stdio::null())
                .env("GIT_CONFIG_GLOBAL", dir.join("empty-config"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("YONK_STATS", "0");
            cmd
        };
        std::fs::write(dir.join("empty-config"), "").unwrap();
        let init = clean(Path::new("git")).args(["init", "-q"]).status();
        assert!(init.unwrap().success(), "git init");
        let out = clean(&std::env::current_exe().unwrap())
            .args(["--exact", &format!("merge_cmd::driver_property::{name}")])
            .arg("--nocapture")
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Some(stdout)
    }

    const FILES: [&str; 3] = ["base.tmp", "ours.tmp", "theirs.tmp"];

    fn driver_args(path: &str, size: Option<&str>, style: Option<&str>) -> MergeArgs {
        let [base, ours, theirs] = FILES.map(PathBuf::from);
        MergeArgs {
            base,
            ours,
            theirs,
            path: Some(path.into()),
            output: None,
            marker_size: size.map(str::to_owned),
            conflict_style: style.map(str::to_owned),
            json: false,
            theirs_label: None,
            dry_run: false,
        }
    }

    fn write_versions(versions: &[Vec<u8>; 3]) {
        for (file, bytes) in FILES.iter().zip(versions) {
            std::fs::write(file, bytes).unwrap();
        }
    }

    /// Run the driver as git does: whether it exited 0 (else 1), and the file
    /// it left. Any other exit, or a changed input file, fails.
    fn drive(versions: &[Vec<u8>; 3], args: MergeArgs) -> (bool, Vec<u8>) {
        write_versions(versions);
        let code = format!("{:?}", run(args).expect("the driver must not fail"));
        let clean = code == format!("{:?}", ExitCode::SUCCESS);
        assert!(
            clean || code == format!("{:?}", ExitCode::from(1)),
            "{code}"
        );
        assert!(
            std::fs::read(FILES[0]).unwrap() == versions[0],
            "base changed"
        );
        assert!(
            std::fs::read(FILES[2]).unwrap() == versions[2],
            "theirs changed"
        );
        (clean, std::fs::read(FILES[1]).unwrap())
    }

    /// The rules and the packet of a conflict read the texts the merge parsed.
    /// Parsing each again took most of the time of a large C# merge.
    #[test]
    fn one_run_parses_a_text_once() {
        let _ = isolated("one_run_parses_a_text_once", || {
            let text = |body: &str| {
                format!("class A {{\n  f() {{\n    return {body};\n  }}\n}}\n").into_bytes()
            };
            let before = yonk_core::parse::trees_reused();
            let versions = [text("1"), text("2"), text("3")];
            let (clean, _) = drive(&versions, driver_args("a.ts", None, None));
            assert!(!clean);
            // At least the three versions, for the packet.
            let reused = yonk_core::parse::trees_reused() - before;
            assert!(reused >= 3, "{reused} parses saved");
        });
    }

    const EXTS: [&str; 5] = ["ts", "py", "go", "json", "xyz"];
    /// `%L` values and the marker size each must give.
    const SIZES: [(Option<&str>, usize); 11] = [
        (None, 7),
        (Some("7"), 7),
        (Some("0"), 7),
        (Some(""), 7),
        (Some("-3"), 7),
        (Some("ten"), 7),
        (Some("1"), 1),
        (Some("3"), 3),
        (Some("10"), 10),
        (Some("40"), 40),
        (Some("5000"), 1024),
    ];
    /// Conflict styles, and whether each shows the base.
    const STYLES: [(Option<&str>, bool); 6] = [
        (None, false),
        (Some("merge"), false),
        (Some("diff3"), true),
        (Some("zdiff3"), true),
        (Some("diff4"), false),
        (Some(""), false),
    ];
    /// The header's word: ASCII, UTF-8 and Latin-1.
    const WORDS: [&[u8]; 3] = [b"cafe", "caf\u{e9}".as_bytes(), b"caf\xe9"];

    /// What one side does to one item of the base.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Op {
        Keep,
        Edit(usize),
        /// An edit both sides may make alike.
        Same(usize),
        Insert(usize),
        Delete,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Damage {
        None,
        Crlf,
        NoFinalNewline,
        Empty,
        /// Cut after this many 1/1000 of the file.
        Truncate(usize),
        /// A line no parser takes, at this line (modulo the line count).
        Garbage(usize),
    }

    #[derive(Debug, Clone)]
    struct Case {
        ext: usize,
        /// Body lines, then what ours and theirs do.
        items: Vec<(usize, [Op; 2])>,
        /// Where each side adds an item.
        adds: [Option<usize>; 2],
        /// Both sides add an item of the same name.
        twin: bool,
        words: [usize; 3],
        crlf: bool,
        damage: [Damage; 3],
        size: usize,
        style: usize,
    }

    fn case() -> impl Strategy<Value = Case> {
        let op = prop_oneof![
            6 => Just(Op::Keep),
            2 => (0usize..3).prop_map(Op::Edit),
            1 => (0usize..3).prop_map(Op::Same),
            2 => (0usize..4).prop_map(Op::Insert),
            1 => Just(Op::Delete),
        ];
        let damage = prop_oneof![
            20 => Just(Damage::None),
            1 => Just(Damage::Crlf),
            1 => Just(Damage::NoFinalNewline),
            1 => Just(Damage::Empty),
            1 => (0usize..1000).prop_map(Damage::Truncate),
            1 => (0usize..40).prop_map(Damage::Garbage),
        ];
        let word = prop_oneof![4 => Just(0usize), 2 => Just(1), 1 => Just(2)];
        let words = (
            word.clone(),
            prop::array::uniform2(prop::option::weighted(0.1, word)),
        )
            .prop_map(|(b, [o, t])| [b, o.unwrap_or(b), t.unwrap_or(b)]);
        let add = prop::option::weighted(0.4, 0usize..7);
        (
            0..EXTS.len(),
            prop::collection::vec((2usize..4, [op.clone(), op]), 2..7),
            [add.clone(), add],
            prop::bool::weighted(0.1),
            words,
            prop::bool::weighted(0.15),
            prop::array::uniform3(damage),
            0..SIZES.len(),
            0..STYLES.len(),
        )
            .prop_map(
                |(ext, items, adds, twin, words, crlf, damage, size, style)| Case {
                    ext,
                    items,
                    adds,
                    twin,
                    words,
                    crlf,
                    damage,
                    size,
                    style,
                },
            )
    }

    /// An item's name and its body: a key and a value per line.
    type Item = (String, Vec<(String, String)>);

    impl Case {
        fn path(&self) -> String {
            format!("src/gen.{}", EXTS[self.ext])
        }

        /// The items of the base (`None`), ours (0) or theirs (1). Every
        /// value a side writes names the side, but for `Op::Same`.
        fn model(&self, side: Option<usize>) -> Vec<Item> {
            let mut out: Vec<Item> = Vec::new();
            let who = side.map_or("base", |s| ["ours", "theirs"][s]);
            for (i, (lines, ops)) in self.items.iter().enumerate() {
                let mut body: Vec<_> = (0..*lines)
                    .map(|k| (format!("k{k}"), format!("base_{i}_{k}")))
                    .collect();
                match side.map_or(Op::Keep, |s| ops[s]) {
                    Op::Keep => {}
                    Op::Edit(k) => body[k % lines].1 = format!("{who}_{i}"),
                    Op::Same(k) => body[k % lines].1 = format!("both_{i}"),
                    Op::Insert(k) => {
                        body.insert(
                            k % (lines + 1),
                            (format!("{who}_key"), format!("{who}_{i}")),
                        );
                    }
                    Op::Delete => continue,
                }
                out.push((format!("item{i}"), body));
            }
            if let Some(s) = side {
                let new = |tag: &str| vec![("k0".to_owned(), format!("{who}_{tag}"))];
                if let Some(at) = self.adds[s] {
                    let at = at % (out.len() + 1);
                    out.insert(at, (format!("{who}_item"), new("new")));
                }
                if self.twin {
                    out.push(("twin".to_owned(), new("twin")));
                }
            }
            out
        }

        fn render(&self, side: Option<usize>) -> Vec<u8> {
            let ext = EXTS[self.ext];
            let version = side.map_or(0, |s| s + 1);
            // No line may start with a marker character.
            let (before, after, open, line, close) = match ext {
                "ts" => (
                    "// ",
                    "\n\n",
                    "export function NAME(x: number): number {\n",
                    "  set(\"KEY\", \"VALUE\");\n",
                    "  return x;\n}\n\n",
                ),
                "py" => (
                    "# ",
                    "\n\n\n",
                    "def NAME(x):\n",
                    "    set(\"KEY\", \"VALUE\")\n",
                    "    return x\n\n\n",
                ),
                "go" => (
                    "// ",
                    "\npackage p\n\n",
                    "func NAME(x int) int {\n",
                    "\tset(\"KEY\", \"VALUE\")\n",
                    "\treturn x\n}\n\n",
                ),
                "json" => (
                    "{\n  \"note\": \"",
                    "\"",
                    ",\n  \"NAME\": {\n",
                    "    \"KEY\": \"VALUE\"",
                    "\n  }",
                ),
                _ => ("note ", "\n\n", "item NAME\n", "  KEY VALUE\n", "end\n\n"),
            };
            let mut text = String::from(after);
            for (name, body) in self.model(side) {
                text += &open.replace("NAME", &name);
                let lines: Vec<_> = body
                    .iter()
                    .map(|(k, v)| line.replace("KEY", k).replace("VALUE", v))
                    .collect();
                text += &lines.join(if ext == "json" { ",\n" } else { "" });
                text += close;
            }
            if ext == "json" {
                text += "\n}\n";
            }
            let mut out = [
                before.as_bytes(),
                WORDS[self.words[version]],
                text.as_bytes(),
            ]
            .concat();
            let damage = self.damage[version];
            if let Damage::Garbage(at) = damage {
                let mut lines: Vec<&[u8]> = out.split_inclusive(|b| *b == b'\n').collect();
                let line = format!(")]}} garbage_{version} (((\n");
                lines.insert(at % lines.len(), line.as_bytes());
                out = lines.concat();
            }
            if self.crlf || damage == Damage::Crlf {
                out = out
                    .split_inclusive(|b| *b == b'\n')
                    .flat_map(|l| match l.strip_suffix(b"\n") {
                        Some(l) => [l, b"\r\n"].concat(),
                        None => l.to_vec(),
                    })
                    .collect();
            }
            match damage {
                Damage::Empty => out.clear(),
                Damage::NoFinalNewline => {
                    while out.last().is_some_and(u8::is_ascii_whitespace) {
                        out.pop();
                    }
                }
                Damage::Truncate(at) => {
                    let mut end = out.len() * at / 1000;
                    // Not inside a UTF-8 character.
                    while out[end] & 0xC0 == 0x80 {
                        end -= 1;
                    }
                    out.truncate(end);
                }
                _ => {}
            }
            out
        }

        fn versions(&self) -> [Vec<u8>; 3] {
            [None, Some(0), Some(1)].map(|side| self.render(side))
        }
    }

    /// The lines of a file, without line ends.
    fn lines(file: &[u8]) -> impl Iterator<Item = &[u8]> {
        file.split(|b| *b == b'\n')
            .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
    }

    /// The non-blank lines, without indentation or a trailing comma (which a
    /// JSON merge may add or drop).
    fn content(file: &[u8]) -> HashSet<&[u8]> {
        lines(file)
            .map(|l| {
                let l = l.trim_ascii();
                l.strip_suffix(b",").unwrap_or(l)
            })
            .filter(|l| !l.is_empty())
            .collect()
    }

    /// Conflict blocks in `file`, or what is wrong with its markers: every
    /// line starting with a marker character (generated lines never do) must
    /// be a whole marker of `size`, in the order git writes them.
    fn blocks(file: &[u8], size: usize, shows_base: bool) -> Result<usize, String> {
        let order: &[u8] = if shows_base { b"<|=>" } else { b"<=>" };
        let (mut next, mut done) = (0, 0);
        for l in lines(file) {
            let Some(c) = l.first().filter(|c| b"<|=>".contains(c)) else {
                continue;
            };
            let run = l.iter().take_while(|b| *b == c).count();
            let label = &l[run..];
            let labelled = match c {
                b'<' => label == b" ours" || label.starts_with(b" ours (yonk: "),
                b'|' => label == b" base",
                b'>' => label == b" theirs",
                _ => label.is_empty(),
            };
            if run != size || !labelled || *c != order[next] {
                return Err(format!("bad marker {:?}", String::from_utf8_lossy(l)));
            }
            next = (next + 1) % order.len();
            done += usize::from(next == 0);
        }
        if next != 0 {
            return Err("unfinished conflict block".to_owned());
        }
        Ok(done)
    }

    /// git's line merge of the bytes, independent of `run`.
    fn line_merge(v: &[Vec<u8>; 3], size: usize, style: ConflictStyle) -> Vec<u8> {
        let [b, o, t] = v
            .each_ref()
            .map(|v| v.iter().map(|b| *b as char).collect::<String>());
        let opts = line::MergeOptions {
            style,
            marker_size: size,
            diff_algorithm: GIT_MERGE_DIFF,
            level: GIT_MERGE_LEVEL,
        };
        let text = line::merge_lines_with_options(&b, &o, &t, &Default::default(), &opts).text;
        text.chars().map(|c| c as u8).collect()
    }

    #[derive(Default)]
    struct Seen {
        ext: [Cell<u32>; 5],
        clean: Cell<u32>,
        conflicted: Cell<u32>,
        non_utf8: Cell<u32>,
        non_utf8_conflicted: Cell<u32>,
        bad_setting: Cell<u32>,
        damaged: Cell<u32>,
        both_add: Cell<u32>,
        entity: Cell<u32>,
        parse_error: Cell<u32>,
    }

    fn count(c: &Cell<u32>, yes: bool) {
        c.set(c.get() + u32::from(yes));
    }

    fn check(case: &Case, seen: &Seen) -> Result<(), TestCaseError> {
        let v = case.versions();
        let [base, ours, theirs] = &v;
        let path = case.path();
        let (size_arg, size) = SIZES[case.size];
        let (style_arg, shows_base) = STYLES[case.style];
        let (clean, merged) = drive(&v, driver_args(&path, size_arg, style_arg));
        let shown = String::from_utf8_lossy(&merged);

        match blocks(&merged, size, shows_base) {
            Ok(n) => prop_assert_eq!(clean, n == 0, "{} conflict blocks:\n{}", n, shown),
            Err(e) => prop_assert!(false, "{e} (clean: {clean}):\n{shown}"),
        }

        let [in_base, in_ours, in_theirs] = v.each_ref().map(|v| content(v));
        let kept = content(&merged);
        let only = |side: &HashSet<&[u8]>, other: &HashSet<&[u8]>| {
            let mut new = 0;
            for l in side
                .iter()
                .filter(|l| !in_base.contains(*l) && !other.contains(*l))
            {
                new += 1;
                let l_shown = String::from_utf8_lossy(l);
                prop_assert!(
                    kept.contains(l),
                    "lost {l_shown:?} (clean: {clean}):\n{shown}"
                );
            }
            Ok(new)
        };
        let new_ours = only(&in_ours, &in_theirs)?;
        let new_theirs = only(&in_theirs, &in_ours)?;

        if ours == base {
            prop_assert!(clean && merged == *theirs, "not THEIRS:\n{shown}");
        }
        if theirs == base {
            prop_assert!(clean && merged == *ours, "not OURS:\n{shown}");
        }
        let damaged = case.damage.iter().any(|d| *d != Damage::None);
        let theirs_alone = |(_, [o, t]): &(usize, [Op; 2])| *o == Op::Keep && *t != Op::Keep;
        if !damaged && case.items.iter().any(theirs_alone) {
            prop_assert!(merged != *ours, "OURS untouched:\n{shown}");
        }

        // A bad setting is the default, not a failure.
        let bad_size = matches!(size_arg, Some("" | "-3" | "ten" | "0"));
        let bad_style = matches!(style_arg, Some("" | "diff4"));
        if bad_size || bad_style {
            let size_arg = if bad_size { Some("7") } else { size_arg };
            let style_arg = if bad_style { Some("merge") } else { style_arg };
            let want = drive(&v, driver_args(&path, size_arg, style_arg));
            prop_assert!(
                (clean, &merged) == (want.0, &want.1),
                "bad setting:\n{shown}"
            );
        }

        let text = v.each_ref().map(|v| std::str::from_utf8(v).ok());
        let utf8 = text.iter().all(Option::is_some);
        if !utf8 || EXTS[case.ext] == "xyz" {
            let style = style_arg.and_then(parse_style).unwrap_or_default();
            prop_assert!(merged == line_merge(&v, size, style), "not git's:\n{shown}");
        }

        if let [Some(b), Some(o), Some(t)] = text {
            let (r, _) = merge_one(Path::new(&path), b, o, t, &MergeOptions::default());
            count(&seen.entity, r.strategy == MergeStrategy::Entity);
            let parse_error = MergeStrategy::Line(FallbackReason::ParseError);
            count(&seen.parse_error, r.strategy == parse_error);
        }
        count(&seen.ext[case.ext], true);
        count(&seen.clean, clean);
        count(&seen.conflicted, !clean);
        count(&seen.non_utf8, !utf8);
        count(&seen.non_utf8_conflicted, !utf8 && !clean);
        count(&seen.bad_setting, bad_size || bad_style);
        count(&seen.damaged, damaged);
        count(&seen.both_add, new_ours > 0 && new_theirs > 0);
        Ok(())
    }

    #[test]
    fn exit_code_and_file_agree_and_no_side_is_lost() {
        isolated("exit_code_and_file_agree_and_no_side_is_lost", || {
            let config = config();
            let cases = config.cases;
            let seen = Seen::default();
            if let Err(e) = TestRunner::new(config).run(&case(), |c| check(&c, &seen)) {
                panic!("{e}");
            }
            // Not vacuous: the cases reach what the property is about.
            let mut reached = vec![
                ("clean", &seen.clean, 60),
                ("conflicted", &seen.conflicted, 60),
                ("not UTF-8", &seen.non_utf8, 20),
                ("not UTF-8 and conflicted", &seen.non_utf8_conflicted, 8),
                ("bad setting", &seen.bad_setting, 60),
                ("damaged", &seen.damaged, 50),
                ("lines from both sides", &seen.both_add, 100),
                ("entity merge", &seen.entity, 40),
                ("parse failure", &seen.parse_error, 8),
            ];
            reached.extend(EXTS.iter().zip(&seen.ext).map(|(e, n)| (*e, n, 25)));
            for (what, n, min) in reached {
                let (n, min) = (n.get(), min * (cases / 256));
                println!("reached {what}: {n} of {cases}, at least {min}");
                assert!(n >= min, "{what}: {n} of at least {min}");
            }
        });
    }

    /// One Latin-1 byte used to make the driver fail, so git kept OURS with
    /// no markers and THEIRS was lost.
    #[test]
    fn non_utf8_text_is_merged_line_by_line() {
        let out = isolated("non_utf8_text_is_merged_line_by_line", || {
            let base = b"# caf\xe9\na = 1\nb = 1\nc = 1\nd = 1\ne = 1\n".to_vec();
            let edit = |from: &str, to: &str| -> Vec<u8> {
                let text: String = base.iter().map(|b| *b as char).collect();
                text.replace(from, to).chars().map(|c| c as u8).collect()
            };
            let args = || driver_args("src/gen.py", None, None);

            let apart = [base.clone(), edit("a = 1", "a = 2"), edit("e = 1", "e = 3")];
            let want = b"# caf\xe9\na = 2\nb = 1\nc = 1\nd = 1\ne = 3\n";
            assert_eq!(drive(&apart, args()), (true, want.to_vec()));

            let clash = [base.clone(), edit("c = 1", "c = 2"), edit("c = 1", "c = 3")];
            let want = b"# caf\xe9\na = 1\nb = 1\n<<<<<<< ours\nc = 2\n=======\nc = 3\n>>>>>>> theirs\nd = 1\ne = 1\n";
            assert_eq!(drive(&clash, args()), (false, want.to_vec()));

            // `--dry-run` writes nothing; `--output` (jj) leaves OURS alone
            // and shows the base.
            let dry = MergeArgs {
                dry_run: true,
                json: true,
                ..args()
            };
            assert_eq!(drive(&clash, dry), (false, clash[1].clone()));
            let output = MergeArgs {
                output: Some("out.tmp".into()),
                ..args()
            };
            assert_eq!(drive(&clash, output), (false, clash[1].clone()));
            let out = std::fs::read("out.tmp").unwrap();
            assert_eq!(blocks(&out, 7, true), Ok(1));

            // git's own conflict style, asked for on a conflict.
            let set = Command::new("git")
                .args(["config", "merge.conflictStyle", "diff3"])
                .status();
            assert!(set.unwrap().success());
            let (clean, merged) = drive(&clash, args());
            assert_eq!((clean, blocks(&merged, 7, true)), (false, Ok(1)));
        });
        if let Some(out) = out {
            assert!(out.contains(r#""fallback_reason":"parse-error""#), "{out}");
        }
    }

    /// A binary file is never merged by lines: the driver fails and leaves
    /// OURS, and git reports the conflict.
    #[test]
    fn a_binary_file_is_still_an_error() {
        isolated("a_binary_file_is_still_an_error", || {
            for nul in 0..3 {
                let mut v = [b"\xe9\n1\n", b"\xe9\n2\n", b"\xe9\n3\n"].map(|v| v.to_vec());
                v[nul].push(0);
                write_versions(&v);
                assert!(run(driver_args("logo.bin", None, None)).is_err());
                for (file, bytes) in FILES.iter().zip(&v) {
                    assert_eq!(std::fs::read(file).unwrap(), *bytes, "{file}");
                }
            }
        });
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn setting_parsers_take_any_string(
            s in prop_oneof![
                any::<String>(),
                "[ \t]*-?[0-9]{0,30}[ \n]*",
                "[a-f0-9]{0,70} ?\\(?.{0,8}\\)?",
                "[ ]?(MERGE|z?diff[34]|higher|conflict)[\r\n]?",
            ],
            n in any::<usize>(),
            rev in "[a-f0-9]{7,40}",
        ) {
            parse_marker_size(&s);
            parse_style(&s);
            parse_bump_policy(&s);
            if let Some(found) = pick_label_rev(Some(&s)) {
                prop_assert!(s.contains(found));
            }
            prop_assert_eq!(parse_marker_size(&format!(" {n}\n")), n);
            let label = format!("{rev} ({s})");
            prop_assert_eq!(pick_label_rev(Some(&label)), Some(rev.as_str()));
        }
    }
}
