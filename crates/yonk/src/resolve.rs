//! `yonk resolve`: apply an agent's fix to one conflicted function, re-check
//! the file, and mark it resolved (bead yonk-dff.4).
//!
//! ```text
//! yonk resolve src/geo.py::area --with fix.py     # or --with - (stdin)
//! yonk resolve src/geo.py::area --take theirs     # ours | theirs | union (imports only)
//! yonk resolve src/geo.py --resolver 'my-agent'   # every function, unattended
//! yonk resolve src/geo.py c1=union c2=@fix.py c3='return 0'  # by short id
//! yonk resolve src/geo.py                         # no fix: from branch history
//! ```
//!
//! # Short ids
//!
//! `yonk conflicts <path>` numbers a file's conflicted entities `c1`, `c2`,
//! ... in packet order ([`short_ids`]); `--json` lists them under `ids`.
//! `yonk resolve <path> cN=<fix> ...` resolves several at once, each with
//! its own fix: `ours`, `theirs` or `union` take that side (as `--take`),
//! `@FILE` (or `@-` for stdin) reads the fix from a file (as `--with`), and
//! any other value is the fix text itself, verbatim. `<path>::cN` names an
//! entity by its id too, unless an entity is really called `cN`. Every id is
//! looked up, and every fix file read, before anything is written, so an
//! unknown id or a missing file changes nothing;
//! ids are renumbered once a fix is accepted, so read them again from
//! `yonk conflicts` before the next run.
//!
//! The target is a function (any entity) named in the file's conflict packet
//! (`yonk conflicts`, bead yonk-dff.3). Its conflict blocks are found by the
//! `(yonk: <entity>, ...)` note the merge driver put in their opening markers
//! (or, without it, by the packet's ours and theirs texts). The fix is the
//! entity's whole new text, like the packet's `ours` and `theirs`: it
//! replaces the entity's lines in the file, conflict blocks and the clean
//! lines around them alike.
//!
//! # No fix: the later side
//!
//! `yonk resolve <path>` with no fix looks at the branches' history
//! ([`later_side`], bead yonk-cw5k9.17). When one side's own commits since the
//! merge base once held the other side's exact file, byte for byte, that side
//! started from the other's work and changed it on purpose, so its whole
//! file is kept. That can be chance (two branches bump one version file), so
//! it counts only when the file is not in the merge base (`"guard":
//! "new-file"`) or when every file git leaves in conflict in this merge, at
//! least two, matches in the same direction (`"guard": "all-conflicts"`), or
//! when it is the only one and that side's file still has every word the other
//! side added, at least three of them long (`"guard": "all-kept"`). The
//! report names the side kept (`kept`), its commit that held the other
//! side's file (`held_at`) and the `reason`. Anything else stays a conflict:
//! no plain `git merge` in progress, a shallow clone, several merge bases, a
//! side that went back to an older version (also the one that held the other's
//! file: it undid that work), a file edited since the merge, or
//! one the checks below refuse. The error says which, and nothing is written.
//! It works on any text file, with or without a conflict packet. The merge
//! driver never does this: it sees three files and no history.
//!
//! When the whole files don't match like that, one commit may still have held
//! the other side's lines of every conflict in the file, with the same lines
//! around them ([`later_conflicts`], bead yonk-cw5k9.75). Then, if that side's
//! own file no longer has them anywhere and the other side never took them out
//! and put them back, only the conflicts are taken from the later side, and the
//! rest of the file stays as the merge wrote it (`"guard": "conflicts"`).
//!
//! # No fix: a deletion
//!
//! When one side deleted a Markdown file and the other only changed its blank
//! lines or table padding ([`format_only`], bead yonk-cw5k9.24), the same
//! command keeps the deletion ([`take_deletion`]): it removes the file and
//! reports `"guard": "format-only"` and `"deleted": true`. Git calls no merge
//! driver for such a file, so nothing can settle it earlier. It stays a
//! conflict outside a plain `git merge` with one merge base, when a rename or
//! a mode change is involved, or when the file was edited since the merge.
//!
//! # Checks
//!
//! Before anything is written, the new file is validated ([`validate`]):
//! it must parse, define no name more often than either side does, and use
//! no name one side renamed, deleted or stopped importing (the semantic
//! checks' broken references, [`yonk_core::checks::check`]). The merge
//! inputs come from the index (stages 1 to 3 of an unfinished `git merge`).
//! When other conflicts remain, the file cannot parse, so the check runs on
//! the file with every other conflict taken as ours, and only problems that
//! the fix itself brings (that the same file without the fix does not have,
//! or that name a symbol the fix uses) refuse it. The fix that resolves the
//! last conflict is checked on the whole file, strictly.
//!
//! A file that fails to parse without the fix too (other conflicts' sides
//! or the merge inputs themselves are broken) can't tell a broken fix from
//! a good one. Then the fix is put in place of the entity in ours, theirs
//! and base ([`parses_in_place`]): it is refused if it fails to parse in
//! every one of them that parses on its own (bead yonk-1tsx). An entity
//! that no such input holds (added on one side, and that side is broken)
//! is checked by adding the fix to the inputs that lack it instead
//! ([`parses_added`]: at the end of the file, or inside the entity's
//! parent class, where a Python member's fix is put at the indentation of
//! the side's members; bead yonk-db3u). While the
//! inputs parse, the last fix still needs the whole file to parse.
//!
//! A refused fix changes nothing: the command prints the reasons as JSON
//! and exits 2. With the global `--dry-run`, an accepted fix is reported
//! but nothing is written either; with several ids, each fix is still
//! checked on top of the ones accepted before it, as a real run would (so
//! the last one is held to the whole-file check). An accepted one is written, its packet entry is dropped,
//! and once the file holds no conflict at all its packet is removed and the
//! file is staged (`git add`), which marks it resolved for git.
//!
//! The file and its packet change together ([`save`], bead yonk-spkp):
//! each is replaced through a temp file and a rename, and if the packet
//! cannot be written (or removed) the file gets its old text back, so the
//! packet never describes conflicts the file no longer has. A `git add`
//! that fails (a held `index.lock`, say) is not silent: the report says
//! `"staged": false` with git's message under `stage_error`, stderr says
//! how to stage the file by hand, and the command exits 1.
//!
//! `--resolver <cmd>` runs `cmd` through the shell once per conflicted
//! entity, with the packet narrowed to that entity on stdin; its stdout is
//! the fix, checked as above. A resolver that fails refuses that entity.
//!
//! Without the index stages (a file merged outside `git merge`), the inputs
//! are rebuilt from the conflict blocks themselves. The checks then see only
//! what differs inside the blocks: a parse error or a duplicate is still
//! caught, a rename made by a clean part of the merge is not.

use std::borrow::Cow;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::{ArgGroup, Args, ValueEnum};
use serde_json::{json, Value};
use yonk_core::checks::{self, FindingKind};
use yonk_core::packet::{self, EntityConflict, Packet};
use yonk_core::parse::{parse_entities, parse_entities_many, same_name, shown_name};
use yonk_core::{Entity, EntityKind, Language};

use crate::absorbed::{later_conflicts, later_side, Guard, Kept, SideText};

#[path = "format_only.rs"]
mod format_only;

#[derive(Args, Debug)]
#[command(group(ArgGroup::new("fix").args(["with", "take", "resolver"])))]
pub struct ResolveArgs {
    /// `<path>::<entity>` (as `yonk conflicts` lists it, or its short id
    /// `<path>::c1`), or just `<path>` with `--resolver` or short-id fixes.
    target: String,
    /// Fixes by the short ids `yonk conflicts <path>` shows: `c1=ours`,
    /// `c2=theirs`, `c3=union`, `c4=@fix.py` (`@-`: stdin), or `c5='<text>'`.
    #[arg(value_name = "ID=FIX", conflicts_with = "fix")]
    fixes: Vec<String>,
    /// The entity's new text: a file, or `-` for stdin.
    #[arg(long, value_name = "FILE|-")]
    with: Option<String>,
    /// Take one side as is; `union` keeps both sides' lines (imports only).
    #[arg(long, value_enum)]
    take: Option<Take>,
    /// Command that reads the entity's conflict packet on stdin and prints
    /// the fix; run through the shell.
    #[arg(long, value_name = "CMD")]
    resolver: Option<String>,
    /// Set by the global `--dry-run`: check the fix, write nothing.
    #[arg(skip)]
    pub(crate) dry_run: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Take {
    Ours,
    Theirs,
    Union,
}

/// Where one entity's fix comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Fix {
    /// A file, or `-` for stdin.
    With(String),
    Take(Take),
    Resolver(String),
    /// The fix text itself.
    Text(String),
}

/// Short ids (`c1`, `c2`, ...) of the packet's conflicted entities, in
/// packet order, each entity once: what `yonk conflicts` shows and
/// `yonk resolve <path> c1=...` takes.
pub(crate) fn short_ids(conflicts: &[EntityConflict]) -> Vec<(String, &str)> {
    let mut out: Vec<(String, &str)> = Vec::new();
    for name in conflicts.iter().filter_map(|c| c.entity.as_deref()) {
        if !out.iter().any(|(_, n)| *n == name) {
            out.push((format!("c{}", out.len() + 1), name));
        }
    }
    out
}

/// `c1` is a short id: `c` and a positive number.
fn is_short_id(s: &str) -> bool {
    s.strip_prefix('c').is_some_and(|n| {
        !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit())
    })
}

/// One `ID=FIX` argument.
fn parse_fix_arg(arg: &str) -> Result<(&str, Fix)> {
    let Some((id, value)) = arg.split_once('=') else {
        bail!("`{arg}` is not ID=FIX (for example c1=ours, c2=@fix.py or c3='<text>')");
    };
    if !is_short_id(id) {
        bail!("`{id}` is not a short id like c1 (`yonk conflicts <path>` lists them)");
    }
    let fix = match value {
        "ours" => Fix::Take(Take::Ours),
        "theirs" => Fix::Take(Take::Theirs),
        "union" => Fix::Take(Take::Union),
        "" | "@" => bail!(
            "{id} has an empty fix; to delete the entity, give {id}=@/dev/null or an empty file"
        ),
        v => match v.strip_prefix('@') {
            Some(src) => Fix::With(src.to_owned()),
            None => Fix::Text(v.to_owned()),
        },
    };
    Ok((id, fix))
}

/// The entities to resolve, in order, each with its short id when it was
/// named by one, and its fix. Every name is checked before anything runs.
fn plan(
    rel: &str,
    entity: Option<&str>,
    args: &ResolveArgs,
    packet: &Packet,
) -> Result<Vec<(Option<String>, String, Fix)>> {
    let ids = short_ids(&packet.conflicts);
    let open = || {
        if ids.is_empty() {
            "none".to_owned()
        } else {
            ids.iter()
                .map(|(id, n)| format!("{} ({id})", shown_name(rel, n)))
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    let by_id = |id: &str| {
        ids.iter()
            .find(|(i, _)| i == id)
            .map(|(_, n)| (*n).to_owned())
    };
    let spelled = |e: &str| {
        let mut names = packet.conflicts.iter().filter_map(|c| c.entity.as_deref());
        names.find(|n| same_name(rel, n, e)).map(str::to_owned)
    };
    if !args.fixes.is_empty() {
        let mut jobs: Vec<(Option<String>, String, Fix)> = Vec::new();
        for arg in &args.fixes {
            let (id, fix) = parse_fix_arg(arg)?;
            let Some(name) = by_id(id) else {
                bail!("{rel} has no conflict {id} (open: {})", open());
            };
            if jobs.iter().any(|(i, _, _)| i.as_deref() == Some(id)) {
                bail!("{id} is given twice");
            }
            if fix == Fix::With("-".into())
                && jobs.iter().any(|(_, _, f)| *f == Fix::With("-".into()))
            {
                bail!("only one fix can come from stdin (`@-`)");
            }
            jobs.push((Some(id.to_owned()), name, fix));
        }
        // Read every fix file now, so a missing one fails before any write.
        for (_, _, fix) in &mut jobs {
            if let Fix::With(src) = fix {
                *fix = Fix::Text(read_fix(src)?);
            }
        }
        return Ok(jobs);
    }
    let fix = match (&args.with, args.take, &args.resolver) {
        (Some(src), _, _) => Fix::With(src.clone()),
        (_, Some(take), _) => Fix::Take(take),
        (_, _, Some(cmd)) => Fix::Resolver(cmd.clone()),
        _ => bail!("give a fix: --with, --take, --resolver, or short ids like c1=ours"),
    };
    match entity {
        Some(e)
            if packet
                .conflicts
                .iter()
                .any(|c| c.entity.as_deref() == Some(e)) =>
        {
            Ok(vec![(None, e.to_owned(), fix)])
        }
        Some(e) => match by_id(e) {
            Some(name) => Ok(vec![(Some(e.to_owned()), name, fix)]),
            // `C['k']` as the source spells it, or as an older packet does.
            None if spelled(e).is_some() => {
                Ok(spelled(e).map(|n| (None, n, fix)).into_iter().collect())
            }
            None => bail!("{rel} has no open conflict in `{e}` (open: {})", open()),
        },
        None => Ok(packet
            .conflicts
            .iter()
            .filter_map(|c| c.entity.clone())
            .map(|n| (None, n, fix.clone()))
            .collect()),
    }
}

pub fn run(args: ResolveArgs) -> Result<ExitCode> {
    let (path_arg, entity) = match args.target.split_once("::") {
        Some((p, e)) => (p, Some(e)),
        None => (args.target.as_str(), None),
    };
    if entity.is_some() && !args.fixes.is_empty() {
        bail!("give either <path>::<entity> with one fix, or <path> with ID=FIX arguments");
    }
    if entity.is_none() && args.resolver.is_none() && args.fixes.is_empty() {
        return take_later_side(path_arg, args.dry_run);
    }
    let repo = Repo::open()?;
    let rel = repo.rel(path_arg)?;
    let file = repo.top.join(&rel);
    let packet_path = packet::packet_file(&repo.git_dir, &rel)
        .with_context(|| format!("not a path in the repository: {path_arg}"))?;
    let mut raw: Value = match std::fs::read_to_string(&packet_path) {
        Ok(t) => serde_json::from_str(&t)
            .with_context(|| format!("reading {}", packet_path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!("no conflict packet for {rel} (`yonk conflicts` lists the open ones)")
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", packet_path.display())),
    };
    if !raw.get("conflicts").is_some_and(Value::is_array) {
        bail!(
            "the conflict packet of {rel} has no per-entity conflicts (an older yonk wrote it); \
             redo the merge or edit the file by hand"
        );
    }
    let mut packet: Packet = serde_json::from_value(raw.clone())
        .with_context(|| format!("reading {}", packet_path.display()))?;
    let jobs = plan(&rel, entity, &args, &packet)?;
    let lang = packet
        .language
        .as_deref()
        .and_then(|_| Language::from_path(Path::new(&rel)));
    let stages = repo.stages(&rel);
    let mut reports = Vec::with_capacity(jobs.len());
    let mut refused = false;
    let mut stage_failed = false;
    // The file as the fixes accepted so far leave it: each fix is applied
    // and checked on top of the earlier ones, with or without `--dry-run`.
    let mut text =
        std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
    for (id, name, how) in &jobs {
        let Some(idx) = packet
            .conflicts
            .iter()
            .position(|c| c.entity.as_deref() == Some(name))
        else {
            continue;
        };
        let fix = match how {
            Fix::With(src) => Ok(read_fix(src)?),
            Fix::Take(take) => take_side(&packet.conflicts[idx], *take),
            Fix::Resolver(cmd) => run_resolver(cmd, &packet, idx),
            Fix::Text(t) => Ok(t.clone()),
        };
        let ctx = Ctx {
            lang,
            size: packet.marker_size,
            stages: stages.as_ref(),
        };
        let outcome = fix.and_then(|fix| resolve(&ctx, &text, &packet.conflicts[idx], &fix));
        let mut report = json!({ "path": rel, "entity": name });
        if let Cow::Owned(shown) = shown_name(&rel, name) {
            report["display"] = shown.into();
        }
        if let Some(id) = id {
            report["id"] = id.as_str().into();
        }
        match outcome {
            Err(reasons) => {
                refused = true;
                report["status"] = "refused".into();
                report["reasons"] = Value::Array(reasons);
            }
            Ok(done) => {
                packet.conflicts.remove(idx);
                let clean = packet::is_resolved(&done.text, packet.marker_size);
                let mut staged = false;
                let mut stage_error = None;
                if !clean {
                    relocate(&mut packet, &done.text);
                }
                if args.dry_run {
                    // Report the outcome; leave the file and packet alone.
                    // The next fix is still checked on top of this one.
                } else if clean {
                    save(&file, &text, &done.text, &packet_path, None, &repo.git_dir)?;
                    match repo.stage(&rel) {
                        Ok(()) => staged = true,
                        Err(e) => {
                            eprintln!(
                                "yonk: {rel} is resolved but `git add` failed: {e}\n\
                                 yonk: stage it yourself: git add -- {rel}"
                            );
                            stage_error = Some(e);
                        }
                    }
                } else {
                    update_raw(&mut raw, &packet, &done.text);
                    save(
                        &file,
                        &text,
                        &done.text,
                        &packet_path,
                        Some(&raw),
                        &repo.git_dir,
                    )?;
                }
                report["status"] = if args.dry_run {
                    "would-resolve"
                } else {
                    "resolved"
                }
                .into();
                report["remaining"] = packet
                    .conflicts
                    .iter()
                    .map(|c| c.entity.clone().unwrap_or_else(|| "(lines)".into()))
                    .collect::<Vec<_>>()
                    .into();
                report["clean"] = clean.into();
                report["staged"] = staged.into();
                if let Some(e) = stage_error {
                    stage_failed = true;
                    report["stage_error"] = e.into();
                }
                if !done.warnings.is_empty() {
                    report["warnings"] = done.warnings.into();
                }
                text = done.text;
                if clean {
                    reports.push(report);
                    break;
                }
            }
        }
        reports.push(report);
    }
    let out = if entity.is_some() && reports.len() == 1 {
        reports.pop().unwrap_or_default()
    } else {
        Value::Array(reports)
    };
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(if refused {
        ExitCode::from(2)
    } else if stage_failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// `yonk resolve <path>` with no fix: keep a deletion the other side only
/// reformatted against, or the side that branch history shows to be the later
/// one (of the file, else of its conflicts), or say why the file stays a
/// conflict.
fn take_later_side(path_arg: &str, dry_run: bool) -> Result<ExitCode> {
    let repo = Repo::open()?;
    let rel = repo.rel(path_arg)?;
    let packet_path = packet::packet_file(&repo.git_dir, &rel)
        .with_context(|| format!("not a path in the repository: {path_arg}"))?;
    if let Some(code) = take_deletion(&repo, &rel, &packet_path, dry_run)? {
        return Ok(code);
    }
    let later = match later_side(&repo.top, &rel) {
        Ok(Ok(later)) => check_later_side(&repo, &rel, &packet_path, later.kept)
            .map(|()| (later.kept, later.held_at, Some(later.guard), None)),
        Ok(Err(why)) => match check_later_conflicts(&repo, &rel, &packet_path) {
            Ok((kept, held_at, text)) => Ok((kept, held_at, None, Some(text))),
            Err(too) => Err(format!("{why}; nor do its conflicts alone: {too}")),
        },
        Err(e) => Err(format!("{e:#}")),
    };
    let (side, held_at, guard, text) = match later {
        Ok(later) => later,
        Err(why) => bail!(
            "{rel} stays a conflict; branch history does not settle it: {why}\n\
             name the entity: yonk resolve <path>::<entity>, or give short ids: \
             yonk resolve <path> c1=ours c2=@fix.py (only --resolver takes a whole file)"
        ),
    };
    let (kept, other) = (side.label(), side.other().label());
    let mut stage_error = None;
    if !dry_run {
        match &text {
            Some(text) => write_atomic(&repo.top.join(&rel), text.as_bytes())
                .with_context(|| format!("writing {rel}"))?,
            None => {
                repo.git(&["checkout", &format!("--{kept}"), "--", &rel])
                    .map_err(|e| anyhow::anyhow!("taking {kept} of {rel}: {e}"))?;
            }
        }
        if let Err(e) = repo.stage(&rel) {
            eprintln!(
                "yonk: {rel} is resolved but `git add` failed: {e}\n\
                 yonk: stage it yourself: git add -- {rel}"
            );
            stage_error = Some(e);
        }
        match packet::remove_packet(&repo.git_dir, &packet_path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("removing {}", packet_path.display()));
            }
            _ => {}
        }
    }
    let short = held_at.get(..12).unwrap_or(&held_at);
    let (guard, reason) = match guard {
        Some(guard) => {
            let (guard, proof) = match guard {
                Guard::NewFile => ("new-file", "the file is not in the merge base"),
                Guard::AllConflicts => (
                    "all-conflicts",
                    "every file git leaves in conflict in this merge matches the same way",
                ),
                Guard::NewFileToo => (
                    "new-file-same-commit",
                    "a new file, also in conflict, matches the same way at that commit",
                ),
                Guard::AllKept => (
                    "all-kept",
                    "the later file still has all that the other side's edit added",
                ),
            };
            let reason = format!(
                "kept {kept}: its commit {short} held {other}' exact file and later commits \
                 changed it; {proof}"
            );
            (guard, reason)
        }
        None => (
            "conflicts",
            format!(
                "kept {kept} in each conflict: its commit {short} held {other}' exact lines of \
                 every conflict at the same place, and {kept} has them nowhere now; {other} never \
                 took them out and put them back; the rest is as the merge wrote it"
            ),
        ),
    };
    let mut report = json!({
        "path": rel,
        "status": if dry_run { "would-resolve" } else { "resolved" },
        "kept": kept,
        "held_at": held_at,
        "guard": guard,
        "remaining": [],
        "clean": true,
        "staged": !dry_run && stage_error.is_none(),
        "reason": reason,
    });
    let failed = stage_error.is_some();
    if let Some(e) = stage_error {
        report["stage_error"] = e.into();
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// Settles a Markdown file that one side deleted and the other only
/// reformatted: the deletion is kept. `None` when `rel` is no Markdown file
/// that exactly one side deleted; an error says why such a file stays a
/// conflict, and then nothing was written.
fn take_deletion(
    repo: &Repo,
    rel: &str,
    packet_path: &Path,
    dry_run: bool,
) -> Result<Option<ExitCode>> {
    if !format_only::is_markdown(rel) {
        return Ok(None);
    }
    let Ok(list) = repo.git(&["ls-files", "-u", "-z", "--", rel]) else {
        return Ok(None);
    };
    // `<mode> <id> <stage>\t<path>`; a directory lists the files in it.
    let mut stages: [Option<(&str, &str)>; 3] = [None; 3];
    for entry in list.split('\0') {
        let Some((meta, file)) = entry.split_once('\t') else {
            continue;
        };
        if let [mode, id, stage] = meta.split(' ').collect::<Vec<_>>()[..] {
            let slot = stage.parse().ok().and_then(|n: usize| n.checked_sub(1));
            if let Some(slot) = slot.and_then(|n| stages.get_mut(n)).filter(|_| file == rel) {
                *slot = Some((mode, id));
            }
        }
    }
    let (kept, base, left) = match stages {
        [Some(base), None, Some(theirs)] => (Kept::Ours, base, theirs),
        [Some(base), Some(ours), None] => (Kept::Theirs, base, ours),
        _ => return Ok(None),
    };
    if let Err(why) = check_deletion(repo, rel, kept, base, left) {
        bail!(
            "{rel} stays a conflict; {} deleted it, but {why}\n\
             to accept the deletion: git rm -- {rel}; to keep the file: git add -- {rel}",
            kept.label()
        );
    }
    if !dry_run {
        repo.git(&["rm", "-q", "--", rel])
            .map_err(|e| anyhow::anyhow!("removing {rel}: {e}"))?;
        match packet::remove_packet(&repo.git_dir, packet_path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("removing {}", packet_path.display()));
            }
            _ => {}
        }
    }
    let (side, other) = (kept.label(), kept.other().label());
    let report = json!({
        "path": rel,
        "status": if dry_run { "would-resolve" } else { "resolved" },
        "kept": side,
        "guard": "format-only",
        "deleted": true,
        "remaining": [],
        "clean": true,
        "staged": !dry_run,
        "reason": format!(
            "kept {side}: it deleted the file, and {other} changed only blank lines or table \
             padding in it"
        ),
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(Some(ExitCode::SUCCESS))
}

/// Whether the deletion of `rel` by `kept` loses nothing: the index holds
/// what one plain merge of two branches left, the file is still the other
/// side's, and that is `base` in another layout. `base` and `left` (the
/// surviving side) are the index entries, as mode and blob id.
fn check_deletion(
    repo: &Repo,
    rel: &str,
    kept: Kept,
    base: (&str, &str),
    left: (&str, &str),
) -> Result<(), String> {
    let git_path = |name: &str| {
        repo.git(&["rev-parse", "--git-path", name])
            .map(|p| repo.top.join(p))
    };
    let heads = std::fs::read_to_string(git_path("MERGE_HEAD")?)
        .map_err(|_| "no `git merge` is in progress")?;
    let [theirs] = heads.lines().collect::<Vec<_>>()[..] else {
        return Err("the merge in progress has more than two sides".into());
    };
    if git_path("rebase-merge")?.exists() || git_path("rebase-apply")?.exists() {
        return Err("a rebase is in progress".into());
    }
    let bases = repo
        .git(&["merge-base", "--all", "HEAD", theirs])
        .map_err(|_| "the two sides have no merge base")?;
    let [fork] = bases.lines().collect::<Vec<_>>()[..] else {
        return Err("the two sides have several merge bases, not exactly one".into());
    };
    // After a rename git lists the same stages under the new name, which the
    // base (and the side that renamed nothing) does not have.
    let (deleter, keeper) = match kept {
        Kept::Ours => ("HEAD", theirs),
        Kept::Theirs => (theirs, "HEAD"),
    };
    for (commit, want) in [(fork, Some(base)), (keeper, Some(left)), (deleter, None)] {
        // `<mode> <type> <id>\t<path>`
        let held = repo.git(&["ls-tree", "-z", "--full-tree", commit, "--", rel])?;
        let same = match want {
            Some((mode, id)) => held == format!("{mode} blob {id}\t{rel}\0"),
            None => held.is_empty(),
        };
        if !same {
            return Err("the branches hold something else there (was it renamed?)".into());
        }
    }
    if base.0 != left.0 || !matches!(base.0, "100644" | "100755") {
        return Err(format!(
            "{} changed its file mode, or it is no regular file",
            kept.other().label()
        ));
    }
    let now = repo
        .git(&["hash-object", "--", rel])
        .map_err(|e| format!("the file cannot be read: {e}"))?;
    if now != left.1 {
        return Err("it was edited since the merge, and that work would be lost".into());
    }
    let survivor = match kept {
        Kept::Ours => 3,
        Kept::Theirs => 2,
    };
    let (Some(before), Some(after)) = (repo.blob(1, rel), repo.blob(survivor, rel)) else {
        return Err("a version of it is not UTF-8 text".into());
    };
    if !format_only::only_reformatted(&before, &after) {
        return Err(format!(
            "{} changed more in it than blank lines and table padding",
            kept.other().label()
        ));
    }
    Ok(())
}

/// Whether the whole file of `kept` may replace the conflicted file: nobody
/// has worked on that since the merge, and `kept` passes the checks every
/// other fix does.
fn check_later_side(repo: &Repo, rel: &str, packet_path: &Path, kept: Kept) -> Result<(), String> {
    let text = std::fs::read_to_string(repo.top.join(rel))
        .map_err(|e| format!("the file cannot be read as text: {e}"))?;
    let size = std::fs::read_to_string(packet_path)
        .ok()
        .and_then(|t| serde_json::from_str::<Packet>(&t).ok())
        .map_or(0, |p| p.marker_size);
    if packet::is_resolved(&text, size) {
        return Err(format!(
            "it holds no conflict markers any more; if it is resolved, stage it: git add -- {rel}"
        ));
    }
    // Git keeps what the merge wrote, markers included, as `AUTO_MERGE`.
    if let Ok(merged) = repo.git(&["rev-parse", "-q", "--verify", &format!("AUTO_MERGE:{rel}")]) {
        if repo.git(&["hash-object", "--", rel])? != merged {
            return Err("it was edited since the merge, and that work would be lost".into());
        }
    }
    let Some([base, ours, theirs]) = repo.stages(rel) else {
        return Err("a side of it is not UTF-8 text".into());
    };
    let side = match kept {
        Kept::Ours => &ours,
        Kept::Theirs => &theirs,
    };
    if let Some(lang) = Language::from_path(Path::new(rel)) {
        validate(lang, &base, &ours, &theirs, side).map_err(|rej| {
            format!(
                "{} is the later side, but the checks refuse it ({})",
                kept.label(),
                rej.label()
            )
        })?;
    }
    Ok(())
}

/// The conflicts of `rel` settled by history ([`later_conflicts`]): the side
/// kept, its commit, and the checked file; or why there is no answer.
fn check_later_conflicts(
    repo: &Repo,
    rel: &str,
    packet_path: &Path,
) -> Result<(Kept, String, String), String> {
    let text = std::fs::read_to_string(repo.top.join(rel))
        .map_err(|e| format!("the file cannot be read as text: {e}"))?;
    let size = marker_len(
        std::fs::read_to_string(packet_path)
            .ok()
            .and_then(|t| serde_json::from_str::<Packet>(&t).ok())
            .map_or(0, |p| p.marker_size),
    );
    // Only the file exactly as the merge wrote it: its blocks are then the
    // merge's own, and no work on it is lost.
    let merged = repo
        .git(&["rev-parse", "-q", "--verify", &format!("AUTO_MERGE:{rel}")])
        .map_err(|_| "git kept no copy of what the merge wrote (`AUTO_MERGE`)".to_owned())?;
    if repo.git(&["hash-object", "--", rel])? != merged {
        return Err("it was edited since the merge, and that work would be lost".into());
    }
    let Some([base, ours, theirs]) = repo.stages(rel) else {
        return Err("a side of it is not UTF-8 text".into());
    };
    if [&base, &ours, &theirs]
        .iter()
        .any(|v| v.split_inclusive('\n').any(|l| is_any_marker(l, size)))
    {
        return Err("a version of it has lines that look like conflict markers".into());
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let found = blocks(&lines, size);
    let sides = [Side::Ours, Side::Theirs].map(|side| {
        let (text, map) = side_view(&lines, &found, side);
        let conflicts = found
            .iter()
            .map(|b| {
                let inside = if side == Side::Ours {
                    b.ours()
                } else {
                    b.theirs()
                };
                let start = map.partition_point(|&l| l < inside.start);
                start..map.partition_point(|&l| l < inside.end)
            })
            .collect();
        SideText { text, conflicts }
    });
    let (kept, held_at) =
        later_conflicts(&repo.top, rel, &sides).map_err(|e| format!("{e:#}"))??;
    let [ours_view, theirs_view] = sides;
    let result = match kept {
        Kept::Ours => ours_view.text,
        Kept::Theirs => theirs_view.text,
    };
    if result.split_inclusive('\n').any(|l| is_any_marker(l, size)) {
        return Err("conflict markers are left that it cannot place".into());
    }
    if let Some(lang) = Language::from_path(Path::new(rel)) {
        validate(lang, &base, &ours, &theirs, &result).map_err(|rej| {
            format!(
                "{} is the later side, but the checks refuse the result ({})",
                kept.label(),
                rej.label()
            )
        })?;
    }
    Ok((kept, held_at, result))
}

/// Write an accepted fix: `new` to `file` and, while conflicts remain,
/// `packet` to `packet_path`; once the file is clean (`packet` is `None`)
/// the packet is removed instead. Each file is replaced through a temp file
/// and a rename, so a reader never sees half of one. The two go together:
/// the packet's temp file is written before the file is touched, and when
/// the packet's step fails after the file was replaced, the file gets its
/// `old` text back. On an error the file and its packet are as they were
/// (up to a failed restore, which the error then names).
fn save(
    file: &Path,
    old: &str,
    new: &str,
    packet_path: &Path,
    packet: Option<&Value>,
    git_dir: &Path,
) -> Result<()> {
    let staged_packet = match packet {
        Some(value) => {
            let mut text = serde_json::to_string_pretty(value)?;
            text.push('\n');
            Some(
                stage_temp(packet_path, text.as_bytes())
                    .with_context(|| format!("writing {}", packet_path.display()))?,
            )
        }
        None => None,
    };
    if let Err(e) = write_atomic(file, new.as_bytes()) {
        if let Some(tmp) = &staged_packet {
            let _ = std::fs::remove_file(tmp);
        }
        return Err(e).with_context(|| format!("writing {}", file.display()));
    }
    let packet_step = match &staged_packet {
        Some(tmp) => std::fs::rename(tmp, packet_path)
            .inspect_err(|_| {
                let _ = std::fs::remove_file(tmp);
            })
            .with_context(|| format!("writing {}", packet_path.display())),
        None => match packet::remove_packet(git_dir, packet_path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(e).with_context(|| format!("removing {}", packet_path.display()))
            }
            _ => Ok(()),
        },
    };
    if let Err(e) = packet_step {
        return Err(match write_atomic(file, old.as_bytes()) {
            Ok(()) => e.context(format!("{} was left as it was", file.display())),
            Err(r) => e.context(format!(
                "and restoring {} failed too ({r}); it holds the fix while its packet does not know",
                file.display()
            )),
        });
    }
    Ok(())
}

/// What one resolution needs besides the file and the fix.
struct Ctx<'a> {
    /// `None`: a line-level file, nothing to validate.
    lang: Option<Language>,
    size: usize,
    /// Base, ours and theirs from the index, when there.
    stages: Option<&'a [String; 3]>,
}

/// An accepted fix: the new file text.
#[derive(Debug)]
struct Resolved {
    text: String,
    warnings: Vec<String>,
}

fn reason(kind: &str, message: impl Into<String>) -> Value {
    json!({ "kind": kind, "message": message.into() })
}

/// Apply `fix` to `entry`'s conflict in `text` and check the result.
fn resolve(
    ctx: &Ctx,
    text: &str,
    entry: &EntityConflict,
    fix: &str,
) -> Result<Resolved, Vec<Value>> {
    let size = marker_len(ctx.size);
    if fix.split_inclusive('\n').any(|l| is_any_marker(l, size)) {
        return Err(vec![reason(
            "conflict-markers",
            "the fix still holds conflict markers",
        )]);
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let blocks = blocks(&lines, size);
    let targets = target_blocks(&lines, &blocks, entry);
    let name = entry.entity.as_deref().unwrap_or("");
    if targets.is_empty() {
        return Err(vec![reason(
            "not-found",
            format!("no conflict block of `{name}` is left in the file"),
        )]);
    }
    let region = region(&lines, &blocks, &targets, ctx.lang, entry)
        .map_err(|m| vec![reason("not-found", m)])?;
    let rest = &lines[region.last + 1..];
    let mut new = String::with_capacity(text.len() + fix.len());
    lines[..region.first].iter().for_each(|l| new.push_str(l));
    // Blank lines the blocks hold around the entity separate it from its
    // neighbours: they stay, unless the fix deletes it or brings its own.
    let blank = |l: Option<&str>| l.map_or(true, |l| l.trim().is_empty());
    if !blank(fix.lines().next()) {
        region.above.iter().for_each(|&i| new.push_str(lines[i]));
    }
    new.push_str(fix);
    let below: &[usize] = if blank(fix.lines().last()) {
        &[]
    } else {
        &region.below
    };
    if !fix.is_empty() && !fix.ends_with('\n') && !(below.is_empty() && rest.is_empty()) {
        new.push('\n');
    }
    below.iter().for_each(|&i| new.push_str(lines[i]));
    rest.iter().for_each(|l| new.push_str(l));
    let warnings = match ctx.lang {
        Some(lang) => check(lang, ctx, text, &new, entry, fix)?,
        None => Vec::new(),
    };
    Ok(Resolved {
        text: new,
        warnings,
    })
}

/// Validate `new` (the file with the fix) against the merge inputs.
fn check(
    lang: Language,
    ctx: &Ctx,
    old: &str,
    new: &str,
    entry: &EntityConflict,
    fix: &str,
) -> Result<Vec<String>, Vec<Value>> {
    let size = marker_len(ctx.size);
    let rebuilt;
    let [base, ours, theirs] = match ctx.stages {
        Some([b, o, t]) => [b.as_str(), o.as_str(), t.as_str()],
        None => {
            rebuilt = [
                side_text(old, size, Side::Base),
                side_text(old, size, Side::Ours),
                side_text(old, size, Side::Theirs),
            ];
            [
                rebuilt[0].as_str(),
                rebuilt[1].as_str(),
                rebuilt[2].as_str(),
            ]
        }
    };
    let strict = packet::is_resolved(new, size);
    let probe = if strict {
        new.to_owned()
    } else {
        side_text(new, size, Side::Ours)
    };
    let (verdict, [ours_parses, theirs_parses]) =
        validate_with_inputs(lang, base, ours, theirs, &probe);
    let Err(rej) = verdict else {
        return Ok(Vec::new());
    };
    let broken = |merged: &str| -> Vec<checks::Finding> {
        checks::check(lang, base, ours, theirs, merged)
            .into_iter()
            .filter(|f| f.kind == FindingKind::BrokenReference)
            .collect()
    };
    let unresolved = |found: Vec<checks::Finding>| -> Vec<Value> {
        found
            .into_iter()
            .map(|f| json!({ "kind": rej.label(), "symbol": f.symbol, "message": f.message }))
            .collect()
    };
    let refuse = |rej: Rejection| -> Vec<Value> {
        let msg = match rej {
            Rejection::ParseError => "the file does not parse with this fix",
            Rejection::DuplicateDefinition => {
                "a name is now defined more often than on either side"
            }
            Rejection::UnresolvedName => "the fix uses a name that one side renamed or removed",
        };
        vec![reason(rej.label(), msg)]
    };
    let before = side_text(old, size, Side::Ours);
    // The last fix is held to a clean parse while the inputs parse; else,
    // when the file fails to parse without the fix too, the fix is blamed
    // only if it fails to parse in place of the entity in a merge input.
    // Whether ours and theirs parse is known from `validate` above: they
    // are not parsed again (bead yonk-942g), nor is the file without the
    // fix when it is the same text as one of them (often: the ours view of
    // a file whose other conflicts are all still open is ours).
    let before_parses = || {
        if before == ours {
            ours_parses
        } else if before == theirs {
            theirs_parses
        } else {
            parses(lang, &before)
        }
    };
    let excusable = || (!strict || !(ours_parses && theirs_parses)) && !before_parses();
    if rej == Rejection::ParseError && excusable() {
        let sides = [base, ours, theirs];
        let known = [None, Some(ours_parses), Some(theirs_parses)];
        let (verdict, added) = match parses_in_place(lang, sides, known, entry, fix) {
            Some(v) => (Some(v), false),
            None => (parses_added(lang, sides, known, entry, fix), true),
        };
        return match verdict {
            Some(false) if added => Err(vec![reason(
                rej.label(),
                "the fix does not parse added to a side that lacks the entity",
            )]),
            Some(false) => Err(vec![reason(
                rej.label(),
                "the fix does not parse in place of the entity on either side",
            )]),
            Some(true) if added => Ok(vec![format!(
                "{}: the rest of the file does not parse either; the fix parses added to a side that lacks the entity",
                rej.label()
            )]),
            Some(true) => Ok(vec![format!(
                "{}: the rest of the file does not parse either; the fix parses in place on one side",
                rej.label()
            )]),
            None => Ok(vec![format!(
                "{}: the rest of the file does not parse either, and no side could hold the fix to check it",
                rej.label()
            )]),
        };
    }
    if strict {
        let found = broken(&probe);
        return Err(if rej == Rejection::UnresolvedName && !found.is_empty() {
            unresolved(found)
        } else {
            refuse(rej)
        });
    }
    // Other conflicts remain: blame the fix only for what it brings.
    if rej == Rejection::UnresolvedName {
        let had = broken(&before);
        let blamed: Vec<checks::Finding> = broken(&probe)
            .into_iter()
            .filter(|f| !had.contains(f) || uses(fix, &f.symbol))
            .collect();
        return if blamed.is_empty() {
            Ok(vec![note(rej)])
        } else {
            Err(unresolved(blamed))
        };
    }
    match validate(lang, base, ours, theirs, &before) {
        Err(r) if r == rej => Ok(vec![note(rej)]),
        _ => Err(refuse(rej)),
    }
}

/// Why [`validate`] refused a resolved file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rejection {
    /// The file does not parse.
    ParseError,
    /// It defines a name more often than ours or theirs does.
    DuplicateDefinition,
    /// It uses a name one side renamed, deleted or stopped importing.
    UnresolvedName,
}

impl Rejection {
    fn label(self) -> &'static str {
        match self {
            Rejection::ParseError => "parse-error",
            Rejection::DuplicateDefinition => "duplicate-definition",
            Rejection::UnresolvedName => "unresolved-name",
        }
    }
}

/// Check a resolved file against the merge inputs: it parses, adds no
/// duplicate definition, and the semantic checks find no broken reference.
/// Inputs that don't parse can't be compared against: only a `merged`
/// that fails to parse is refused.
fn validate(
    lang: Language,
    base: &str,
    ours: &str,
    theirs: &str,
    merged: &str,
) -> Result<(), Rejection> {
    validate_with_inputs(lang, base, ours, theirs, merged).0
}

/// [`validate`], also telling whether ours and theirs each parse on their
/// own, so a caller that needs to know does not parse them again.
fn validate_with_inputs(
    lang: Language,
    base: &str,
    ours: &str,
    theirs: &str,
    merged: &str,
) -> (Result<(), Rejection>, [bool; 2]) {
    let [o, t, m] = parse_entities_many(lang, [ours, theirs, merged]);
    let inputs = [o.is_ok(), t.is_ok()];
    let Ok(m) = m else {
        return (Err(Rejection::ParseError), inputs);
    };
    let (Ok(o), Ok(t)) = (o, t) else {
        return (Ok(()), inputs);
    };
    if duplicates_added(&o, &t, &m) {
        return (Err(Rejection::DuplicateDefinition), inputs);
    }
    if checks::check(lang, base, ours, theirs, merged)
        .iter()
        .any(|f| f.kind == FindingKind::BrokenReference)
    {
        return (Err(Rejection::UnresolvedName), inputs);
    }
    (Ok(()), inputs)
}

/// Whether `src` parses. Tests record each source parsed here, to check
/// that nothing already parsed is parsed again.
fn parses(lang: Language, src: &str) -> bool {
    #[cfg(test)]
    tests::PARSED.with(|p| p.borrow_mut().push(src.to_owned()));
    parse_entities(lang, src).is_ok()
}

/// Whether `fix` parses where the entity sits in a merge input: each of
/// ours, theirs and base (`sides`, in base, ours, theirs order) that
/// parses on its own and holds the entity's text exactly once gets the fix
/// in its place. `Some(true)`: it parses in one of them; `Some(false)`: it
/// fails in every one tried; `None`: no input could be tried (none parses,
/// or none holds the entity's text once), so nothing is known. `known`
/// (same order as `sides`) holds whether a side parses when the caller
/// already found out; a side marked `None` is parsed here if needed.
fn parses_in_place(
    lang: Language,
    sides: [&str; 3],
    known: [Option<bool>; 3],
    entry: &EntityConflict,
    fix: &str,
) -> Option<bool> {
    let [base, ours, theirs] = sides;
    let [base_ok, ours_ok, theirs_ok] = known;
    let mut tried = false;
    for (src, text, ok) in [
        (ours, &entry.ours, ours_ok),
        (theirs, &entry.theirs, theirs_ok),
        (base, &entry.base, base_ok),
    ] {
        let Some(text) = text.as_deref().filter(|t| !t.trim().is_empty()) else {
            continue;
        };
        let Some(at) = src.find(text).filter(|&at| src.rfind(text) == Some(at)) else {
            continue;
        };
        // Only an input that parses on its own says anything about the fix.
        if !ok.unwrap_or_else(|| parses(lang, src)) {
            continue;
        }
        tried = true;
        let mut spliced = String::with_capacity(src.len() + fix.len());
        spliced.push_str(&src[..at]);
        spliced.push_str(fix);
        if !fix.is_empty() && !fix.ends_with('\n') && text.ends_with('\n') {
            spliced.push('\n');
        }
        spliced.push_str(&src[at + text.len()..]);
        if parses(lang, &spliced) {
            return Some(true);
        }
    }
    tried.then_some(false)
}

/// Whether `fix` parses added to a merge input that lacks the entity (it
/// was added on the other side, bead yonk-db3u): for when
/// [`parses_in_place`] knows nothing. Each of ours, theirs and base
/// (`sides`, in base, ours, theirs order) that lacks the entity and parses
/// on its own gets the fix where a new entity of its kind can go: at the
/// end of the file for a top-level entity (and any Go entity: Go methods
/// sit at the top level), inside its parent for a member (`Class.method`:
/// right after the parent's header, or before the closing `}` of a
/// parent without members; a Python member's fix is put at the
/// indentation of the side's members; a member that fails there gets a
/// `,`, as an enum member that was last may lack one). Same answers as
/// [`parses_in_place`], and `known` is read the same way. Only the MVP
/// languages are tried; a member whose parent class the input lacks is
/// not.
fn parses_added(
    lang: Language,
    sides: [&str; 3],
    known: [Option<bool>; 3],
    entry: &EntityConflict,
    fix: &str,
) -> Option<bool> {
    let mvp = [
        Language::Python,
        Language::Go,
        Language::TypeScript,
        Language::Tsx,
        Language::JavaScript,
    ];
    if !mvp.contains(&lang) {
        return None;
    }
    let name = family(entry.entity.as_deref()?);
    let parent = match name.rsplit_once('.') {
        Some((p, _)) if lang != Language::Go && !p.is_empty() => Some(p),
        _ => None,
    };
    let fix_indent = (lang == Language::Python && parent.is_some())
        .then(|| {
            fix.split_inclusive('\n')
                .find(|l| !l.trim().is_empty())
                .map(leading_ws)
        })
        .flatten();
    let [base, ours, theirs] = sides;
    let [base_ok, ours_ok, theirs_ok] = known;
    let mut tried = false;
    for (src, text, ok) in [
        (ours, &entry.ours, ours_ok),
        (theirs, &entry.theirs, theirs_ok),
        (base, &entry.base, base_ok),
    ] {
        // A side already known not to parse is not parsed again.
        if text.is_some() || ok == Some(false) {
            continue;
        }
        // Only an input that parses on its own says anything about the fix.
        let Ok(entities) = parse_entities(lang, src) else {
            continue;
        };
        let (at, member_indent) = match parent {
            None => (src.len(), None),
            Some(parent) => {
                let Some((p_idx, p)) = entities
                    .iter()
                    .enumerate()
                    .find(|(_, e)| e.kind == EntityKind::Class && family(&e.name) == parent)
                else {
                    continue;
                };
                let Some(body) = src.get(p.span.clone()) else {
                    continue;
                };
                // A class (or an enum or interface split into members) with
                // members is only its header (`class A {`): a new member
                // goes right after it. One without any is whole: before its
                // closing `}`.
                let at = match body.trim_end().strip_suffix('}') {
                    Some(open) if lang != Language::Python => p.span.start + open.len(),
                    _ => p.span.end,
                };
                let indent = if lang == Language::Python {
                    python_member_indent(src, &entities, p_idx)
                } else {
                    None
                };
                (at, indent)
            }
        };
        tried = true;
        let candidate: Cow<'_, str> = match (member_indent, fix_indent) {
            (Some(to), Some(from)) => reindent(fix, from, to),
            _ => Cow::Borrowed(fix),
        };
        let mut spliced = String::with_capacity(src.len() + candidate.len() + 4);
        spliced.push_str(&src[..at]);
        if !spliced.is_empty() && !spliced.ends_with('\n') {
            spliced.push('\n');
        }
        if parent.is_none() && !spliced.is_empty() {
            spliced.push('\n');
        }
        let fix_at = spliced.len();
        spliced.push_str(&candidate);
        if !candidate.ends_with('\n') {
            spliced.push('\n');
        }
        spliced.push_str(&src[at..]);
        if parses(lang, &spliced) {
            return Some(true);
        }
        // An enum member that was last on its side owns no `,`; put first
        // it needs one.
        if parent.is_some() && lang != Language::Python && !candidate.trim().is_empty() {
            spliced.insert(fix_at + candidate.trim_end().len(), ',');
            if parses(lang, &spliced) {
                return Some(true);
            }
        }
    }
    tried.then_some(false)
}

/// Leading spaces and tabs of a single line (or from the start of a line).
fn leading_ws(s: &str) -> &str {
    let n = s.bytes().take_while(|b| matches!(b, b' ' | b'\t')).count();
    &s[..n]
}

/// Byte offset of the start of the line holding `pos`.
fn line_start(src: &str, pos: usize) -> usize {
    src.get(..pos)
        .and_then(|head| head.rfind('\n'))
        .map_or(0, |i| i + 1)
}

/// Leading whitespace of members inside Python class `entities[parent_idx]`,
/// if it can be told and is strictly deeper than the class header's own.
fn python_member_indent<'a>(
    src: &'a str,
    entities: &[Entity],
    parent_idx: usize,
) -> Option<&'a str> {
    let p = entities.get(parent_idx)?;
    let header_indent = leading_ws(src.get(line_start(src, p.span.start)..)?);
    let first_member = entities.get(parent_idx + 1..)?.iter().find(|e| {
        e.name
            .strip_prefix(p.name.as_str())
            .is_some_and(|rest| rest.starts_with('.'))
    });
    let candidate = match first_member {
        Some(m) => src.get(line_start(src, m.span.start)..).map(leading_ws),
        None => src
            .get(p.span.clone())?
            .split_inclusive('\n')
            .skip(1)
            .find(|l| !l.trim().is_empty())
            .map(leading_ws),
    };
    candidate
        .filter(|indent| indent.len() > header_indent.len() && indent.starts_with(header_indent))
}

/// Re-base every non-blank line of `fix` from `from` to `to`, keeping
/// relative indentation and blank lines intact. Returns `fix` unchanged
/// when `from == to` or any non-blank line lacks `from`.
fn reindent<'a>(fix: &'a str, from: &str, to: &str) -> Cow<'a, str> {
    if from == to || fix.is_empty() {
        return Cow::Borrowed(fix);
    }
    let mut out = String::with_capacity(fix.len());
    for line in fix.split_inclusive('\n') {
        if line.trim().is_empty() {
            out.push_str(line);
            continue;
        }
        let Some(rest) = line.strip_prefix(from) else {
            return Cow::Borrowed(fix);
        };
        out.push_str(to);
        out.push_str(rest);
    }
    Cow::Owned(out)
}

/// `name` without the `#2` the parser gives a repeated name.
fn family(name: &str) -> &str {
    match name.rsplit_once('#') {
        Some((head, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => name,
    }
}

/// Whether `result` defines some name more often than both sides do.
fn duplicates_added(ours: &[Entity], theirs: &[Entity], result: &[Entity]) -> bool {
    let is_def = |e: &&Entity| !matches!(e.kind, EntityKind::Interstitial | EntityKind::Import);
    let count = |side: &[Entity], name: &str| {
        side.iter()
            .filter(is_def)
            .filter(|e| family(&e.name) == name)
            .count()
    };
    let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for e in result.iter().filter(is_def) {
        *seen.entry(family(&e.name)).or_insert(0) += 1;
    }
    seen.into_iter()
        .any(|(name, n)| n > 1 && n > count(ours, name).max(count(theirs, name)))
}

/// Rewrite the packet file's JSON after a fix: the remaining `conflicts`,
/// the `entities` still in conflict and the `hunks` of `text`. Other keys
/// (intent, findings, version) are kept as the driver wrote them.
fn update_raw(raw: &mut Value, packet: &Packet, text: &str) {
    let open: Vec<&str> = packet
        .conflicts
        .iter()
        .filter_map(|c| c.entity.as_deref())
        .collect();
    raw["conflicts"] = serde_json::to_value(&packet.conflicts).unwrap_or_else(|_| json!([]));
    if let Some(entities) = raw.get_mut("entities").and_then(Value::as_array_mut) {
        entities.retain(|e| e["name"].as_str().is_some_and(|n| open.contains(&n)));
    }
    if raw.get("hunks").is_some() {
        let size = marker_len(packet.marker_size);
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        let text_of = |r: std::ops::Range<usize>| lines[r].concat();
        raw["hunks"] = blocks(&lines, size)
            .iter()
            .map(|b| {
                json!({
                    "line": b.open + 1,
                    "ours": text_of(b.ours()),
                    "base": b.base.map(|_| text_of(b.base_lines())),
                    "theirs": text_of(b.theirs()),
                })
            })
            .collect::<Vec<_>>()
            .into();
    }
}

/// Replace `file` with `bytes` through a temp file and a rename. A
/// symlink is followed, so its target changes, not the link.
fn write_atomic(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let target;
    let file = match std::fs::symlink_metadata(file) {
        Ok(m) if m.file_type().is_symlink() => {
            target = std::fs::canonicalize(file)?;
            target.as_path()
        }
        _ => file,
    };
    let tmp = stage_temp(file, bytes)?;
    std::fs::rename(&tmp, file).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Write `bytes` to a temp file next to `file` (same directory, so the
/// rename that follows is atomic), with `file`'s permissions when it
/// exists; the temp file's path.
fn stage_temp(file: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let name = file
        .file_name()
        .ok_or_else(|| std::io::Error::other("no file name"))?
        .to_string_lossy();
    let tmp = file.with_file_name(format!(".{name}.yonk-tmp{}", std::process::id()));
    let written = std::fs::write(&tmp, bytes).and_then(|()| match std::fs::metadata(file) {
        Ok(m) if m.is_file() => std::fs::set_permissions(&tmp, m.permissions()),
        _ => Ok(()),
    });
    match written {
        Ok(()) => Ok(tmp),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn note(rej: Rejection) -> String {
    format!(
        "{}: the rest of the file has this problem too, so it is checked again when the last conflict is resolved",
        rej.label()
    )
}

/// Whether `text` uses identifier `ident` (on word boundaries).
fn uses(text: &str, ident: &str) -> bool {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    !ident.is_empty()
        && text.match_indices(ident).any(|(i, _)| {
            let before = text[..i].chars().next_back();
            let after = text[i + ident.len()..].chars().next();
            !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
        })
}

/// The fix text of `--take`.
fn take_side(entry: &EntityConflict, take: Take) -> Result<String, Vec<Value>> {
    match take {
        Take::Ours => Ok(entry.ours.clone().unwrap_or_default()),
        Take::Theirs => Ok(entry.theirs.clone().unwrap_or_default()),
        Take::Union if entry.kind == "import" => {
            let ours = entry.ours.as_deref().unwrap_or("");
            let mut out = ours.to_owned();
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            let have: Vec<&str> = ours.lines().map(str::trim).collect();
            for line in entry.theirs.as_deref().unwrap_or("").split_inclusive('\n') {
                let t = line.trim();
                if t.is_empty() || !have.contains(&t) {
                    out.push_str(line);
                }
            }
            Ok(out)
        }
        Take::Union => Err(vec![reason(
            "unsafe-union",
            format!(
                "union is only safe for imports; this conflict is a {}",
                entry.kind
            ),
        )]),
    }
}

fn read_fix(src: &str) -> Result<String> {
    if src == "-" {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .context("reading the fix from stdin")?;
        Ok(s)
    } else {
        std::fs::read_to_string(src).with_context(|| format!("reading the fix from {src}"))
    }
}

/// Run `cmd` with `packet` narrowed to conflict `idx` on stdin; its stdout
/// is the fix.
fn run_resolver(cmd: &str, packet: &Packet, idx: usize) -> Result<String, Vec<Value>> {
    let fail = |m: String| vec![reason("resolver-failed", m)];
    let mut one = packet.clone();
    one.conflicts = vec![packet.conflicts[idx].clone()];
    one.findings.clear();
    let input = packet::to_json(&one);
    let mut command = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", cmd]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", cmd]);
        c
    };
    let mut child = command
        .env("YONK_RESOLVE_PATH", &packet.path)
        .env(
            "YONK_RESOLVE_ENTITY",
            packet.conflicts[idx].entity.as_deref().unwrap_or(""),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| fail(format!("could not run `{cmd}`: {e}")))?;
    // Feed stdin from a thread so a resolver that prints before reading
    // everything cannot deadlock.
    let writer = child.stdin.take().map(|mut stdin| {
        std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        })
    });
    let out = child
        .wait_with_output()
        .map_err(|e| fail(format!("`{cmd}`: {e}")))?;
    if let Some(w) = writer {
        let _ = w.join();
    }
    if !out.status.success() {
        return Err(fail(format!("`{cmd}` exited with {}", out.status)));
    }
    String::from_utf8(out.stdout).map_err(|_| fail(format!("`{cmd}` printed invalid UTF-8")))
}

// ---------------------------------------------------------------------------
// Conflict blocks and the entity's lines.

/// Marker length as the line merge writes it.
fn marker_len(size: usize) -> usize {
    match size {
        0 => yonk_core::line::DEFAULT_MARKER_SIZE,
        n => n.min(yonk_core::line::MAX_MARKER_SIZE),
    }
}

/// Whether `line` is a conflict marker of `ch` repeated exactly `size`
/// times, then the end of the line or (except `=`) a space and a label.
fn is_marker(line: &str, ch: u8, size: usize) -> bool {
    let b = line.trim_end_matches(['\n', '\r']).as_bytes();
    b.len() >= size
        && b[..size].iter().all(|&c| c == ch)
        && (b.len() == size || (ch != b'=' && b[size] == b' '))
}

fn is_any_marker(line: &str, size: usize) -> bool {
    b"<|=>".iter().any(|&c| is_marker(line, c, size))
}

/// One conflict block: line indices (0-based) of its markers.
#[derive(Debug, Clone, Copy)]
struct Block {
    open: usize,
    /// The `|||||||` line, in diff3 style.
    base: Option<usize>,
    mid: usize,
    close: usize,
}

impl Block {
    fn ours(&self) -> std::ops::Range<usize> {
        self.open + 1..self.base.unwrap_or(self.mid)
    }
    fn theirs(&self) -> std::ops::Range<usize> {
        self.mid + 1..self.close
    }
    fn base_lines(&self) -> std::ops::Range<usize> {
        match self.base {
            Some(b) => b + 1..self.mid,
            None => self.ours(),
        }
    }
}

/// The complete conflict blocks of `lines`, in order.
fn blocks(lines: &[&str], size: usize) -> Vec<Block> {
    let mut out = Vec::new();
    let mut open: Option<usize> = None;
    let mut base = None;
    let mut mid = None;
    for (i, l) in lines.iter().enumerate() {
        match (open, mid) {
            (None, _) if is_marker(l, b'<', size) => {
                open = Some(i);
                base = None;
                mid = None;
            }
            (Some(_), None) if base.is_none() && is_marker(l, b'|', size) => base = Some(i),
            (Some(_), None) if is_marker(l, b'=', size) => mid = Some(i),
            (Some(o), Some(m)) if is_marker(l, b'>', size) => {
                out.push(Block {
                    open: o,
                    base,
                    mid: m,
                    close: i,
                });
                open = None;
            }
            _ => {}
        }
    }
    out
}

/// `line` without its line ending.
fn bare(line: &str) -> &str {
    line.trim_end_matches(['\n', '\r'])
}

/// The blocks of `entry`: those whose opening marker names it, else (no
/// note in the file) those whose sides are all whole lines of the entry's
/// texts, blank lines around them aside (a side without text says nothing).
fn target_blocks(lines: &[&str], blocks: &[Block], entry: &EntityConflict) -> Vec<usize> {
    let Some(name) = entry.entity.as_deref() else {
        return Vec::new();
    };
    let tag = format!("(yonk: {name}, ");
    let named: Vec<usize> = (0..blocks.len())
        .filter(|&i| lines[blocks[i].open].contains(&tag))
        .collect();
    if !named.is_empty() {
        return named;
    }
    let inside = |range: std::ops::Range<usize>, text: Option<&str>| {
        let side = &lines[range];
        let filled = |l: &&str| !l.trim().is_empty();
        let from = side.iter().position(filled)?;
        let to = side.iter().rposition(filled)?;
        let side: Vec<&str> = side[from..=to].iter().map(|l| bare(l)).collect();
        Some(text.is_some_and(|t| {
            let text: Vec<&str> = t.split('\n').map(bare).collect();
            text.windows(side.len()).any(|w| w == side)
        }))
    };
    (0..blocks.len())
        .filter(|&i| {
            let b = &blocks[i];
            let sides = [
                inside(b.ours(), entry.ours.as_deref()),
                inside(b.theirs(), entry.theirs.as_deref()),
            ];
            !lines[b.open].contains("(yonk: ")
                && sides.contains(&Some(true))
                && !sides.contains(&Some(false))
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Base,
    Ours,
    Theirs,
}

/// `lines` with every block replaced by one side, and for each line of that
/// text the index of the line of `lines` it came from.
fn side_view(lines: &[&str], blocks: &[Block], side: Side) -> (String, Vec<usize>) {
    let mut text = String::new();
    let mut map = Vec::with_capacity(lines.len());
    let mut push = |i: usize, text: &mut String| {
        text.push_str(lines[i]);
        map.push(i);
    };
    let mut next = 0;
    for b in blocks {
        (next..b.open).for_each(|i| push(i, &mut text));
        let keep = match side {
            Side::Base => b.base_lines(),
            Side::Ours => b.ours(),
            Side::Theirs => b.theirs(),
        };
        keep.for_each(|i| push(i, &mut text));
        next = b.close + 1;
    }
    (next..lines.len()).for_each(|i| push(i, &mut text));
    (text, map)
}

fn side_text(text: &str, size: usize, side: Side) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    side_view(&lines, &blocks(&lines, size), side).0
}

/// An entity of a side view, as an inclusive range of file lines.
struct Placed<'a> {
    entity: &'a Entity,
    first: usize,
    last: usize,
}

fn place<'a>(view: &str, map: &[usize], entities: &'a [Entity]) -> Vec<Placed<'a>> {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(view.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let line_of = |byte: usize| starts.partition_point(|&s| s <= byte).saturating_sub(1);
    entities
        .iter()
        .filter(|e| e.kind != EntityKind::Interstitial && e.span.end > e.span.start)
        .filter_map(|e| {
            let first = *map.get(line_of(e.span.start))?;
            let last = *map.get(line_of(e.span.end - 1))?;
            Some(Placed {
                entity: e,
                first,
                last,
            })
        })
        .collect()
}

/// The file lines a fix replaces.
struct Region {
    /// Inclusive range.
    first: usize,
    last: usize,
    /// Blank lines in that range right above and below the entity.
    above: Vec<usize>,
    below: Vec<usize>,
}

/// The file lines the fix replaces: the entity's lines in the
/// ours view (theirs, if ours lacks it), widened to whole blocks. An error
/// when the entity can't be found, or its lines would take another
/// conflict or another entity with them.
fn region(
    lines: &[&str],
    blocks: &[Block],
    targets: &[usize],
    lang: Option<Language>,
    entry: &EntityConflict,
) -> Result<Region, String> {
    let name = entry.entity.as_deref().unwrap_or("");
    let lang = lang.ok_or_else(|| format!("{name}: no entity parser for this file"))?;
    let hits = |p: &Placed| {
        targets
            .iter()
            .any(|&t| p.first <= blocks[t].close && p.last >= blocks[t].open)
    };
    let mut views = Vec::with_capacity(2);
    for side in [Side::Ours, Side::Theirs] {
        let (text, map) = side_view(lines, blocks, side);
        if let Ok(entities) = parse_entities(lang, &text) {
            views.push((map, text, entities));
        }
    }
    let mut placed: Vec<Vec<Placed>> = views
        .iter()
        .map(|(map, text, entities)| place(text, map, entities))
        .collect();
    // Blocks without a note were tied to the entry by their text alone, which
    // another entity may share. One found by its kind must then be the entry's
    // under another name (a rename): the entry's texts define that name, and
    // the entry's own name is nowhere else in the file.
    let noted = targets
        .iter()
        .any(|&t| lines[blocks[t].open].contains("(yonk: "));
    let elsewhere = !noted
        && placed
            .iter()
            .flatten()
            .any(|p| p.entity.name == name && !hits(p));
    let is_entry = |e: &Entity| {
        noted
            || (!elsewhere
                && (matches!(e.kind, EntityKind::Import | EntityKind::Statement)
                    || [&entry.ours, &entry.theirs]
                        .into_iter()
                        .flatten()
                        .any(|t| renamed_to(lang, name, t, &e.name))))
    };
    // The entity: by name, else the smallest one of its kind on the blocks.
    let mut found = None;
    for (v, list) in placed.iter_mut().enumerate() {
        let by_name = list
            .iter()
            .position(|p| p.entity.name == name && hits(p))
            .or_else(|| {
                list.iter()
                    .enumerate()
                    .filter(|(_, p)| {
                        hits(p) && kind_matches(p.entity.kind, &entry.kind) && is_entry(p.entity)
                    })
                    .min_by_key(|(_, p)| p.entity.span.len())
                    .map(|(i, _)| i)
            });
        if let Some(i) = by_name {
            found = Some((v, i));
            break;
        }
    }
    let Some((v, i)) = found else {
        return Err(format!(
            "could not find `{name}` around its conflict; edit the file by hand"
        ));
    };
    let chosen = &placed[v][i];
    let (mut first, mut last) = (chosen.first, chosen.last);
    for &t in targets {
        first = first.min(blocks[t].open);
        last = last.max(blocks[t].close);
    }
    for b in blocks {
        if b.open <= first && first <= b.close {
            first = b.open;
        }
        if b.open <= last && last <= b.close {
            last = b.close;
        }
    }
    let chosen_name = chosen.entity.name.clone();
    for (j, b) in blocks.iter().enumerate() {
        if !targets.contains(&j) && b.open <= last && b.close >= first {
            return Err(format!(
                "`{name}` shares lines with another conflict (line {}); resolve that one first or edit by hand",
                b.open + 1
            ));
        }
    }
    // Another entity in those lines would be lost with them.
    for list in &placed {
        let same = list.iter().find(|p| p.entity.name == chosen_name);
        for p in list {
            if p.last < first || p.first > last || p.entity.name == chosen_name {
                continue;
            }
            let nested = same.is_some_and(|s| {
                let (a, b) = (&s.entity.span, &p.entity.span);
                (a.start <= b.start && b.end <= a.end) || (b.start <= a.start && a.end <= b.end)
            });
            let outside = p.first < first || p.last > last;
            if !nested && !outside {
                return Err(format!(
                    "the conflict of `{name}` also holds `{}`; edit the file by hand",
                    p.entity.name
                ));
            }
            if !nested && outside && p.first >= first && p.first <= last {
                return Err(format!(
                    "`{name}` shares lines with `{}`; edit the file by hand",
                    p.entity.name
                ));
            }
        }
    }
    let map = &views[v].0;
    let blank = |i: &usize| (first..=last).contains(i) && lines[*i].trim().is_empty();
    let from = map.partition_point(|&i| i < chosen.first);
    let to = map.partition_point(|&i| i <= chosen.last);
    let mut above: Vec<usize> = map[..from]
        .iter()
        .rev()
        .copied()
        .take_while(blank)
        .collect();
    above.reverse();
    let below = map[to..].iter().copied().take_while(blank).collect();
    Ok(Region {
        first,
        last,
        above,
        below,
    })
}

/// Whether `text`, a version of the entity `name`, defines it as `other`: a
/// different name in the same parent. A mere mention of `other` is not enough.
fn renamed_to(lang: Language, name: &str, text: &str, other: &str) -> bool {
    let split = |n: &str| match family(n).rsplit_once('.') {
        Some((parent, own)) => (Some(parent.to_owned()), own.to_owned()),
        None => (None, family(n).to_owned()),
    };
    let ((parent, own), (other_parent, other_own)) = (split(name), split(other));
    if parent != other_parent || own == other_own {
        return false;
    }
    let defines = |src: &str| {
        parse_entities(lang, src).is_ok_and(|entities| {
            entities
                .iter()
                .any(|e| e.kind != EntityKind::Interstitial && split(&e.name).1 == other_own)
        })
    };
    // A member may only parse inside a class.
    defines(text)
        || (parent.is_some()
            && if lang == Language::Python {
                defines(&format!("class Parent:\n{text}"))
            } else {
                defines(&format!("class Parent {{\n{text}\n}}\n"))
            })
}

fn kind_matches(kind: EntityKind, name: &str) -> bool {
    let k = match kind {
        EntityKind::Function => "function",
        EntityKind::Class => "class",
        EntityKind::Method => "method",
        EntityKind::Type => "type",
        EntityKind::Constant => "constant",
        EntityKind::Import => "import",
        EntityKind::Statement => "statement",
        EntityKind::Interstitial => "lines",
    };
    k == name
}

/// Point the remaining entries' `lines` at their blocks in `text`.
fn relocate(packet: &mut Packet, text: &str) {
    let size = marker_len(packet.marker_size);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let blocks = blocks(&lines, size);
    for c in &mut packet.conflicts {
        let found = target_blocks(&lines, &blocks, c);
        if !found.is_empty() {
            c.lines = found.iter().map(|&i| blocks[i].open + 1).collect();
        }
    }
}

// ---------------------------------------------------------------------------
// Git.

struct Repo {
    git_dir: PathBuf,
    top: PathBuf,
    /// The current directory relative to `top` (`src/`), or empty.
    prefix: String,
}

impl Repo {
    fn open() -> Result<Self> {
        let out = git(&["rev-parse", "--git-dir", "--show-toplevel", "--show-prefix"])
            .context("not inside a git work tree")?;
        let mut it = out.lines();
        let (Some(dir), Some(top)) = (it.next(), it.next()) else {
            bail!("not inside a git work tree");
        };
        Ok(Repo {
            git_dir: PathBuf::from(dir),
            top: PathBuf::from(top),
            prefix: it.next().unwrap_or("").to_owned(),
        })
    }

    /// `path` (relative to the current directory, or absolute) relative to
    /// the top of the work tree, with `/` separators.
    fn rel(&self, path: &str) -> Result<String> {
        let p = Path::new(path);
        let joined = if p.is_absolute() {
            match p.strip_prefix(&self.top) {
                Ok(r) => r.to_path_buf(),
                Err(_) => bail!("{path} is outside the repository"),
            }
        } else {
            Path::new(&self.prefix).join(p)
        };
        let mut parts: Vec<String> = Vec::new();
        for c in joined.components() {
            match c {
                Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
                Component::CurDir => {}
                Component::ParentDir if parts.pop().is_some() => {}
                _ => bail!("{path} is outside the repository"),
            }
        }
        if parts.is_empty() {
            bail!("no file in {path}");
        }
        Ok(parts.join("/"))
    }

    /// Stage `n` of `rel` in the index, when it is there and UTF-8 text.
    fn blob(&self, n: u8, rel: &str) -> Option<String> {
        let out = Command::new("git")
            .current_dir(&self.top)
            .args(["cat-file", "blob", &format!(":{n}:{rel}")])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        String::from_utf8(out.stdout).ok()
    }

    /// Base, ours and theirs of `rel` from the index of an unfinished merge.
    fn stages(&self, rel: &str) -> Option<[String; 3]> {
        let (ours, theirs) = (self.blob(2, rel)?, self.blob(3, rel)?);
        Some([self.blob(1, rel).unwrap_or_default(), ours, theirs])
    }

    /// `git add` the resolved file; git's error when it fails.
    fn stage(&self, rel: &str) -> Result<(), String> {
        self.git(&["add", "--", rel]).map(drop)
    }

    /// Runs git at the top of the work tree: its trimmed stdout, or its error.
    /// A path is that one file, even when it looks like a glob (`[id].tsx`).
    fn git(&self, args: &[&str]) -> Result<String, String> {
        let out = Command::new("git")
            .current_dir(&self.top)
            .arg("--literal-pathspecs")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run git: {e}"))?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned());
        }
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(if err.is_empty() {
            format!("git {} exited with {}", args[0], out.status)
        } else {
            err
        })
    }
}

/// `git <args>` in the current directory: stdout on success, line ends kept.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// Every source [`parses`] parsed on this thread.
        pub(super) static PARSED: std::cell::RefCell<Vec<String>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    const BASE: &str = "def helper():\n    return 1\n\n\ndef main():\n    return 0\n";
    const OURS: &str = "def assist():\n    return 1\n\n\ndef main():\n    return assist() + 1\n";
    const THEIRS: &str = "def helper():\n    return 1\n\n\ndef main():\n    return helper() * 2\n";
    const MERGED: &str = "def assist():\n    return 1\n\n\ndef main():\n<<<<<<< ours (yonk: main, p.json)\n    return assist() + 1\n=======\n    return helper() * 2\n>>>>>>> theirs\n";

    fn entry(name: &str, ours: &str, theirs: &str) -> EntityConflict {
        EntityConflict {
            entity: Some(name.into()),
            kind: "function".into(),
            lines: vec![6],
            base: None,
            ours: Some(ours.into()),
            theirs: Some(theirs.into()),
            callers: Vec::new(),
            findings: Vec::new(),
        }
    }

    fn stages() -> [String; 3] {
        [BASE.into(), OURS.into(), THEIRS.into()]
    }

    fn main_entry() -> EntityConflict {
        entry(
            "main",
            "def main():\n    return assist() + 1\n",
            "def main():\n    return helper() * 2\n",
        )
    }

    fn kinds(r: &[Value]) -> Vec<&str> {
        r.iter().filter_map(|v| v["kind"].as_str()).collect()
    }

    #[test]
    fn a_good_fix_replaces_the_whole_entity() {
        let s = stages();
        let ctx = Ctx {
            lang: Some(Language::Python),
            size: 7,
            stages: Some(&s),
        };
        let fix = "def main():\n    return assist() * 2 + 1\n";
        let done = resolve(&ctx, MERGED, &main_entry(), fix).unwrap();
        assert_eq!(
            done.text,
            "def assist():\n    return 1\n\n\ndef main():\n    return assist() * 2 + 1\n"
        );
        assert!(done.warnings.is_empty());
    }

    #[test]
    fn refusals() {
        let s = stages();
        let ctx = Ctx {
            lang: Some(Language::Python),
            size: 7,
            stages: Some(&s),
        };
        let cases = [
            (
                "def main():\n    return helper() * 2 + 1\n",
                "unresolved-name",
            ),
            ("def main(:\n    return assist()\n", "parse-error"),
            (
                "def main():\n    return 1\n\n\ndef assist():\n    return 2\n",
                "duplicate-definition",
            ),
            (
                "<<<<<<< ours\ndef main():\n    return 1\n=======\n>>>>>>> theirs\n",
                "conflict-markers",
            ),
        ];
        for (fix, want) in cases {
            let err = resolve(&ctx, MERGED, &main_entry(), fix).unwrap_err();
            assert_eq!(kinds(&err), [want], "{fix}");
        }
        let err = resolve(&ctx, MERGED, &main_entry(), cases[0].0).unwrap_err();
        assert_eq!(err[0]["symbol"], "helper");
    }

    #[test]
    fn with_other_conflicts_left_only_the_fix_is_blamed() {
        let base = "def helper():\n    return 1\n\n\ndef main():\n    return 0\n\n\ndef side():\n    return 0\n";
        let ours = "def assist():\n    return 1\n\n\ndef main():\n    return assist() + 1\n\n\ndef side():\n    return 1\n";
        let theirs = "def helper():\n    return 1\n\n\ndef main():\n    return helper() * 2\n\n\ndef side():\n    return 2\n";
        let merged = "def assist():\n    return 1\n\n\ndef main():\n<<<<<<< ours (yonk: main, p.json)\n    return assist() + 1\n=======\n    return helper() * 2\n>>>>>>> theirs\n\n\ndef side():\n<<<<<<< ours (yonk: side, p.json)\n    return 1\n=======\n    return 2\n>>>>>>> theirs\n";
        let s = [base.to_owned(), ours.to_owned(), theirs.to_owned()];
        let ctx = Ctx {
            lang: Some(Language::Python),
            size: 7,
            stages: Some(&s),
        };
        let good = resolve(
            &ctx,
            merged,
            &main_entry(),
            "def main():\n    return assist() * 2\n",
        )
        .unwrap();
        assert!(good
            .text
            .contains("return assist() * 2\n\n\ndef side():\n<<<<<<< ours"));
        let bad = resolve(
            &ctx,
            merged,
            &main_entry(),
            "def main():\n    return helper() * 2\n",
        )
        .unwrap_err();
        assert_eq!(kinds(&bad), ["unresolved-name"]);
        // Then the last one, checked strictly.
        let side = entry(
            "side",
            "def side():\n    return 1\n",
            "def side():\n    return 2\n",
        );
        let done = resolve(&ctx, &good.text, &side, "def side():\n    return 3\n").unwrap();
        assert!(packet::is_resolved(&done.text, 7));
    }

    /// Bead yonk-1tsx: a file that already fails to parse without the fix
    /// (a side of the merge is broken) still refuses a fix that is broken
    /// itself, and takes a good one.
    #[test]
    fn a_broken_fix_is_refused_when_the_rest_already_fails_to_parse() {
        let bad = "def main(:\n    return assist()\n";
        let good = "def main():\n    return assist() * 2\n";
        let side_ok = "def side():\n    return 2\n";
        let side_bad = "def side(:\n    return 1\n";
        let theirs_side = format!("{THEIRS}\n\n{side_ok}");
        let base_side = format!("{BASE}\n\n{side_bad}");
        let ours_side = format!("{OURS}\n\n{side_bad}");
        // Ours broke `side`, which is still in conflict.
        let side_conflict = format!(
            "{MERGED}\n\n<<<<<<< ours (yonk: side, p.json)\n{side_bad}=======\n{side_ok}>>>>>>> theirs\n"
        );
        // Ours broke `main` itself: its block is the last conflict.
        let main_bad = "def main(:\n    return assist() + 1\n";
        let main_conflict = MERGED
            .replace(
                "def main():\n<<<<<<< ours (yonk: main, p.json)\n",
                "<<<<<<< ours (yonk: main, p.json)\ndef main(:\n",
            )
            .replace("=======\n", "=======\ndef main():\n");
        let main_entry_bad = entry("main", main_bad, "def main():\n    return helper() * 2\n");
        // Base broke `side`, ours kept it, theirs fixed it: merged cleanly.
        let clean_side = format!("{MERGED}\n\n{side_ok}");
        let base_ours_broken = [base_side.clone(), ours_side.clone(), theirs_side.clone()];
        // (name, stages, merged file, entry, a good fix gets a warning)
        type Case<'a> = (
            &'a str,
            Option<&'a [String; 3]>,
            &'a str,
            &'a EntityConflict,
            bool,
        );
        let cases: [Case; 4] = [
            (
                "other conflict broken",
                Some(&base_ours_broken),
                &side_conflict,
                &main_entry(),
                true,
            ),
            (
                "other conflict broken, no stages",
                None,
                &side_conflict,
                &main_entry(),
                true,
            ),
            (
                // The fixed file parses: nothing to warn about.
                "own ours side broken",
                Some(&base_ours_broken),
                &main_conflict,
                &main_entry_bad,
                false,
            ),
            // The rest parses, only ours does not: no warning needed.
            (
                "ours broken, file clean",
                Some(&base_ours_broken),
                &clean_side,
                &main_entry(),
                false,
            ),
        ];
        for (name, stages, merged, e, warns) in cases {
            let ctx = Ctx {
                lang: Some(Language::Python),
                size: 7,
                stages,
            };
            let err = resolve(&ctx, merged, e, bad).unwrap_err();
            assert_eq!(kinds(&err), ["parse-error"], "{name}");
            let done = resolve(&ctx, merged, e, good).unwrap();
            assert!(done.text.contains(good), "{name}");
            assert_eq!(
                done.warnings.len(),
                usize::from(warns),
                "{name}: {:?}",
                done.warnings
            );
            if warns {
                assert!(done.warnings[0].starts_with("parse-error:"), "{name}");
            }
        }
    }

    /// Bead yonk-942g: on the refusal path, ours and theirs (already
    /// parsed by `validate`) are not parsed again, and the outcome is the
    /// one yonk-1tsx fixed: a broken fix refused, a good one kept with a
    /// warning.
    #[test]
    fn the_refusal_path_does_not_parse_ours_or_theirs_again() {
        let bad = "def main(:\n    return assist()\n";
        let good = "def main():\n    return assist() * 2\n";
        let side_ok = "def side():\n    return 2\n";
        let side_bad = "def side(:\n    return 1\n";
        let stages = [
            format!("{BASE}\n\n{side_bad}"),
            format!("{OURS}\n\n{side_bad}"),
            format!("{THEIRS}\n\n{side_ok}"),
        ];
        let merged = format!(
            "{MERGED}\n\n<<<<<<< ours (yonk: side, p.json)\n{side_bad}=======\n{side_ok}>>>>>>> theirs\n"
        );
        // (stages known, fix, refused)
        let cases = [
            (true, bad, true),
            (true, good, false),
            (false, bad, true),
            (false, good, false),
        ];
        for (with_stages, fix, refused) in cases {
            let ctx = Ctx {
                lang: Some(Language::Python),
                size: 7,
                stages: with_stages.then_some(&stages),
            };
            PARSED.with(|p| p.borrow_mut().clear());
            let got = resolve(&ctx, &merged, &main_entry(), fix);
            let name = format!("stages {with_stages}, fix {fix:?}");
            match got {
                Err(err) => {
                    assert!(refused, "{name}");
                    assert_eq!(kinds(&err), ["parse-error"], "{name}");
                    assert_eq!(
                        err[0]["message"],
                        "the fix does not parse in place of the entity on either side",
                        "{name}"
                    );
                }
                Ok(done) => {
                    assert!(!refused, "{name}");
                    assert_eq!(
                        done.warnings,
                        ["parse-error: the rest of the file does not parse either; the fix parses in place on one side"],
                        "{name}"
                    );
                }
            }
            let parsed = PARSED.with(|p| p.take());
            // The path was taken: something (the file without the fix,
            // a spliced side) was parsed here.
            assert!(!parsed.is_empty(), "{name}");
            // Ours and theirs as `check` sees them (the stages, or the
            // sides rebuilt from the file: the same text here).
            for side in &stages[1..] {
                assert!(!parsed.contains(side), "{name}: a side parsed twice");
            }
        }
    }

    #[test]
    fn parses_in_place_tries_each_side_that_parses() {
        let lang = Language::Python;
        let e = main_entry();
        let broken = "def oops(:\n";
        let bad = "def main(:\n    return 1\n";
        let good = "def main():\n    return 1\n";
        let ours_broken = format!("{OURS}{broken}");
        let unknown = [None; 3];
        // (base, ours, theirs; what is known of each; fix; answer)
        type Case<'a> = ([&'a str; 3], [Option<bool>; 3], &'a str, Option<bool>);
        let cases: [Case; 9] = [
            ([BASE, OURS, THEIRS], unknown, good, Some(true)),
            ([BASE, OURS, THEIRS], unknown, bad, Some(false)),
            // Ours doesn't parse: theirs decides.
            ([BASE, &ours_broken, THEIRS], unknown, good, Some(true)),
            ([BASE, &ours_broken, THEIRS], unknown, bad, Some(false)),
            // No side that parses holds the entity: nothing is known.
            ([BASE, &ours_broken, BASE], unknown, bad, None),
            // What the caller already knows is the same answer as parsing.
            (
                [BASE, &ours_broken, THEIRS],
                [None, Some(false), Some(true)],
                good,
                Some(true),
            ),
            (
                [BASE, &ours_broken, BASE],
                [None, Some(false), Some(true)],
                bad,
                None,
            ),
            // ... and is trusted, not parsed again: a side said not to
            // parse is skipped, one said to parse is tried.
            (
                [BASE, OURS, THEIRS],
                [Some(false), Some(false), Some(false)],
                good,
                None,
            ),
            (
                [BASE, OURS, THEIRS],
                [None, Some(true), Some(true)],
                good,
                Some(true),
            ),
        ];
        for (sides, known, fix, want) in cases {
            PARSED.with(|p| p.borrow_mut().clear());
            assert_eq!(
                parses_in_place(lang, sides, known, &e, fix),
                want,
                "{fix} {sides:?} {known:?}"
            );
            let parsed = PARSED.with(|p| p.take());
            for (side, k) in sides.iter().zip(known) {
                if k.is_some() {
                    assert!(!parsed.iter().any(|p| p == side), "{side:?} reparsed");
                }
            }
        }
    }

    /// Bead yonk-db3u: an entity added on one side, whose side is broken
    /// elsewhere, so no input that parses holds it: the fix is checked by
    /// adding it to the inputs that lack it. A broken fix used to pass with
    /// a warning.
    #[test]
    fn a_broken_fix_for_an_added_entity_is_refused_when_its_side_is_broken() {
        let main = "def main():\n    return 0\n";
        let side_bad = "def side(:\n    return 1\n";
        let side_ok = "def side():\n    return 2\n";
        let extra = "def extra():\n    return 1\n";
        let other = "def other():\n    return 2\n";
        // `side` is still in conflict, ours broke it; ours added `extra`
        // where theirs added `other`.
        let merged = format!(
            "{main}\n\n<<<<<<< ours (yonk: side, p.json)\n{side_bad}=======\n{side_ok}>>>>>>> theirs\n\n\n<<<<<<< ours (yonk: extra, p.json)\n{extra}=======\n{other}>>>>>>> theirs\n"
        );
        let s = [
            format!("{main}\n\n{side_ok}"),
            format!("{main}\n\n{side_bad}\n\n{extra}"),
            format!("{main}\n\n{side_ok}\n\n{other}"),
        ];
        let mut e = entry("extra", extra, "");
        e.theirs = None;
        let bad = "def extra(:\n    return 3\n";
        let good = "def extra():\n    return 3\n";
        for (name, stages) in [("stages", Some(&s)), ("no stages", None)] {
            let ctx = Ctx {
                lang: Some(Language::Python),
                size: 7,
                stages,
            };
            let err = resolve(&ctx, &merged, &e, bad).unwrap_err();
            assert_eq!(kinds(&err), ["parse-error"], "{name}");
            assert!(
                err[0]["message"].as_str().unwrap().contains("added"),
                "{name}: {err:?}"
            );
            let done = resolve(&ctx, &merged, &e, good).unwrap();
            assert!(done.text.contains(good), "{name}");
            assert_eq!(done.warnings.len(), 1, "{name}: {:?}", done.warnings);
            assert!(done.warnings[0].starts_with("parse-error:"), "{name}");
            assert!(done.warnings[0].contains("added"), "{name}");
        }
    }

    #[test]
    fn parses_added_puts_the_fix_where_a_new_entity_can_go() {
        let added = |name: &str, kind: &str| EntityConflict {
            entity: Some(name.into()),
            kind: kind.into(),
            lines: vec![1],
            base: None,
            ours: Some("x".into()),
            theirs: None,
            callers: Vec::new(),
            findings: Vec::new(),
        };
        let py = Language::Python;
        let ts = Language::TypeScript;
        let go = Language::Go;
        let py_base = "class A:\n    def a(self):\n        return 1\n\n\ndef f():\n    return 0\n\n\nclass E:\n    pass\n";
        let ts_base = "class A {\n  a() {\n    return 1;\n  }\n}\n\nclass E {}\n\nenum K {\n  A = 0,\n}\n\nfunction f() {\n  return 0;\n}\n";
        let go_base = "package p\n\ntype T struct{}\n\nfunc f() int { return 0 }\n";
        let broken = "def oops(:\n";
        // (case, lang, entity, kind, theirs (lacks the entity), fix, want)
        type Case<'a> = (
            &'a str,
            Language,
            &'a str,
            &'a str,
            &'a str,
            &'a str,
            Option<bool>,
        );
        let cases: [Case; 25] = [
            (
                "py fn",
                py,
                "g",
                "function",
                py_base,
                "def g():\n    return 2\n",
                Some(true),
            ),
            (
                "py fn bad",
                py,
                "g",
                "function",
                py_base,
                "def g(:\n    return 2\n",
                Some(false),
            ),
            (
                "py fn no newline",
                py,
                "g",
                "function",
                py_base,
                "def g():\n    return 2",
                Some(true),
            ),
            (
                "py method",
                py,
                "A.b",
                "method",
                py_base,
                "    def b(self):\n        return 2\n",
                Some(true),
            ),
            (
                "py method bad",
                py,
                "A.b",
                "method",
                py_base,
                "    def b(self:\n        return 2\n",
                Some(false),
            ),
            (
                "py method at 2 spaces",
                py,
                "A.b",
                "method",
                py_base,
                "  def b(self):\n    return 2\n",
                Some(true),
            ),
            (
                "py method unindented",
                py,
                "A.b",
                "method",
                py_base,
                "def b(self):\n    return 2\n",
                Some(true),
            ),
            (
                "py method at 2 spaces bad",
                py,
                "A.b",
                "method",
                py_base,
                "  def b(self:\n    return 2\n",
                Some(false),
            ),
            (
                "py decorated method at 2 spaces",
                py,
                "A.b",
                "method",
                py_base,
                "  @property\n  def b(self):\n    return 2\n",
                Some(true),
            ),
            (
                "py no parent",
                py,
                "B.b",
                "method",
                py_base,
                "    def b(self:\n",
                None,
            ),
            (
                "ts fn",
                ts,
                "g",
                "function",
                ts_base,
                "function g() {\n  return 2;\n}\n",
                Some(true),
            ),
            (
                "ts fn bad",
                ts,
                "g",
                "function",
                ts_base,
                "function g( {\n  return 2;\n}\n",
                Some(false),
            ),
            (
                "ts method",
                ts,
                "A.b",
                "method",
                ts_base,
                "  b() {\n    return 2;\n  }\n",
                Some(true),
            ),
            (
                "ts method bad",
                ts,
                "A.b",
                "method",
                ts_base,
                "  b() {\n    return 2;\n",
                Some(false),
            ),
            // A class without members: inside its braces.
            (
                "ts member of empty class",
                ts,
                "E.b",
                "method",
                ts_base,
                "  b() {\n    return 2;\n  }\n",
                Some(true),
            ),
            (
                "ts member of empty class bad",
                ts,
                "E.b",
                "method",
                ts_base,
                "  b( {\n  }\n",
                Some(false),
            ),
            (
                "py member of bare class",
                py,
                "E.b",
                "method",
                py_base,
                "    def b(self):\n        return 2\n",
                Some(true),
            ),
            (
                "py member of bare class at 2 spaces",
                py,
                "E.b",
                "method",
                py_base,
                "  def b(self):\n    return 2\n",
                Some(true),
            ),
            (
                "py member of bare class bad",
                py,
                "E.b",
                "method",
                py_base,
                "    def b(self:\n",
                Some(false),
            ),
            // An enum member: its `,` is added when it lacks one.
            (
                "ts enum member",
                ts,
                "K.B",
                "method",
                ts_base,
                "  B = 1\n",
                Some(true),
            ),
            (
                "ts enum member bad",
                ts,
                "K.B",
                "method",
                ts_base,
                "  B = = 1\n",
                Some(false),
            ),
            (
                "go method",
                go,
                "T.m",
                "method",
                go_base,
                "func (t T) m() int { return 2 }\n",
                Some(true),
            ),
            (
                "go method bad",
                go,
                "T.m",
                "method",
                go_base,
                "func (t T) m( int { return 2 }\n",
                Some(false),
            ),
            // No input that lacks the entity parses: nothing is known.
            (
                "theirs broken",
                py,
                "g",
                "function",
                broken,
                "def g(:\n",
                None,
            ),
            ("empty fix", py, "g", "function", py_base, "", Some(true)),
        ];
        for (case, lang, name, kind, theirs, fix, want) in cases {
            // Base and ours hold the entity, so only theirs is tried.
            let mut e = added(name, kind);
            e.base = Some("x".into());
            assert_eq!(
                parses_added(lang, [broken, broken, theirs], [None; 3], &e, fix),
                want,
                "{case}"
            );
        }
        // Each input that lacks the entity is tried: base parses here.
        let e = added("g", "function");
        let fix = "def g():\n    return 2\n";
        assert_eq!(
            parses_added(py, [py_base, broken, broken], [None; 3], &e, fix),
            Some(true)
        );
        // A side the caller already knows does not parse is skipped.
        assert_eq!(
            parses_added(
                py,
                [py_base, broken, broken],
                [Some(false), None, None],
                &e,
                fix
            ),
            None
        );
        // Only the MVP languages are tried.
        let rust = Language::from_name("rust").expect("the rust pack");
        assert_eq!(
            parses_added(rust, ["fn a() {}\n"; 3], [None; 3], &e, "fn g( {}\n"),
            None
        );
        // A 2-space Python class accepts a 4-space member fix.
        let mut py_method = added("A.b", "method");
        py_method.base = Some("x".into());
        assert_eq!(
            parses_added(
                py,
                [broken, broken, "class A:\n  def a(self):\n    return 1\n"],
                [None; 3],
                &py_method,
                "    def b(self):\n        return 2\n",
            ),
            Some(true)
        );
    }

    #[test]
    fn reindent_rebases_uniformly_and_keeps_relative_indent() {
        assert!(matches!(
            reindent("  def b():\n    return 2\n", "  ", "  "),
            Cow::Borrowed(_)
        ));
        assert_eq!(
            reindent("    def b():\n\n        return 2\n", "    ", "  "),
            "  def b():\n\n      return 2\n"
        );
        let dedented = "    def b():\n        x = 1\n  y = 2\n";
        assert!(matches!(reindent(dedented, "    ", "  "), Cow::Borrowed(_)));
        assert_eq!(reindent(dedented, "    ", "  "), dedented);
    }

    #[test]
    fn a_block_that_holds_another_entity_is_not_replaced() {
        let merged = "def main():\n<<<<<<< ours (yonk: main, p.json)\n    return 1\n=======\n    return 2\n\n\ndef extra():\n    return 3\n>>>>>>> theirs\n";
        let ctx = Ctx {
            lang: Some(Language::Python),
            size: 7,
            stages: None,
        };
        let e = entry(
            "main",
            "def main():\n    return 1\n",
            "def main():\n    return 2\n",
        );
        let err = resolve(&ctx, merged, &e, "def main():\n    return 3\n").unwrap_err();
        assert_eq!(kinds(&err), ["not-found"]);
        assert!(err[0]["message"].as_str().unwrap().contains("extra"));
    }

    /// Found by `property`: blocks without a `(yonk: ...)` note are matched
    /// by their text, and an entry resolved by hand could take the block of
    /// another function that holds the same lines.
    #[test]
    fn a_stale_entry_does_not_take_another_functions_block() {
        let merged = "def f0():\n    x = 1\n\n\ndef f1():\n<<<<<<< ours\n    x = 1\n=======\n    x = 2\n>>>>>>> theirs\n";
        let ctx = Ctx {
            lang: Some(Language::Python),
            size: 7,
            stages: None,
        };
        let edited = entry("f0", "def f0():\n    x = 1\n", "def f0():\n    x = 2\n");
        let mut deleted = edited.clone();
        deleted.theirs = None;
        for stale in [edited, deleted] {
            for take in [Take::Ours, Take::Theirs] {
                let fix = take_side(&stale, take).unwrap();
                let err = resolve(&ctx, merged, &stale, &fix).unwrap_err();
                assert_eq!(kinds(&err), ["not-found"], "{take:?} {stale:?}");
            }
        }
        // A function renamed on one side is still found by its text.
        let renamed = entry("old", "def f1():\n    x = 1\n", "def f1():\n    x = 2\n");
        let done = resolve(&ctx, merged, &renamed, "def f1():\n    x = 2\n").unwrap();
        assert_eq!(
            done.text,
            "def f0():\n    x = 1\n\n\ndef f1():\n    x = 2\n"
        );
    }

    /// A stale entry whose theirs is deleted: `--take theirs` would delete
    /// the other function together with its conflict.
    #[test]
    fn a_stale_deleted_entry_does_not_delete_another_function() {
        let ctx = Ctx {
            lang: Some(Language::Python),
            size: 7,
            stages: None,
        };
        let f1 = "def f1():\n<<<<<<< ours\n    x = 1\n=======\n>>>>>>> theirs\n    return 2\n";
        // `x = 1` is only part of a line of the first; the second has that
        // line, and both name `f1` without defining it.
        for (x, fits) in [("x = 10", false), ("x = 1", true)] {
            let f0 = format!("def f0():\n    {x}\n    return f1()\n");
            let mut stale = entry("f0", &f0, "");
            stale.theirs = None;
            // `f0` was resolved by hand: kept, or deleted.
            for merged in [format!("{f0}\n\n{f1}"), f1.to_owned()] {
                let lines: Vec<&str> = merged.split_inclusive('\n').collect();
                let found = target_blocks(&lines, &blocks(&lines, 7), &stale);
                assert_eq!(!found.is_empty(), fits, "{x} in\n{merged}");
                for take in [Take::Ours, Take::Theirs] {
                    let fix = take_side(&stale, take).unwrap();
                    let err = resolve(&ctx, &merged, &stale, &fix).unwrap_err();
                    assert_eq!(kinds(&err), ["not-found"], "{take:?} {x} in\n{merged}");
                }
            }
        }
    }

    #[test]
    fn a_block_side_matches_whole_lines_only() {
        let e = entry(
            "f",
            "def f():\n    x = 10\n    y = 2",
            "def f():\r\n    z = 3\r\n",
        );
        for (ours, theirs, fits) in [
            ("    x = 10\n", "    z = 3\n", true),
            ("\n  \n    x = 10\n    y = 2\n\n", "", true),
            ("", "    z = 3\r\n", true),
            ("    x = 1\n", "", false),
            ("x = 10\n", "", false),
            ("    x = 10\n\n    y = 2\n", "", false),
            ("    x = 10\n", "    z = 4\n", false),
            ("\n", "", false),
        ] {
            let text = format!("<<<<<<< ours\n{ours}=======\n{theirs}>>>>>>> theirs\n");
            let lines: Vec<&str> = text.split_inclusive('\n').collect();
            let found = target_blocks(&lines, &blocks(&lines, 7), &e);
            assert_eq!(!found.is_empty(), fits, "{text}");
        }
    }

    #[test]
    fn a_rename_is_a_definition_in_the_same_parent() {
        let [py, ts, go] = [Language::Python, Language::TypeScript, Language::Go];
        for (lang, name, text, other, want) in [
            (py, "f0", "def f1():\n    return 1\n", "f1", true),
            (py, "f0", "def f0():\n    return f1()\n", "f1", false),
            (py, "f0", "def f0():\n    return 1\n", "f0#2", false),
            (
                py,
                "A.m",
                "    def n(self):\n        return 1\n",
                "A.n",
                true,
            ),
            (
                py,
                "A.m",
                "    def m(self):\n        return 1\n",
                "B.m",
                false,
            ),
            (
                py,
                "A.m",
                "    def n(self):\n        return 1\n",
                "B.n",
                false,
            ),
            (ts, "f0", "function f1() {\n  return 1;\n}\n", "f1", true),
            (
                ts,
                "f0",
                "function f0() {\n  return f1();\n}\n",
                "f1",
                false,
            ),
            (ts, "A.m", "  n() {\n    return 1;\n  }\n", "A.n", true),
            (ts, "A.m", "  m() {\n    return n();\n  }\n", "A.n", false),
            (go, "f0", "func f1() int {\n\treturn 1\n}\n", "f1", true),
            (go, "f0", "func f0() int {\n\treturn f1()\n}\n", "f1", false),
        ] {
            assert_eq!(
                renamed_to(lang, name, text, other),
                want,
                "{name} {other}\n{text}"
            );
        }
    }

    /// Found by `property`: when one side deletes a function, the merge puts
    /// the blank lines above it in the block too. They were dropped with the
    /// markers, and without a note the block was not found at all.
    #[test]
    fn blank_lines_inside_a_block_stay_with_the_function() {
        let ctx = Ctx {
            lang: Some(Language::Python),
            size: 7,
            stages: None,
        };
        let mut e = entry("f0", "", "def f0():\n    x = 2\n");
        e.ours = None;
        for note in ["", " (yonk: f0, p.json)"] {
            let merged = format!(
                "A = 0\n<<<<<<< ours{note}\n=======\n\n\ndef f0():\n    x = 2\n>>>>>>> theirs\n\n\nB = 0\n"
            );
            for (fix, want) in [
                (
                    "def f0():\n    x = 2\n",
                    "A = 0\n\n\ndef f0():\n    x = 2\n\n\nB = 0\n",
                ),
                // A fix without its last newline, one with its own blank
                // lines, and none.
                (
                    "def f0():\n    x = 3",
                    "A = 0\n\n\ndef f0():\n    x = 3\n\n\nB = 0\n",
                ),
                (
                    "\ndef f0():\n    x = 3\n",
                    "A = 0\n\ndef f0():\n    x = 3\n\n\nB = 0\n",
                ),
                ("", "A = 0\n\n\nB = 0\n"),
            ] {
                let done = resolve(&ctx, &merged, &e, fix).unwrap();
                assert_eq!(done.text, want, "{note:?} {fix:?}");
            }
        }
        // Below the function, too.
        let merged = "<<<<<<< ours (yonk: f0, p.json)\n=======\ndef f0():\n    x = 2\n\n\n>>>>>>> theirs\nB = 0\n";
        let done = resolve(&ctx, merged, &e, "def f0():\n    x = 3").unwrap();
        assert_eq!(done.text, "def f0():\n    x = 3\n\n\nB = 0\n");
    }

    #[test]
    fn take_union_only_for_imports() {
        let mut e = entry(
            "imports",
            "import os\nimport sys\n",
            "import os\nimport re\n",
        );
        assert!(take_side(&e, Take::Union).is_err());
        e.kind = "import".into();
        assert_eq!(
            take_side(&e, Take::Union).unwrap(),
            "import os\nimport sys\nimport re\n"
        );
        assert_eq!(
            take_side(&e, Take::Theirs).unwrap(),
            "import os\nimport re\n"
        );
    }

    #[test]
    fn blocks_and_views() {
        let text = "a\n<<<<<<< ours\nb\n||||||| base\nc\n=======\nd\n>>>>>>> theirs\ne\n";
        assert_eq!(side_text(text, 7, Side::Ours), "a\nb\ne\n");
        assert_eq!(side_text(text, 7, Side::Base), "a\nc\ne\n");
        assert_eq!(side_text(text, 7, Side::Theirs), "a\nd\ne\n");
        // An unterminated block is not a block.
        assert_eq!(
            side_text("a\n<<<<<<< ours\nb\n", 7, Side::Ours),
            "a\n<<<<<<< ours\nb\n"
        );
    }

    #[test]
    fn word_boundaries() {
        assert!(uses("x = helper()", "helper"));
        assert!(!uses("x = helpers()", "helper"));
        assert!(!uses("x = my_helper()", "helper"));
    }

    #[test]
    fn short_ids_number_each_conflicted_entity_once_in_packet_order() {
        let mut loose = entry("x", "a\n", "b\n");
        loose.entity = None;
        let conflicts = vec![
            entry("main", "a\n", "b\n"),
            loose,
            entry("helper", "a\n", "b\n"),
            entry("main", "c\n", "d\n"),
        ];
        assert_eq!(
            short_ids(&conflicts),
            [("c1".to_owned(), "main"), ("c2".to_owned(), "helper")]
        );
        assert!(short_ids(&[]).is_empty());
    }

    #[test]
    fn short_ids_are_c_and_a_positive_number() {
        for (s, ok) in [
            ("c1", true),
            ("c12", true),
            ("c", false),
            ("c0", false),
            ("c01", false),
            ("C1", false),
            ("c1a", false),
            ("main", false),
            ("", false),
        ] {
            assert_eq!(is_short_id(s), ok, "{s}");
        }
    }

    #[test]
    fn fix_arguments_parse_sides_files_and_text() {
        let table = [
            ("c1=ours", "c1", Fix::Take(Take::Ours)),
            ("c2=theirs", "c2", Fix::Take(Take::Theirs)),
            ("c3=union", "c3", Fix::Take(Take::Union)),
            ("c4=@fix.py", "c4", Fix::With("fix.py".into())),
            ("c5=@-", "c5", Fix::With("-".into())),
            (
                "c6=import os, sys",
                "c6",
                Fix::Text("import os, sys".into()),
            ),
            ("c7=a = b", "c7", Fix::Text("a = b".into())),
        ];
        for (arg, id, fix) in table {
            let (got_id, got) = parse_fix_arg(arg).unwrap();
            assert_eq!((got_id, got), (id, fix), "{arg}");
        }
        for bad in ["c1", "main=ours", "c0=ours", "c1=", "c1=@", "=ours"] {
            assert!(parse_fix_arg(bad).is_err(), "{bad}");
        }
    }

    /// A fresh scratch dir with a work file `app.py` holding `OLD` and a
    /// packet `p/app.py.json` holding `{"old":true}`.
    fn scratch(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("yonk-resolve-save-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("p")).unwrap();
        let file = dir.join("app.py");
        let packet = dir.join("p/app.py.json");
        std::fs::write(&file, "OLD\n").unwrap();
        std::fs::write(&packet, "{\"old\":true}\n").unwrap();
        (dir, file, packet)
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for d in [dir.to_path_buf(), dir.join("p")] {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.contains("yonk-tmp") {
                    out.push(n);
                }
            }
        }
        out
    }

    #[test]
    fn save_writes_the_file_and_packet_together() {
        let (dir, file, packet) = scratch("both");
        let raw = json!({ "conflicts": [] });
        save(&file, "OLD\n", "NEW\n", &packet, Some(&raw), &dir).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "NEW\n");
        let p: Value = serde_json::from_str(&std::fs::read_to_string(&packet).unwrap()).unwrap();
        assert_eq!(p, raw);
        assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
        // Clean: the packet goes.
        save(&file, "NEW\n", "DONE\n", &packet, None, &dir).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "DONE\n");
        assert!(!packet.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn save_keeps_the_file_mode() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, file, packet) = scratch("mode");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        save(&file, "OLD\n", "NEW\n", &packet, None, &dir).unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn save_writes_through_a_symlink() {
        let (dir, file, packet) = scratch("link");
        let real = dir.join("real.py");
        std::fs::rename(&file, &real).unwrap();
        std::os::unix::fs::symlink(&real, &file).unwrap();
        save(&file, "OLD\n", "NEW\n", &packet, None, &dir).unwrap();
        assert!(std::fs::symlink_metadata(&file)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "NEW\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_packet_that_cannot_be_written_leaves_the_file_as_it_was() {
        let (dir, file, packet) = scratch("pkt-fail");
        // A non-empty directory where the packet goes: its temp file is
        // written, the rename over it fails after the file was replaced.
        std::fs::remove_file(&packet).unwrap();
        std::fs::create_dir_all(packet.join("blocker")).unwrap();
        let raw = json!({ "conflicts": [] });
        let err = save(&file, "OLD\n", "NEW\n", &packet, Some(&raw), &dir).unwrap_err();
        assert!(format!("{err:#}").contains("left as it was"), "{err:#}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "OLD\n");
        assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_packet_that_cannot_be_removed_leaves_the_file_as_it_was() {
        let (dir, file, packet) = scratch("rm-fail");
        std::fs::remove_file(&packet).unwrap();
        std::fs::create_dir_all(packet.join("blocker")).unwrap();
        let err = save(&file, "OLD\n", "NEW\n", &packet, None, &dir).unwrap_err();
        assert!(format!("{err:#}").contains("removing"), "{err:#}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "OLD\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_already_missing_packet_is_no_error_once_clean() {
        let (dir, file, packet) = scratch("rm-gone");
        std::fs::remove_file(&packet).unwrap();
        save(&file, "OLD\n", "NEW\n", &packet, None, &dir).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "NEW\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cannot_be_written_leaves_the_packet_as_it_was() {
        let (dir, file, packet) = scratch("file-fail");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir_all(file.join("blocker")).unwrap();
        let raw = json!({ "conflicts": [] });
        let err = save(&file, "OLD\n", "NEW\n", &packet, Some(&raw), &dir).unwrap_err();
        assert!(format!("{err:#}").contains("writing"), "{err:#}");
        assert_eq!(
            std::fs::read_to_string(&packet).unwrap(),
            "{\"old\":true}\n"
        );
        assert!(file.is_dir());
        assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Generated conflicted merges, resolved entity by entity. What the file must
/// hold is worked out from the model's own function texts and the unchanged
/// separators between the functions, never from this module's idea of blocks
/// and regions.
#[cfg(test)]
mod property {
    use super::*;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::ops::Range;
    use yonk_core::line::{self, ConflictStyle};
    use yonk_core::merge::{merge_files, MergeOptions};

    /// At least 256 cases; a larger `PROPTEST_CASES` raises it.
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

    /// How a function conflicts.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Shape {
        /// Both sides change the same line.
        Line,
        /// Both sides change two lines far apart: two blocks in one entity.
        Two,
        /// Both sides change the parameter.
        Signature,
        /// Deleted on one side, edited on the other.
        OursDeleted,
        TheirsDeleted,
        /// One side drops the line that the other changes.
        OursDropped,
        TheirsDropped,
        /// Added on both sides with different bodies.
        Added,
    }
    use Shape::*;
    const SHAPES: [Shape; 8] = [
        Line,
        Two,
        Signature,
        OursDeleted,
        TheirsDeleted,
        OursDropped,
        TheirsDropped,
        Added,
    ];

    /// Marker-like text in the value of the function's `x`.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Noise {
        Quiet,
        /// The file's own marker inside a one-line string.
        Inline(char),
        /// A line of a multi-line string that is a marker of the other size.
        OtherSize(char),
    }

    #[derive(Debug, Clone)]
    struct Func {
        shape: Shape,
        noise: Noise,
        /// The base, ours and theirs values, all different. From a small
        /// range, so functions often hold the same conflicting lines, or
        /// one whose text starts another's (`x = 1`, `x = 10`).
        values: [u8; 3],
        /// Whether the function names all the others (in a string: a call
        /// would rightly be refused once its target is deleted).
        mentions: bool,
    }

    /// The unchanged item before a function.
    #[derive(Debug, Clone, Copy)]
    enum Sep {
        Const,
        Func,
        /// A function with a string that holds a `=======` line of the
        /// file's own size (the only marker that is no conflict by itself).
        Mid,
    }

    #[derive(Debug, Clone)]
    struct Case {
        lang: Language,
        style: ConflictStyle,
        size: usize,
        /// Whether the markers name their entity, as the merge driver's do.
        tagged: bool,
        /// Whether the merge inputs are at hand (an unfinished `git merge`).
        staged: bool,
        /// Blank lines between items.
        gap: usize,
        /// Whether an unchanged item follows the last function.
        tail: bool,
        funcs: Vec<Func>,
        seps: Vec<Sep>,
    }

    /// How the functions of a file relate.
    #[derive(Debug, Clone, Copy)]
    enum Mix {
        Free,
        /// They conflict in the very same lines.
        Twins,
        /// The first is deleted on one side, names the second, and holds the
        /// line that side drops in the second (`x = 1`), or a longer one
        /// (`x = 10`). Its entry, once stale, must not take the second's.
        Lookalike {
            longer: bool,
        },
    }

    fn lookalike(funcs: &mut Vec<Func>, longer: bool) {
        if funcs.len() < 2 {
            funcs.push(funcs[0].clone());
        }
        let ours_gone = matches!(funcs[0].shape, OursDeleted | OursDropped | Line);
        let (shapes, kept) = if ours_gone {
            ([OursDeleted, OursDropped], 2)
        } else {
            ([TheirsDeleted, TheirsDropped], 1)
        };
        for ((f, shape), value) in funcs
            .iter_mut()
            .zip(shapes)
            .zip([if longer { 10 } else { 1 }, 1])
        {
            f.shape = shape;
            f.noise = Noise::Quiet;
            f.mentions = true;
            f.values = [2, 100, 100];
            f.values[kept] = value;
        }
    }

    fn case() -> impl Strategy<Value = Case> {
        let mark = || select(vec!['<', '|', '=', '>']);
        let func = (
            select(&SHAPES[..]),
            prop_oneof![
                2 => Just(Noise::Quiet),
                1 => mark().prop_map(Noise::Inline),
                1 => mark().prop_map(Noise::OtherSize),
            ],
            Just([1u8, 10, 100, 2]).prop_shuffle(),
            any::<bool>(),
        )
            .prop_map(|(shape, noise, [b, o, t, _], mentions)| Func {
                shape,
                noise,
                values: [b, o, t],
                mentions,
            });
        let styles = vec![
            ConflictStyle::Merge,
            ConflictStyle::Diff3,
            ConflictStyle::Zdiff3,
        ];
        (
            (
                select(vec![Language::TypeScript, Language::Python, Language::Go]),
                select(styles),
                select(vec![7usize, 11]),
            ),
            (any::<bool>(), any::<bool>(), 1usize..3, any::<bool>()),
            prop::collection::vec(func, 1..=4),
            prop_oneof![
                3 => Just(Mix::Free),
                3 => Just(Mix::Twins),
                2 => any::<bool>().prop_map(|longer| Mix::Lookalike { longer }),
            ],
            prop::collection::vec(select(vec![Sep::Const, Sep::Func, Sep::Mid]), 5),
        )
            .prop_map(
                |((lang, style, size), (tagged, staged, gap, tail), mut funcs, mix, seps)| {
                    match mix {
                        Mix::Free => {}
                        Mix::Twins => {
                            let first = funcs[0].clone();
                            funcs.fill(first);
                        }
                        Mix::Lookalike { longer } => lookalike(&mut funcs, longer),
                    }
                    Case {
                        lang,
                        style,
                        size,
                        tagged,
                        staged,
                        gap,
                        tail,
                        funcs,
                        seps,
                    }
                },
            )
    }

    impl Case {
        fn path(&self) -> &'static str {
            match self.lang {
                Language::Python => "a.py",
                Language::Go => "a.go",
                _ => "a.ts",
            }
        }

        /// A string literal over three lines.
        fn long_string(&self, line: &str) -> String {
            let q = if self.lang == Language::Python {
                "\"\"\""
            } else {
                "`"
            };
            format!("{q}\n{line}\n{q}")
        }

        fn function(&self, name: &str, param: &str, body: &[(String, String)]) -> String {
            let (head, end) = match self.lang {
                Language::Python => (format!("def {name}({param}):\n"), ""),
                Language::Go => (format!("func {name}({param} int) {{\n"), "}\n"),
                _ => (format!("function {name}({param}: number) {{\n"), "}\n"),
            };
            let mut s = head;
            for (var, value) in body {
                s += &match self.lang {
                    Language::Python => format!("    {var} = {value}\n"),
                    Language::Go => format!("\t{var} := {value}\n"),
                    _ => format!("  const {var} = {value};\n"),
                };
            }
            s + end
        }

        fn separator(&self, i: usize) -> String {
            let value = match (self.seps[i], self.lang) {
                (Sep::Const, Language::Python) => return format!("SEP{i} = 0\n"),
                (Sep::Const, Language::Go) => return format!("const SEP{i} = 0\n"),
                (Sep::Const, _) => return format!("const SEP{i} = 0;\n"),
                (Sep::Func, _) => "0".to_owned(),
                (Sep::Mid, _) => self.long_string(&"=".repeat(self.size)),
            };
            self.function(&format!("keep{i}"), "a", &[("kept".into(), value)])
        }

        /// Function `i` in base, ours and theirs (`None`: not there).
        fn texts(&self, i: usize) -> [Option<String>; 3] {
            let f = &self.funcs[i];
            let marks = |c: char, n: usize| c.to_string().repeat(n);
            [0, 1, 2].map(|side| {
                let gone = match f.shape {
                    Added => side == 0,
                    OursDeleted => side == 1,
                    TheirsDeleted => side == 2,
                    _ => false,
                };
                if gone {
                    return None;
                }
                let v = f.values[side];
                // The packet looks for a block's sides anywhere in a function's
                // text and takes the first that fits, so unchanged text that
                // holds them (`x = 10`, or `x = 1` in it) gets a later
                // function's block: before another function, the unchanged
                // `x` has a value no other one has.
                let x = match f.shape {
                    Signature if i + 1 < self.funcs.len() => 0,
                    Signature => f.values[0],
                    _ => v,
                };
                let value = match f.noise {
                    Noise::Quiet => x.to_string(),
                    Noise::Inline(c) => format!("\"{} {x}\"", marks(c, self.size)),
                    Noise::OtherSize(c) => {
                        self.long_string(&format!("{} {x}", marks(c, 18 - self.size)))
                    }
                };
                let dropped = match f.shape {
                    OursDropped => side == 1,
                    TheirsDropped => side == 2,
                    _ => false,
                };
                let mut body = Vec::new();
                if !dropped {
                    body.push(("x".to_owned(), value));
                }
                if matches!(f.shape, OursDropped | TheirsDropped) {
                    body.push(("rest".into(), "0".into()));
                }
                if f.shape == Two {
                    body.extend((0..5).map(|k| (format!("k{k}"), format!("a + {k}"))));
                    body.push(("y".into(), v.to_string()));
                }
                // A function deleted and one with the same body added are a
                // rename to the merge (and one entity in the packet): beside
                // a deleted one, an added one has lines of its own.
                let deletes = |f: &Func| matches!(f.shape, OursDeleted | TheirsDeleted);
                if f.shape == Added && self.funcs.iter().any(deletes) {
                    body.extend((0..4).map(|k| {
                        let var = format!("own{i}{k}");
                        (var, format!("{}", 1000 * (i + 1) + 37 * k))
                    }));
                }
                if f.mentions {
                    let others = (0..self.funcs.len()).filter(|&j| j != i);
                    let names: Vec<_> = others.map(|j| format!("f{j}")).collect();
                    body.push(("see".into(), format!("\"{}\"", names.join(" "))));
                }
                let param = if f.shape == Signature {
                    format!("a{v}")
                } else {
                    "a".into()
                };
                Some(self.function(&format!("f{i}"), &param, &body))
            })
        }

        /// The file in base, ours and theirs.
        fn versions(&self) -> [String; 3] {
            let mut files = [(); 3].map(|()| Vec::new());
            for i in 0..self.funcs.len() {
                for (items, text) in files.iter_mut().zip(self.texts(i)) {
                    items.push(self.separator(i));
                    items.extend(text);
                }
            }
            let gap = "\n".repeat(self.gap);
            files.map(|mut items| {
                if self.lang == Language::Go {
                    items.insert(0, "package p\n".into());
                }
                if self.tail {
                    items.push(self.separator(self.funcs.len()));
                }
                items.join(&gap)
            })
        }
    }

    /// A merged case.
    struct Merged {
        case: Case,
        stages: [String; 3],
        packet: Packet,
        text: String,
        /// Each function's part of `text`.
        chunks: Vec<Range<usize>>,
        /// Each function's part of ours and of theirs.
        sides: [Vec<String>; 2],
    }

    fn merged(case: &Case) -> Merged {
        let stages = case.versions();
        let [base, ours, theirs] = &stages;
        let opts = MergeOptions {
            line: line::MergeOptions {
                style: case.style,
                marker_size: case.size,
                ..Default::default()
            },
            ..Default::default()
        };
        let out = merge_files(Path::new(case.path()), base, ours, theirs, &opts).unwrap();
        let mut text = out.text().to_owned();
        let packet = packet::build(
            &packet::PacketInput {
                path: case.path(),
                base,
                ours,
                theirs,
                merged: &text,
                marker_size: case.size,
            },
            packet::Intent::default(),
        );
        if case.tagged {
            text = packet::annotate_entity_markers(&text, &packet, "p.json");
        }
        let names: Vec<_> = packet
            .conflicts
            .iter()
            .map(|c| c.entity.clone().unwrap_or_default())
            .collect();
        let want: Vec<_> = (0..case.funcs.len()).map(|i| format!("f{i}")).collect();
        assert_eq!(names, want, "the packet of\n{text}");
        let chunks = split(case, &text);
        let sides = [ours, theirs].map(|side| {
            let parts = split(case, side).into_iter();
            parts.map(|r| side[r].to_owned()).collect()
        });
        Merged {
            case: case.clone(),
            stages,
            packet,
            text,
            chunks,
            sides,
        }
    }

    /// Where each function's part of `text` is: between two separators.
    fn split(case: &Case, text: &str) -> Vec<Range<usize>> {
        let mut at = 0;
        let mut seps: Vec<Range<usize>> = (0..case.funcs.len() + usize::from(case.tail))
            .map(|i| {
                let sep = case.separator(i);
                let start = at + text[at..].find(&sep).expect("separator kept");
                at = start + sep.len();
                start..at
            })
            .collect();
        if !case.tail {
            seps.push(text.len()..text.len());
        }
        seps.windows(2).map(|w| w[0].end..w[1].start).collect()
    }

    /// What became of a function.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum State {
        Open,
        Ours,
        Theirs,
    }

    impl State {
        fn take(self) -> Take {
            match self {
                State::Theirs => Take::Theirs,
                _ => Take::Ours,
            }
        }
    }

    impl Merged {
        fn ctx(&self) -> Ctx<'_> {
            Ctx {
                lang: Some(self.case.lang),
                size: self.case.size,
                stages: self.case.staged.then_some(&self.stages),
            }
        }

        /// The file with each function in its state (a resolved one's part
        /// is that side's own text between the same separators), and where
        /// each function's part of it starts.
        fn expected(&self, states: &[State]) -> (String, Vec<usize>) {
            let mut out = String::new();
            let mut starts = Vec::new();
            let mut at = 0;
            for (i, chunk) in self.chunks.iter().enumerate() {
                out += &self.text[at..chunk.start];
                starts.push(out.len());
                at = chunk.end;
                out += match states[i] {
                    State::Open => &self.text[chunk.clone()],
                    State::Ours => &self.sides[0][i],
                    State::Theirs => &self.sides[1][i],
                };
            }
            (out + &self.text[at..], starts)
        }

        /// 1-based lines of the opening markers in function `i`'s part of
        /// `text`, which starts at `start`.
        fn opening_lines(&self, i: usize, text: &str, start: usize) -> Vec<usize> {
            let marker = "<".repeat(self.case.size) + " ";
            let before = text[..start].matches('\n').count();
            let chunk = &text[start..start + self.chunks[i].len()];
            let lines = chunk.lines().enumerate();
            lines
                .filter(|(_, l)| l.starts_with(&marker))
                .map(|(n, _)| before + n + 1)
                .collect()
        }

        /// Whether function `i`'s blocks can't be told from another's: the
        /// markers name no entity, and every side of a block of one of them
        /// is also text of the other.
        fn ambiguous(&self, i: usize) -> bool {
            !self.case.tagged
                && (0..self.chunks.len())
                    .any(|j| j != i && (self.block_fits(i, j) || self.block_fits(j, i)))
        }

        fn block_fits(&self, of: usize, other: usize) -> bool {
            self.block_in(of, other, "\n")
        }

        /// Whether every side of a block of `of` is in the texts of `other`,
        /// with `edge` around it (a line break: as whole lines).
        fn block_in(&self, of: usize, other: usize, edge: &str) -> bool {
            let [_, ours, theirs] = self.case.texts(other);
            sides(&self.text[self.chunks[of].clone()], self.case.size)
                .iter()
                .any(|[o, _, t]| {
                    let fits = |side: &str, text: &Option<String>| {
                        side.trim().is_empty()
                            || text.as_ref().is_some_and(|x| {
                                let side = side.trim_matches('\n');
                                format!("\n{x}").contains(&format!("{edge}{side}{edge}"))
                            })
                    };
                    fits(o, &ours) && fits(t, &theirs)
                })
        }
    }

    /// Ours, base and theirs of each conflict block.
    fn sides(text: &str, size: usize) -> Vec<[String; 3]> {
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        blocks(&lines, size)
            .iter()
            .map(|b| [b.ours(), b.base_lines(), b.theirs()].map(|r| lines[r].concat()))
            .collect()
    }

    /// Take a side for each of `order`, as `run` does. `Ok(false)`: refused
    /// on the way, which only ambiguous blocks may be.
    fn take_all(m: &Merged, order: &[(usize, State)]) -> Result<bool, TestCaseError> {
        let mut packet = m.packet.clone();
        let mut text = m.text.clone();
        let mut states = vec![State::Open; m.chunks.len()];
        for &(i, state) in order {
            let name = format!("f{i}");
            let at = packet
                .conflicts
                .iter()
                .position(|c| c.entity.as_deref() == Some(&name));
            let entry = packet.conflicts.remove(at.unwrap());
            let fix = take_side(&entry, state.take()).unwrap();
            let done = match resolve(&m.ctx(), &text, &entry, &fix) {
                Ok(done) => done,
                Err(e) => {
                    prop_assert!(m.ambiguous(i), "{name} {state:?} refused: {e:?}\n{text}");
                    return Ok(false);
                }
            };
            states[i] = state;
            let (want, starts) = m.expected(&states);
            prop_assert_eq!(&done.text, &want, "{} {:?} in\n{}", name, state, text);
            text = done.text;
            // The other conflicts, with the same sides, and where they are.
            let open = || (0..states.len()).filter(|&j| states[j] == State::Open);
            let left: Vec<_> = open()
                .flat_map(|j| sides(&m.text[m.chunks[j].clone()], m.case.size))
                .collect();
            prop_assert_eq!(sides(&text, m.case.size), left);
            relocate(&mut packet, &text);
            prop_assert_eq!(packet.conflicts.len(), open().count());
            for (j, entry) in open().zip(&packet.conflicts) {
                if !m.ambiguous(j) {
                    prop_assert_eq!(&entry.lines, &m.opening_lines(j, &text, starts[j]));
                }
            }
        }
        if !states.contains(&State::Open) {
            prop_assert!(packet::is_resolved(&text, m.case.size), "{text}");
        }
        Ok(true)
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn taking_a_side_changes_only_that_entity(case in case()) {
            let m = merged(&case);
            for i in 0..m.chunks.len() {
                for state in [State::Ours, State::Theirs] {
                    take_all(&m, &[(i, state)])?;
                }
            }
        }

        #[test]
        fn any_order_gives_the_same_file(
            case in case(),
            theirs in any::<[bool; 4]>(),
            order in Just([0usize, 1, 2, 3]).prop_shuffle(),
        ) {
            let m = merged(&case);
            // Every step is compared with the model, so both end the same.
            for order in [[0, 1, 2, 3], order] {
                let picks: Vec<_> = order
                    .into_iter()
                    .filter(|&i| i < m.chunks.len())
                    .map(|i| (i, if theirs[i] { State::Theirs } else { State::Ours }))
                    .collect();
                take_all(&m, &picks)?;
            }
        }
    }

    fn entry_of(m: &Merged, i: usize) -> &EntityConflict {
        &m.packet.conflicts[i]
    }

    fn args(entity: Option<&str>, fixes: &[&str]) -> ResolveArgs {
        ResolveArgs {
            target: entity.map_or("a".to_owned(), |e| format!("a::{e}")),
            fixes: fixes.iter().map(|f| (*f).to_owned()).collect(),
            with: None,
            take: fixes.is_empty().then_some(Take::Ours),
            resolver: None,
            dry_run: false,
        }
    }

    /// `text` cut somewhere.
    fn cut<'a>(text: &'a str, at: &Index) -> &'a str {
        let mut at = at.index(text.len() + 1);
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        &text[..at]
    }

    /// One edit of a file's lines.
    #[derive(Debug, Clone)]
    enum Edit {
        Drop(Index),
        Repeat(Index, Index),
        Insert(Index, String),
        /// A marker of the file's own size.
        Marker(Index, char),
        /// The same in a line of a string.
        Quoted(Index, char),
        Cut(Index),
    }

    fn edit() -> impl Strategy<Value = Edit> {
        let at = any::<Index>;
        let mark = || select(vec!['<', '|', '=', '>']);
        prop_oneof![
            at().prop_map(Edit::Drop),
            (at(), at()).prop_map(|(a, b)| Edit::Repeat(a, b)),
            (at(), any::<String>()).prop_map(|(a, s)| Edit::Insert(a, s)),
            (at(), mark()).prop_map(|(a, c)| Edit::Marker(a, c)),
            (at(), mark()).prop_map(|(a, c)| Edit::Quoted(a, c)),
            at().prop_map(Edit::Cut),
        ]
    }

    fn garble(case: &Case, text: &str, edits: &[Edit]) -> String {
        let mut text = text.to_owned();
        for edit in edits {
            let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect();
            let n = lines.len();
            let marker = |c: &char| c.to_string().repeat(case.size);
            match edit {
                Edit::Drop(a) if n > 0 => drop(lines.remove(a.index(n))),
                Edit::Repeat(a, b) if n > 0 => {
                    let line = lines[a.index(n)].clone();
                    lines.insert(b.index(n), line);
                }
                Edit::Insert(a, s) => lines.insert(a.index(n + 1), s.clone()),
                Edit::Marker(a, c) => lines.insert(a.index(n + 1), marker(c) + "\n"),
                Edit::Quoted(a, c) => {
                    lines.insert(a.index(n + 1), case.long_string(&marker(c)) + "\n");
                }
                Edit::Cut(a) => lines = vec![cut(&text, a).to_owned()],
                Edit::Drop(_) | Edit::Repeat(..) => {}
            }
            text = lines.concat();
        }
        text
    }

    proptest! {
        #![proptest_config(config())]

        /// `plan` and `resolve` are what decides: they write nothing, and
        /// `run` saves the file only after an `Ok`, so an `Err` here means
        /// that nothing changed.
        #[test]
        fn a_bad_target_or_fix_is_refused(case in case()) {
            let m = merged(&case);
            let n = m.chunks.len();
            for bad in [args(Some("nope"), &[]), args(Some("c99"), &[]), args(None, &["c1=ours", "c99=ours"])] {
                let entity = bad.target.split_once("::").map(|(_, e)| e);
                prop_assert!(plan("a", entity, &bad, &m.packet).is_err());
            }
            for i in 0..n {
                let name = format!("f{i}");
                let entry = entry_of(&m, i);
                let refused = |entry: &EntityConflict, text: &str, fix: &str| {
                    let got = resolve(&m.ctx(), text, entry, fix);
                    prop_assert!(got.is_err(), "{fix:?} for {:?} in\n{text}", entry.entity);
                    Ok(())
                };
                // Fixes that don't parse, and one that is still a conflict.
                let broken = match case.lang {
                    Language::Python => format!("def {name}(:\n    x = 1\n"),
                    Language::Go => format!("func {name}( {{\n\tx := 1\n}}\n"),
                    _ => format!("function {name}( {{\n  const x = 1;\n}}\n"),
                };
                refused(entry, &m.text, &broken)?;
                refused(entry, &m.text, &m.text[m.chunks[i].clone()])?;
                // An entity the file does not have.
                let other = |t: &Option<String>| t.as_ref().map(|t| t.replace(&name, "nope"));
                let mut nope = entry.clone();
                nope.entity = Some("nope".into());
                (nope.ours, nope.theirs) = (other(&entry.ours), other(&entry.theirs));
                for take in [Take::Ours, Take::Theirs] {
                    refused(&nope, &m.text, &take_side(&nope, take).unwrap())?;
                }
                // One that is resolved already.
                for (state, side) in [(State::Ours, 0), (State::Theirs, 1)] {
                    let mut states = vec![State::Open; n];
                    states[i] = state;
                    let (text, _) = m.expected(&states);
                    prop_assert!(text.contains(&m.sides[side][i]));
                    for take in [Take::Ours, Take::Theirs] {
                        refused(entry, &text, &take_side(entry, take).unwrap())?;
                    }
                }
            }
        }

        /// In a file that lost its end, a fix still changes nothing outside
        /// the part of the entity it is for.
        #[test]
        fn a_truncated_file_loses_nothing_else(case in case(), at in any::<Index>()) {
            let m = merged(&case);
            let text = cut(&m.text, &at);
            for (i, chunk) in m.chunks.iter().enumerate() {
                for take in [Take::Ours, Take::Theirs] {
                    let entry = entry_of(&m, i);
                    let fix = take_side(entry, take).unwrap();
                    let Ok(done) = resolve(&m.ctx(), text, entry, &fix) else {
                        continue;
                    };
                    prop_assert!(chunk.start < text.len(), "f{i} is not in\n{text}");
                    let after = text.get(chunk.end..).unwrap_or("");
                    let kept = done.text.starts_with(&text[..chunk.start]) && done.text.ends_with(after);
                    prop_assert!(kept, "f{i} {take:?} in\n{text}\ngave\n{}", done.text);
                }
            }
        }

        #[test]
        fn garbage_never_panics(
            case in case(),
            edits in prop::collection::vec(edit(), 1..6),
            size in select(vec![0, 7, 11, usize::MAX]),
            junk in any::<String>(),
        ) {
            let m = merged(&case);
            let text = garble(&case, &m.text, &edits);
            let ctx = Ctx { size, ..m.ctx() };
            let mut packet = m.packet.clone();
            packet.marker_size = size;
            for entry in &m.packet.conflicts {
                let side = take_side(entry, Take::Theirs).unwrap();
                for fix in [&side, &junk] {
                    let _ = resolve(&ctx, &text, entry, fix);
                }
            }
            relocate(&mut packet, &text);
            let mut raw = serde_json::to_value(&packet).unwrap();
            raw["hunks"] = json!([]);
            update_raw(&mut raw, &packet, &text);
            for side in [Side::Base, Side::Ours, Side::Theirs] {
                side_text(&text, marker_len(size), side);
            }
        }
    }

    /// The cases above do resolve conflicts of every kind.
    #[test]
    fn the_generator_reaches_resolve() {
        let seen = RefCell::new(BTreeMap::<String, usize>::new());
        let count = |what: String| *seen.borrow_mut().entry(what).or_default() += 1;
        TestRunner::new(config())
            .run(&(case(), any::<Index>()), |(case, at)| {
                let m = merged(&case);
                let order: Vec<_> = (0..m.chunks.len()).map(|i| (i, State::Theirs)).collect();
                if take_all(&m, &order)? {
                    count(format!("{:?}", case.lang));
                    count(format!("{:?}", case.style));
                    count(format!("size {}", case.size));
                    count(format!("tagged {}", case.tagged));
                    count(format!("staged {}", case.staged));
                    count(format!("many {}", m.chunks.len() > 1));
                    for f in &case.funcs {
                        count(format!("{:?}", f.shape));
                        if f.mentions && case.funcs.len() > 1 {
                            count("mentions".into());
                        }
                        let noise = format!("{:?}", f.noise);
                        count(noise.split('(').next().unwrap_or_default().to_owned());
                    }
                } else {
                    count("refused".into());
                }
                if (0..m.chunks.len()).any(|i| m.ambiguous(i)) {
                    count("twins".into());
                }
                let n = m.chunks.len();
                let pairs = || (0..n).flat_map(|i| (0..n).map(move |j| (i, j)));
                let untagged = || pairs().filter(|&(i, j)| i != j && !case.tagged);
                if untagged().any(|(i, j)| m.block_in(i, j, "") && !m.block_fits(i, j)) {
                    count("prefix".into());
                }
                // Another function's block fits one that is deleted on a side
                // and names that function.
                if untagged().any(|(i, j)| {
                    let f = &case.funcs[j];
                    let deletes = matches!(f.shape, OursDeleted | TheirsDeleted);
                    deletes && f.mentions && m.block_fits(i, j)
                }) {
                    count("deleted mention".into());
                }
                let text = cut(&m.text, &at);
                if text.len() < m.text.len() && !sides(text, case.size).is_empty() {
                    count("cut after a block".into());
                }
                Ok(())
            })
            .unwrap();
        let seen = seen.into_inner();
        let mut want: Vec<String> = SHAPES.iter().map(|s| format!("{s:?}")).collect();
        want.extend(
            [
                "typescript",
                "python",
                "go",
                "Merge",
                "Diff3",
                "Zdiff3",
                "size 7",
                "size 11",
                "tagged true",
                "tagged false",
                "staged true",
                "staged false",
                "many true",
                "many false",
                "Quiet",
                "Inline",
                "OtherSize",
                "refused",
                "twins",
                "mentions",
                "prefix",
                "deleted mention",
                "cut after a block",
            ]
            .map(str::to_owned),
        );
        for what in want {
            let n = seen.get(&what).copied().unwrap_or(0);
            assert!(n >= 10, "{what}: only {n} cases in {seen:?}");
        }
    }
}
