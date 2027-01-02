//! `yonk why [<path>...]`: after a merge stops with conflicts, say per file
//! why Yonk could not merge it and what to do next (bead yonk-dff.23).
//!
//! For each unmerged path in the index (or only the given paths and the
//! unmerged files under given directories), the three versions are read from
//! the index stages and handed to the `yonk bench --why` classifier
//! ([`crate::bench::why::classify_stages`]), so the reasons are the bench's:
//! `delete_vs_change`, `unsupported_file`, `parse_error`,
//! `same_entity_both_sides`, `toplevel_region`, `structured_clash`, `other`.
//! A file the repository does not route to the yonk driver (its `merge`
//! attribute is not `yonk`) is `unsupported_file` with `routed: false`,
//! unless Yonk's attribute lines would route it but the repo's own
//! `merge=<driver>` (union or a custom driver, which `yonk setup` keeps)
//! decides it: that is `repo_attribute`, with the setting as its detail,
//! since running `yonk setup` would not change it (bead yonk-cw70). So is
//! a file one of git's built-in settings (`-merge`, `merge`, `merge=text`,
//! `merge=binary`) keeps from yonk when that setting comes from a file read
//! after Yonk's root lines (a `.gitattributes` below the root, or
//! `info/attributes`): `yonk setup` cannot override it either, and the next
//! step names that file (bead yonk-uczi). The same goes for `!merge`, which
//! leaves the attribute unspecified there (bead yonk-dwlt).
//!
//! One line per file: `<path>  <reason>  <entity or key or ->  next: <step>`.
//! Paths are relative to the current directory. `--json` prints one
//! `yonk/why` document (`schemas/why.schema.json`). With no conflicted file
//! it prints nothing (with `--json`, an empty `files` list) and exits 0.
//! When `yonk merge` wrote a conflict packet for the file, the next step
//! points to `yonk conflicts <path>`, which shows each conflicted block's
//! ours, base and theirs (bead yonk-7btj). So does the step of a file yonk
//! merged by lines because it has no entity merge for its kind (routed
//! `unsupported_file`, `other`) and of a non-lockfile `structured_clash`
//! (bead yonk-3whs); a lockfile's step stays `yonk lock fix`.
//! Only an open packet counts: once the file has no conflict markers left
//! (or is gone), a leftover packet is stale and the step is the usual one
//! (bead yonk-onhw).
//!
//! A `nested_insert` conflict points to `yonk restack` when the merge is of a
//! stacked branch and its base already holds the parent as a squash merge
//! (an absorbed parent tip, bead yonk-mips); otherwise a person decides.
//!
//! A generated file (a header on both sides, or `linguist-generated`, see
//! [`generated`]) is not edited by hand: its step names the generator and says
//! to regenerate it, but only once no file it may be made from is unmerged;
//! until then the step names the file to resolve first (bead yonk-cw5k9.18).
//! Without Go's header the other generated files may be among its sources, so
//! the step says to merge what the generator reads before running it.
//! Lockfiles, a deleted side and the restack step keep their own steps.
//!
//! Read-only: it moves no ref and does not touch the index or the worktree
//! (`git merge-tree --write-tree` may write loose objects).

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::structured;
use yonk_core::Language;

use crate::bench::why::{self, FileWhy, Reason, StageSource, Stages};
use crate::gitread;
use crate::json_out;
use crate::merge_cmd::generated;

#[derive(Args, Debug)]
pub struct WhyArgs {
    /// Conflicted files, or directories holding them (default: every unmerged path).
    pub paths: Vec<String>,
    /// Print one `yonk/why` JSON document instead of text (see `schemas/why.schema.json`).
    #[arg(long)]
    pub json: bool,
}

/// One conflicted file, explained.
#[derive(Debug, PartialEq, Eq)]
struct Explained {
    /// Relative to the current directory.
    path: String,
    why: FileWhy,
    /// Whether the file's `merge` attribute routes it to yonk.
    routed: bool,
    /// The named entity a conflict block lies in (`same_entity_both_sides`).
    entity: Option<String>,
    next: String,
}

pub fn run(args: WhyArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let top = gitread::git(&cwd, &["rev-parse", "--show-toplevel"])
        .context("not inside a git repository")?;
    let top = PathBuf::from(top.trim());
    let prefix = gitread::git(&cwd, &["rev-parse", "--show-prefix"])?
        .trim()
        .to_string();
    let explained = explain(&top, &prefix, &args.paths)?;
    if args.json {
        let files: Vec<Value> = explained.iter().map(to_json).collect();
        json_out::print(&json_out::stamp("why", json!({ "files": files })));
    } else {
        for e in &explained {
            let subject = e
                .entity
                .as_deref()
                .or(e.why.detail.as_deref())
                .unwrap_or("-");
            println!(
                "{}  {}  {subject}  next: {}",
                e.path,
                e.why.reason.key(),
                e.next
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn to_json(e: &Explained) -> Value {
    json!({
        "path": e.path,
        "reason": e.why.reason.key(),
        "detail": e.why.detail,
        "entity": e.entity,
        "routed": e.routed,
        "next": e.next,
    })
}

/// Classify every unmerged path under `wanted` (repo-relative after
/// `prefix`, the current directory inside the repository).
fn explain(top: &Path, prefix: &str, wanted: &[String]) -> Result<Vec<Explained>> {
    let out = git_bytes(top, &["ls-files", "--unmerged", "-z"])?;
    let stages = why::parse_stages(&out);
    let wanted: Vec<String> = wanted.iter().map(|p| repo_path(prefix, p)).collect();
    let mut paths: Vec<&String> = stages
        .keys()
        .filter(|p| wanted.is_empty() || wanted.iter().any(|w| covers(w, p)))
        .collect();
    paths.sort();
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let attrs = merge_attrs(top, &paths)?;
    let deciders = overriding_files(top, &attrs, &paths);
    // Where `yonk merge` keeps conflict packets; without it, no packet hints.
    let git_dir = git_bytes(top, &["rev-parse", "--absolute-git-dir"])
        .ok()
        .and_then(|out| String::from_utf8(out).ok())
        .map(|s| PathBuf::from(s.trim_end_matches(['\n', '\r'])));
    let none = Stages::default();
    // The restack hint costs up to 200 `git merge-tree` runs: at most once,
    // and only when some file is a nested insertion.
    let mut hint: Option<Option<RestackHint>> = None;
    let mut generated = GeneratedFiles {
        top,
        stages: &stages,
        marks: None,
        headers: HashMap::new(),
    };
    Ok(paths
        .into_iter()
        .map(|path| {
            let attr = attrs.get(path.as_str()).map(String::as_str);
            let is_routed = attr == Some("yonk");
            let decider = deciders.get(path.as_str()).map(|f| {
                if Path::new(f).is_absolute() {
                    f.clone()
                } else {
                    relative(prefix, f)
                }
            });
            let setting = kept_repo_driver(path, attr)
                .or_else(|| decider.as_ref().and(attr).and_then(builtin_setting));
            let why = match setting {
                Some(setting) => FileWhy {
                    path: path.clone(),
                    reason: Reason::RepoAttribute,
                    detail: Some(setting),
                    keys: Vec::new(),
                },
                None => {
                    let source = StageSource {
                        routed: is_routed,
                        blob: &|oid| git_bytes(top, &["cat-file", "blob", oid]),
                        result: &|| std::fs::read(top.join(path)).ok(),
                    };
                    why::classify_stages(path, stages.get(path).unwrap_or(&none), &source)
                }
            };
            let entity = match why.reason {
                Reason::SameEntityBothSides | Reason::DeleteVsEdit => conflicted_entity(top, path),
                _ => None,
            };
            let shown = relative(prefix, path);
            let packet = git_dir
                .as_deref()
                .is_some_and(|g| crate::conflicts_cmd::has_packet(g, top, path));
            let restack = if why.detail.as_deref() == Some(why::NESTED_INSERT) {
                hint.get_or_insert_with(|| restack_hint(top)).as_ref()
            } else {
                None
            };
            let own_step =
                restack.is_some() || why.reason == Reason::DeleteVsChange || is_lockfile(path);
            let regenerate = if own_step {
                None
            } else {
                generated.next_step(prefix, path)
            };
            let next = regenerate.unwrap_or_else(|| {
                next_step(
                    &shown,
                    &why,
                    is_routed,
                    entity.as_deref(),
                    decider.as_deref(),
                    packet,
                    restack,
                )
            });
            Explained {
                path: shown,
                why,
                routed: is_routed,
                entity,
                next,
            }
        })
        .collect())
}

/// The generated files among the unmerged paths.
struct GeneratedFiles<'a> {
    top: &'a Path,
    stages: &'a HashMap<String, Stages>,
    /// `linguist-generated` of the unmerged paths, once asked.
    marks: Option<HashMap<String, String>>,
    /// Per path read so far, its header when it is a generated file.
    headers: HashMap<&'a str, Option<generated::Header>>,
}

impl<'a> GeneratedFiles<'a> {
    /// The header both sides of `path` have in the index. The worktree file
    /// is not read: it holds markers. A side that is missing or can't be
    /// read makes it an ordinary file.
    fn header(&mut self, path: &'a str) -> Option<&generated::Header> {
        let (top, stages) = (self.top, self.stages);
        let mark = self
            .marks
            .get_or_insert_with(|| {
                let mut args = vec!["check-attr", "-z", "linguist-generated", "--"];
                args.extend(stages.keys().map(String::as_str));
                // Git can't say: the headers still do.
                git_bytes(top, &args)
                    .map(|out| parse_check_attrs(&out))
                    .unwrap_or_default()
            })
            .get(path)
            .and_then(|value| generated::mark(value));
        self.headers
            .entry(path)
            .or_insert_with(|| {
                let [_, ours, theirs] = stages.get(path)?;
                let read = |oid: &Option<String>| {
                    git_bytes(top, &["cat-file", "blob", oid.as_deref()?]).ok()
                };
                let (ours, theirs) = (read(ours)?, read(theirs)?);
                generated::with_mark(
                    generated::both(
                        &String::from_utf8_lossy(&ours),
                        &String::from_utf8_lossy(&theirs),
                    ),
                    mark,
                )
            })
            .as_ref()
    }

    /// The step of `path` when it is generated. Every other unmerged file
    /// blocks it, whether or not it was asked about, since a header rarely
    /// lists all sources. Another generated file does so only when the header
    /// names it as a source; without Go's header it is mentioned instead,
    /// since two such files would otherwise wait for each other. Go's header
    /// does not let a file without it through.
    fn next_step(&mut self, prefix: &str, path: &'a str) -> Option<String> {
        let header = self.header(path)?.clone();
        let mut blockers: Vec<(bool, &str)> = Vec::new();
        let mut others: Vec<&str> = Vec::new();
        for other in self.stages.keys().filter(|p| *p != path) {
            let named = header
                .sources
                .iter()
                .any(|s| generated::is_source(s, other));
            let loose = self.header(other).map(|h| h.loose);
            if named || loose.is_none() || (!header.loose && loose == Some(true)) {
                blockers.push((!named, other));
            } else if header.loose {
                others.push(other);
            }
        }
        // The sources the header names first.
        blockers.sort_unstable();
        others.sort_unstable();
        let blockers: Vec<String> = blockers
            .into_iter()
            .map(|(_, p)| relative(prefix, p))
            .collect();
        let others: Vec<String> = others.into_iter().map(|p| relative(prefix, p)).collect();
        let shown = relative(prefix, path);
        let arg = shell_quote(&command_path(&shown));
        Some(generated::next_step(&header, &blockers, &others, &arg))
    }
}

/// A stacked branch whose parent `onto` already holds as a squash merge.
struct RestackHint {
    branch: String,
    onto: String,
    parent: String,
}

fn git_line(top: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(top)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(line.to_string())
}

/// First (sorted) local branch pointing at `sha`.
fn branch_at(top: &Path, sha: &str) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(top)
        .args([
            "for-each-ref",
            "--format=%(refname:short)",
            "--points-at",
            sha,
            "refs/heads/",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let mut names: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    names.sort_unstable();
    names.first().map(|n| n.to_string())
}

/// When the merge in progress joins a stacked branch and the branch it is
/// stacked on, whose parent the base side already holds as a squash merge
/// (bead yonk-mips). Never fails: any git error is `None`.
fn restack_hint(top: &Path) -> Option<RestackHint> {
    // The commit: for an annotated tag MERGE_HEAD names the tag.
    let merge_head = git_line(top, &["rev-parse", "-q", "--verify", "MERGE_HEAD^{commit}"])?;
    let head_sha = git_line(top, &["rev-parse", "-q", "--verify", "HEAD"])?;
    let current = git_line(top, &["symbolic-ref", "--short", "-q", "HEAD"]);
    // On the base branch, merging the stacked one.
    if let Ok(Some(tip)) = crate::absorbed::absorbed_tip(top, "HEAD", &merge_head) {
        if tip != merge_head {
            if let Some(branch) = branch_at(top, &merge_head) {
                return Some(RestackHint {
                    branch,
                    onto: current.unwrap_or(head_sha),
                    parent: tip,
                });
            }
        }
        return None;
    }
    // On the stacked branch, merging the base.
    let branch = current?;
    match crate::absorbed::absorbed_tip(top, &merge_head, "HEAD") {
        Ok(Some(tip)) if tip != head_sha => Some(RestackHint {
            branch,
            onto: branch_at(top, &merge_head).unwrap_or(merge_head),
            parent: tip,
        }),
        _ => None,
    }
}

/// The first named entity a conflict block of the worktree file lies in.
fn conflicted_entity(top: &Path, path: &str) -> Option<String> {
    let lang = Language::from_path(Path::new(path))?;
    let text = std::fs::read_to_string(top.join(path)).ok()?;
    why::conflicted_entity(lang, &text).flatten()
}

/// What to do about one file, as a short imperative with the command to
/// run. `path` is relative to the current directory; `decider` is the
/// attributes file a `repo_attribute` setting comes from when `yonk setup`
/// cannot override it there (see [`overriding_files`]). `packet` says a
/// conflict packet exists for the file: then a step that ends in editing
/// the conflict blocks by hand first points to `yonk conflicts <path>`.
fn next_step(
    path: &str,
    why: &FileWhy,
    routed: bool,
    entity: Option<&str>,
    decider: Option<&str>,
    packet: bool,
    restack: Option<&RestackHint>,
) -> String {
    let arg = command_path(path);
    let q = shell_quote(&arg);
    if let (Reason::SameEntityBothSides, Some(h)) = (&why.reason, restack) {
        if why.detail.as_deref() == Some(why::NESTED_INSERT) {
            let short = &h.parent[..h.parent.len().min(7)];
            let (b, o) = (shell_quote(&h.branch), shell_quote(&h.onto));
            return format!(
                "{}: {b} is stacked on {short}, which {o} already holds as a squash merge: \
                 run `git merge --abort`, then `yonk restack {b} --onto {o}`",
                nested_insert_start(entity)
            );
        }
    }
    if packet {
        let read = format!("read the blocks with `yonk conflicts {q}`, then edit by hand");
        let keep =
            format!("read the blocks with `yonk conflicts {q}`, then keep or drop them by hand");
        match why.reason {
            Reason::SameEntityBothSides if why.detail.as_deref() == Some(why::NESTED_INSERT) => {
                return format!("{}: {read}", nested_insert(entity));
            }
            Reason::SameEntityBothSides => {
                return match entity {
                    Some(e) => format!("both sides changed {e}: {read}"),
                    None => format!("both sides changed the same function: {read}"),
                }
            }
            Reason::DeleteVsEdit => {
                return match entity {
                    Some(e) => {
                        format!("one side deleted lines of {e} that the other side edited: {keep}")
                    }
                    None => format!("one side deleted lines the other side edited: {keep}"),
                }
            }
            Reason::CaughtBreak => {
                return format!("yonk refused a clean merge that would break the code: {read}")
            }
            Reason::ToplevelRegion => {
                return format!("both sides changed top-level code (imports, statements): {read}")
            }
            Reason::ParseError => {
                return format!("a side does not parse, so yonk merged lines: {read}")
            }
            // Routed to yonk but no entity or structured merge for its kind:
            // yonk merged it by lines and wrote the packet (bead yonk-3whs).
            Reason::UnsupportedFile if routed => {
                return format!(
                    "yonk has no entity merge for {} files, so it merged lines: {read}",
                    why.detail.as_deref().unwrap_or("these")
                )
            }
            // A lockfile is regenerated, not edited: its step stays.
            Reason::StructuredClash if !is_lockfile(path) => {
                return match clash_key(why) {
                    Some(k) => format!("both sides changed `{k}` differently: {read}"),
                    None => read,
                }
            }
            Reason::Other => {
                return format!(
                    "{read} ({})",
                    why.detail.as_deref().unwrap_or("unclassified")
                )
            }
            _ => {}
        }
    }
    let supported = Language::from_path(Path::new(path)).is_some()
        || structured::format_for(Path::new(path)).is_some_and(|f| !f.line_only());
    match why.reason {
        Reason::DeleteVsChange => format!(
            "one side deleted it: keep it with `git add {q}` or drop it with `git rm {q}`"
        ),
        Reason::UnsupportedFile if !routed && supported => format!(
            "not routed to the yonk driver: run `yonk setup`, then `git checkout -m -- {q}` to merge it again"
        ),
        Reason::UnsupportedFile => format!(
            "yonk has no merge for {} files: edit by hand",
            why.detail.as_deref().unwrap_or("these")
        ),
        Reason::RepoAttribute
            if decider.is_none()
                && matches!(why.detail.as_deref(), Some("-merge" | "merge=binary")) =>
        {
            let fix = if is_lockfile(path) {
                format!("regenerate it: `yonk lock fix {q}`")
            } else {
                "edit by hand".to_owned()
            };
            format!(
                "the repo's own `{}` asks git to always conflict on it, not merge it: {fix}",
                why.detail.as_deref().unwrap_or("-merge")
            )
        }
        Reason::RepoAttribute => match decider {
            Some(file) => format!(
                "the repo's own `{}` in `{file}` merges it, not yonk (that file wins over \
                 the root .gitattributes): edit by hand",
                why.detail.as_deref().unwrap_or("merge")
            ),
            None => format!(
                "the repo's own `{}` merges it, not yonk: edit by hand",
                why.detail.as_deref().unwrap_or("merge")
            ),
        },
        Reason::OverriddenAttribute => format!(
            "yonk overrode the repo's own `{}` for it: edit by hand",
            why.detail.as_deref().unwrap_or("merge")
        ),
        Reason::ParseError => {
            "a side does not parse, so yonk merged lines: edit by hand".to_string()
        }
        Reason::SameEntityBothSides if why.detail.as_deref() == Some(why::NESTED_INSERT) => {
            format!("{}: edit by hand", nested_insert(entity))
        }
        Reason::SameEntityBothSides => match entity {
            Some(e) => {
                let target = shell_quote(&format!("{arg}::{e}"));
                format!(
                    "both sides changed {e}: compare `yonk show {target} --rev :2` (ours) \
                     with `--rev :3` (theirs), then edit by hand"
                )
            }
            None => "both sides changed the same function: edit by hand".to_string(),
        },
        Reason::DeleteVsEdit => match entity {
            Some(e) => format!(
                "one side deleted lines of {e} that the other side edited: keep or drop them by hand"
            ),
            None => "one side deleted lines the other side edited: keep or drop them by hand"
                .to_string(),
        },
        Reason::CaughtBreak => {
            "yonk refused a clean merge that would break the code: edit by hand".to_string()
        }
        Reason::CrossfileKept => match why.detail.as_deref().and_then(|d| d.split_once("::")) {
            Some((other, name)) => format!(
                "its new code uses `{name}`, which conflicts in {other}: resolve {other} first, then edit by hand"
            ),
            None => "its new code uses an entity that conflicts in another file: resolve that \
                     file first, then edit by hand"
                .to_string(),
        },
        Reason::ToplevelRegion => {
            "both sides changed top-level code (imports, statements): edit by hand".to_string()
        }
        Reason::StructuredClash if is_lockfile(path) => {
            format!("regenerate it: `yonk lock fix {q}`")
        }
        Reason::StructuredClash => match clash_key(why) {
            Some(k) => format!("both sides changed `{k}` differently: edit by hand"),
            None => "edit by hand".to_string(),
        },
        Reason::Other => format!(
            "edit by hand ({})",
            why.detail.as_deref().unwrap_or("unclassified")
        ),
    }
}

/// The key a `structured_clash` names (`<format>:<key>`), unless it is
/// unknown (`?`) or the clash fell back to a line merge.
fn clash_key(why: &FileWhy) -> Option<&str> {
    why.detail
        .as_deref()
        .and_then(|d| d.split_once(':'))
        .map(|(_, k)| k)
        .filter(|k| *k != "?" && *k != "line_merge")
}

/// The step's start for a `nested_insert` block (bead yonk-mkxc): both
/// sides inserted the same lines, one inserted more. Usually a PR stacked on
/// one already squash-merged; `next_step` then points to `yonk restack` when
/// it finds the absorbed parent (bead yonk-mips). Without that, the shorter
/// side may have dropped lines on purpose, so a person decides.
fn nested_insert(entity: Option<&str>) -> String {
    format!(
        "{} (often a PR stacked on one already merged): the shorter side may have deleted \
         lines on purpose, so decide by hand which to keep",
        nested_insert_start(entity)
    )
}

fn nested_insert_start(entity: Option<&str>) -> String {
    format!(
        "both sides inserted the same lines in {}, one side more",
        entity.unwrap_or("the same function")
    )
}

fn is_lockfile(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    crate::lock_cmd::is_lockfile(name)
}

/// `path` as an argument of the commands `next_step` prints: `./` goes before
/// a leading `-`, which would read as a switch, and a leading `:`, which git
/// reads as pathspec magic. Quoting for the shell stops neither.
fn command_path(path: &str) -> Cow<'_, str> {
    if path.starts_with(['-', ':']) {
        Cow::Owned(format!("./{path}"))
    } else {
        Cow::Borrowed(path)
    }
}

/// Quote a path for a shell command line when it needs it.
fn shell_quote(s: &str) -> String {
    let plain = s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-:+@,=".contains(c));
    if plain && !s.is_empty() {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// The `merge` attribute of each of `paths` as `git check-attr` resolves it
/// (`yonk`, `union`, `unset`, `unspecified`, ...).
fn merge_attrs(top: &Path, paths: &[&String]) -> Result<HashMap<String, String>> {
    let mut args = vec!["check-attr", "-z", "merge", "--"];
    args.extend(paths.iter().map(|p| p.as_str()));
    Ok(parse_check_attrs(&git_bytes(top, &args)?))
}

/// `git check-attr -z` output (`<path>\0<attr>\0<value>\0` records): path ->
/// value. A last record that is cut short is left out.
fn parse_check_attrs(out: &[u8]) -> HashMap<String, String> {
    let mut fields: Vec<&[u8]> = out.split(|&b| b == 0).collect();
    // Every field ends with a NUL: what follows the last one is empty or cut.
    fields.pop();
    fields
        .chunks_exact(3)
        .map(|c| {
            (
                String::from_utf8_lossy(c[0]).into_owned(),
                String::from_utf8_lossy(c[2]).into_owned(),
            )
        })
        .collect()
}

/// The repo's own setting when it, not yonk, decides a file Yonk's
/// attribute lines would route to yonk: union or a custom driver, or
/// `-merge` / `merge=binary` (always conflict, yonk-9m6a), the lines `yonk
/// setup` keeps, so running it would not help. Git's line merge settings
/// (`merge`, `merge=text`, `!merge`) are `None`: `yonk setup` overrides
/// them.
fn kept_repo_driver(path: &str, attr: Option<&str>) -> Option<String> {
    let driver = attr?;
    if matches!(driver, "yonk" | "unspecified" | "set" | "text" | "")
        || !crate::bench::replay::routed_to_yonk(path)
    {
        return None;
    }
    why::repo_setting(driver)
}

/// How a built-in `merge` value that a deeper attributes file sets reads in
/// that file: `!merge` for `unspecified`, else as [`why::repo_setting`].
fn builtin_setting(value: &str) -> Option<String> {
    match value {
        "unspecified" => Some("!merge".to_owned()),
        v => why::repo_setting(v),
    }
}

/// The `merge` value [`isolated_attrs`] reports for a path no line of the
/// files it reads sets `merge` for. It is not a real driver name, so it
/// tells "not mentioned" apart from `!merge` (both are `unspecified` to a
/// plain `git check-attr`).
const PROBE: &str = "yonk-why-probe";

/// For each of `paths` that one of git's built-in `merge` settings
/// (`-merge`, `!merge`, `merge`, `merge=text`, `merge=binary`) keeps from yonk although
/// Yonk's lines would route it: the attributes file that setting comes from,
/// when `yonk setup` cannot override it there. Setup writes its lines at the
/// end of the root `.gitattributes`, so they beat the repo's own root lines
/// but not `info/attributes` or a `.gitattributes` in a subdirectory, which
/// git reads after it. Repo-relative paths, `info/attributes` as git names
/// it.
///
/// Git itself matches the patterns: `check-attr --cached` against an empty
/// index reads no `.gitattributes` at all, only `info/attributes` and the
/// file given as `core.attributesFile`, and a subdirectory's file is checked
/// with paths relative to that directory, as git reads it. Diagnosis only:
/// on any doubt or git error the file is left out (the old advice stands).
fn overriding_files(
    top: &Path,
    attrs: &HashMap<String, String>,
    paths: &[&String],
) -> HashMap<String, String> {
    let wanted: Vec<(&str, &str)> = paths
        .iter()
        .filter_map(|p| {
            let attr = attrs.get(p.as_str())?;
            (matches!(
                attr.as_str(),
                "unset" | "unspecified" | "set" | "text" | "binary"
            ) && crate::bench::replay::routed_to_yonk(p))
            .then_some((p.as_str(), attr.as_str()))
        })
        .collect();
    let mut found = HashMap::new();
    if wanted.is_empty() {
        return found;
    }
    // Each path below every directory holding a `.gitattributes`, deepest
    // first: (path, directory, path relative to it).
    let mut nested: Vec<(&str, String, String)> = Vec::new();
    for (path, _) in &wanted {
        let mut dir = path.rsplit_once('/').map(|(d, _)| d);
        while let Some(d) = dir {
            if top.join(d).join(".gitattributes").is_file() {
                nested.push((path, d.to_owned(), path[d.len() + 1..].to_owned()));
            }
            dir = d.rsplit_once('/').map(|(d, _)| d);
        }
    }
    // `info/attributes` alone, for the real paths and the relative ones (a
    // relative path it matches would blur a subdirectory's answer).
    let mut queried: Vec<&str> = wanted.iter().map(|(p, _)| *p).collect();
    queried.extend(nested.iter().map(|(_, _, rel)| rel.as_str()));
    let Ok(info) = isolated_attrs(top, b"", &queried) else {
        return found;
    };
    // Whether `info/attributes` leaves `merge` alone for a path.
    let info_silent = |p: &str| info.get(p).map(String::as_str) == Some(PROBE);
    let mut info_file = None;
    for (path, attr) in &wanted {
        if info.get(*path).map(String::as_str) == Some(*attr) {
            let file = info_file.get_or_insert_with(|| {
                git_bytes(top, &["rev-parse", "--git-path", "info/attributes"])
                    .map(|o| String::from_utf8_lossy(&o).trim().to_owned())
                    .unwrap_or_else(|_| ".git/info/attributes".to_owned())
            });
            found.insert((*path).to_owned(), file.clone());
        }
    }
    let mut dirs: Vec<&str> = nested.iter().map(|(_, d, _)| d.as_str()).collect();
    dirs.sort_unstable();
    dirs.dedup();
    let mut by_dir: HashMap<&str, HashMap<String, String>> = HashMap::new();
    for d in dirs {
        let rels: Vec<&str> = nested
            .iter()
            .filter(|(_, nd, _)| nd == d)
            .map(|(_, _, rel)| rel.as_str())
            .collect();
        let Ok(lines) = std::fs::read(top.join(d).join(".gitattributes")) else {
            continue;
        };
        if let Ok(m) = isolated_attrs(top, &lines, &rels) {
            by_dir.insert(d, m);
        }
    }
    for (path, attr) in &wanted {
        if found.contains_key(*path) || !info_silent(path) {
            continue;
        }
        // The deepest file that sets `merge` for it decides.
        let decider = nested
            .iter()
            .filter(|(p, _, _)| p == path)
            .find_map(|(_, d, rel)| {
                let value = by_dir.get(d.as_str())?.get(rel.as_str())?;
                (value != PROBE).then_some((d, rel, value))
            });
        if let Some((d, rel, value)) = decider {
            if value == attr && info_silent(rel) {
                found.insert((*path).to_owned(), format!("{d}/.gitattributes"));
            }
        }
    }
    found
}

/// The `merge` attribute of `paths` from `info/attributes` and the attribute
/// `lines` alone (no `.gitattributes`: an index that does not exist; no
/// system file). The lines are read as `core.attributesFile`, after a first
/// line `* merge=<PROBE>`, so a path neither sets `merge` for is [`PROBE`]
/// and a path they set `!merge` for is `unspecified`. They go through a
/// temporary file, removed again before this returns.
fn isolated_attrs(top: &Path, lines: &[u8], paths: &[&str]) -> Result<HashMap<String, String>> {
    let mut contents = format!("* merge={PROBE}\n").into_bytes();
    contents.extend_from_slice(lines);
    let file = TempFile::write(&contents).context("writing a temporary attributes file")?;
    let no_index = top.join(".yonk-why-no-such-index");
    let mut config = std::ffi::OsString::from("core.attributesFile=");
    config.push(&file.0);
    let out = Command::new("git")
        .arg("-C")
        .arg(top)
        .arg("-c")
        .arg(config)
        .args(["check-attr", "--cached", "-z", "merge", "--"])
        .args(paths)
        .env("GIT_INDEX_FILE", &no_index)
        .env("GIT_ATTR_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .output()
        .context("running git (is it installed?)")?;
    if !out.status.success() {
        bail!("git check-attr failed");
    }
    Ok(parse_check_attrs(&out.stdout))
}

/// A new file in the temporary directory, unique to this process and call
/// (never an existing path or link), removed when dropped.
struct TempFile(PathBuf);

impl TempFile {
    fn write(contents: &[u8]) -> std::io::Result<Self> {
        use std::io::Write;
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("yonk-why-attrs-{}-{nanos}-{n}", std::process::id()));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        // From here on the file is ours: drop removes it even if writing fails.
        let file = TempFile(path);
        f.write_all(contents)?;
        Ok(file)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A user path (relative to the current directory) as a repo-relative path
/// without `./` or a trailing `/`; `.` is the current directory.
fn repo_path(prefix: &str, path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut parts: Vec<&str> = prefix.split('/').filter(|s| !s.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

/// Whether the wanted path `w` (repo-relative; empty for the root) is
/// `path` or a directory holding it.
fn covers(w: &str, path: &str) -> bool {
    w.is_empty() || path == w || path.strip_prefix(w).is_some_and(|r| r.starts_with('/'))
}

/// A repo-relative path as seen from the directory `prefix`.
fn relative(prefix: &str, path: &str) -> String {
    if let Some(rest) = path.strip_prefix(prefix) {
        return rest.to_string();
    }
    let depth = prefix.split('/').filter(|s| !s.is_empty()).count();
    format!("{}{path}", "../".repeat(depth))
}

/// `git -C top args`, stdout as bytes; an error unless it exits 0.
fn git_bytes(top: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(top)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("running git (is it installed?)")?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_resolve_against_the_current_directory() {
        assert_eq!(repo_path("", "./src/a.py"), "src/a.py");
        assert_eq!(repo_path("src/", "a.py"), "src/a.py");
        assert_eq!(repo_path("src/", "../b.py"), "b.py");
        assert_eq!(repo_path("src/", "."), "src");
        assert!(covers("src", "src/a.py"));
        assert!(covers("", "src/a.py"));
        assert!(!covers("sr", "src/a.py"));
        assert_eq!(relative("src/", "src/a.py"), "a.py");
        assert_eq!(relative("src/", "lib/b.py"), "../lib/b.py");
        assert_eq!(relative("", "lib/b.py"), "lib/b.py");
    }

    #[test]
    fn next_steps_name_a_command_or_say_by_hand() {
        let w = |reason, detail: Option<&str>| FileWhy {
            path: String::new(),
            reason,
            detail: detail.map(str::to_owned),
            keys: Vec::new(),
        };
        let same_why = w(Reason::SameEntityBothSides, None);
        let same = next_step("a b.py", &same_why, true, Some("f"), None, false, None);
        assert!(same.contains("yonk show 'a b.py::f' --rev :2"), "{same}");
        // Bead yonk-mkxc: a nested insertion says which side to look at.
        let nested_why = w(Reason::SameEntityBothSides, Some(why::NESTED_INSERT));
        for packet in [false, true] {
            let nested = next_step("t.ts", &nested_why, true, Some("build"), None, packet, None);
            assert!(
                nested.contains("inserted the same lines in build"),
                "{nested}"
            );
            assert!(!nested.contains("longer side"), "{nested}");
            assert!(nested.contains("deleted lines on purpose"), "{nested}");
            assert_eq!(nested.contains("yonk conflicts t.ts"), packet, "{nested}");
            let hint = RestackHint {
                branch: "b".into(),
                onto: "main".into(),
                parent: "abc1234def5678".into(),
            };
            let r = next_step(
                "t.ts",
                &nested_why,
                true,
                Some("build"),
                None,
                packet,
                Some(&hint),
            );
            assert!(r.contains("yonk restack b --onto main"), "{r}");
            assert!(r.contains("git merge --abort"), "{r}");
            assert!(r.contains("abc1234"), "{r}");
            assert!(!r.contains("yonk conflicts"), "{r}");
            let hint = RestackHint {
                branch: "my branch".into(),
                ..hint
            };
            let r = next_step("t.ts", &nested_why, true, None, None, packet, Some(&hint));
            assert!(r.contains("yonk restack 'my branch' --onto main"), "{r}");
        }
        let lock = next_step(
            "web/package-lock.json",
            &w(Reason::StructuredClash, Some("package_lock:a")),
            true,
            None,
            None,
            false,
            None,
        );
        assert!(
            lock.contains("yonk lock fix web/package-lock.json"),
            "{lock}"
        );
        let unrouted = next_step(
            "a.py",
            &w(Reason::UnsupportedFile, Some(".py")),
            false,
            None,
            None,
            false,
            None,
        );
        assert!(unrouted.contains("yonk setup"), "{unrouted}");
        let txt = next_step(
            "n.txt",
            &w(Reason::UnsupportedFile, Some(".txt")),
            false,
            None,
            None,
            false,
            None,
        );
        assert!(txt.contains("edit by hand"), "{txt}");
        let dve = next_step(
            "a.py",
            &w(Reason::DeleteVsEdit, None),
            true,
            Some("f"),
            None,
            false,
            None,
        );
        assert!(dve.contains("deleted lines of f"), "{dve}");
        let caught = next_step(
            "a.py",
            &w(Reason::CaughtBreak, None),
            true,
            None,
            None,
            false,
            None,
        );
        assert!(caught.contains("edit by hand"), "{caught}");
        let kept = next_step(
            "a_test.go",
            &w(Reason::CrossfileKept, Some("a.go::run")),
            true,
            None,
            None,
            false,
            None,
        );
        assert!(
            kept.contains("uses `run`, which conflicts in a.go: resolve a.go first"),
            "{kept}"
        );
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
    }

    /// Bead yonk-7btj: with a conflict packet, the steps that end in editing
    /// the blocks by hand point to `yonk conflicts <path>`; the others don't.
    #[test]
    fn packets_point_to_yonk_conflicts() {
        let w = |reason| FileWhy {
            path: String::new(),
            reason,
            detail: None,
            keys: Vec::new(),
        };
        for (reason, entity) in [
            (Reason::SameEntityBothSides, Some("f")),
            (Reason::SameEntityBothSides, None),
            (Reason::DeleteVsEdit, Some("f")),
            (Reason::DeleteVsEdit, None),
            (Reason::CaughtBreak, None),
            (Reason::ToplevelRegion, None),
            (Reason::ParseError, None),
        ] {
            let why = w(reason);
            let with = next_step("a b.py", &why, true, entity, None, true, None);
            assert!(with.contains("`yonk conflicts 'a b.py'`"), "{with}");
            assert!(with.ends_with("by hand"), "{with}");
            if let Some(e) = entity {
                assert!(with.contains(e), "{with}");
            }
            let without = next_step("a b.py", &why, true, entity, None, false, None);
            assert!(!without.contains("yonk conflicts"), "{without}");
        }
        let same = next_step(
            "a.py",
            &w(Reason::SameEntityBothSides),
            true,
            Some("f"),
            None,
            true,
            None,
        );
        assert!(same.starts_with("both sides changed f: "), "{same}");
        for reason in [
            Reason::DeleteVsChange,
            Reason::UnsupportedFile,
            Reason::RepoAttribute,
        ] {
            let step = next_step("a.py", &w(reason), false, None, None, true, None);
            assert!(!step.contains("yonk conflicts"), "{step}");
        }
        let lock = next_step(
            "package-lock.json",
            &w(Reason::StructuredClash),
            true,
            None,
            None,
            true,
            None,
        );
        assert!(lock.contains("yonk lock fix"), "{lock}");
        assert!(!lock.contains("yonk conflicts"), "{lock}");
        // yonk-9m6a: a kept `-merge` is the repo's request for a conflict.
        let mut kept = w(Reason::RepoAttribute);
        kept.detail = Some("-merge".to_owned());
        let lock = next_step("package-lock.json", &kept, false, None, None, false, None);
        assert!(
            lock.contains("`-merge` asks git to always conflict"),
            "{lock}"
        );
        assert!(lock.contains("yonk lock fix package-lock.json"), "{lock}");
        let code = next_step("a.py", &kept, false, None, None, false, None);
        assert!(code.ends_with("edit by hand"), "{code}");
        assert!(!code.contains("yonk setup"), "{code}");
    }

    /// Bead yonk-3whs: a file yonk merged by lines (routed, no entity merge
    /// for its kind) and a non-lockfile structured clash also get packets,
    /// so their steps point to `yonk conflicts <path>` too; without a packet
    /// or for a lockfile, the old steps stand.
    #[test]
    fn line_merged_and_structured_packets_point_to_yonk_conflicts() {
        let w = |reason, detail: Option<&str>| FileWhy {
            path: String::new(),
            reason,
            detail: detail.map(str::to_owned),
            keys: Vec::new(),
        };
        // (path, why, routed, step with a packet, step without one)
        let cases = [
            (
                "notes.txt",
                w(Reason::UnsupportedFile, Some(".txt")),
                true,
                "yonk has no entity merge for .txt files, so it merged lines: \
                 read the blocks with `yonk conflicts notes.txt`, then edit by hand",
                "yonk has no merge for .txt files: edit by hand",
            ),
            (
                "my notes.txt",
                w(Reason::UnsupportedFile, None),
                true,
                "yonk has no entity merge for these files, so it merged lines: \
                 read the blocks with `yonk conflicts 'my notes.txt'`, then edit by hand",
                "yonk has no merge for these files: edit by hand",
            ),
            (
                "conf/app.json",
                w(Reason::StructuredClash, Some("json:name")),
                true,
                "both sides changed `name` differently: \
                 read the blocks with `yonk conflicts conf/app.json`, then edit by hand",
                "both sides changed `name` differently: edit by hand",
            ),
            (
                "app.toml",
                w(Reason::StructuredClash, Some("toml:line_merge")),
                true,
                "read the blocks with `yonk conflicts app.toml`, then edit by hand",
                "edit by hand",
            ),
            (
                "big.py",
                w(Reason::Other, Some("too_large")),
                true,
                "read the blocks with `yonk conflicts big.py`, then edit by hand (too_large)",
                "edit by hand (too_large)",
            ),
            // Not routed: a packet would be stale; `yonk setup` comes first.
            (
                "a.py",
                w(Reason::UnsupportedFile, Some(".py")),
                false,
                "not routed to the yonk driver: run `yonk setup`, then \
                 `git checkout -m -- a.py` to merge it again",
                "not routed to the yonk driver: run `yonk setup`, then \
                 `git checkout -m -- a.py` to merge it again",
            ),
            (
                "n.txt",
                w(Reason::UnsupportedFile, Some(".txt")),
                false,
                "yonk has no merge for .txt files: edit by hand",
                "yonk has no merge for .txt files: edit by hand",
            ),
            // A lockfile is regenerated whether or not it has a packet.
            (
                "Cargo.lock",
                w(Reason::StructuredClash, Some("cargo_lock:serde")),
                true,
                "regenerate it: `yonk lock fix Cargo.lock`",
                "regenerate it: `yonk lock fix Cargo.lock`",
            ),
        ];
        for (path, why, routed, with, without) in &cases {
            assert_eq!(next_step(path, why, *routed, None, None, true, None), *with);
            assert_eq!(
                next_step(path, why, *routed, None, None, false, None),
                *without
            );
        }
    }

    /// Bead yonk-yd6i4: a path that starts with `-` or `:` is not a switch
    /// or pathspec magic in the printed commands.
    #[test]
    fn option_like_paths_get_a_dot_slash() {
        let w = |reason| FileWhy {
            path: String::new(),
            reason,
            detail: None,
            keys: Vec::new(),
        };
        for (path, want) in [
            ("-A.py", "./-A.py"),
            (":x.py", "./:x.py"),
            ("-a b.py", "'./-a b.py'"),
            ("a-b:c.py", "a-b:c.py"),
        ] {
            let deleted = w(Reason::DeleteVsChange);
            let step = next_step(path, &deleted, true, None, None, false, None);
            assert!(step.contains(&format!("`git add {want}`")), "{step}");
            assert!(step.contains(&format!("`git rm {want}`")), "{step}");
        }
        let same = w(Reason::SameEntityBothSides);
        let step = next_step("-A.py", &same, true, Some("f"), None, false, None);
        assert!(step.contains("`yonk show ./-A.py::f --rev :2`"), "{step}");
    }

    /// Bead yonk-yd6i4: a record cut inside its value is dropped, not read
    /// as a shorter value; a whole record with an empty value stays.
    #[test]
    fn cut_check_attr_output_gives_whole_records_only() {
        type Pairs = &'static [(&'static str, &'static str)];
        let cases: [(&[u8], Pairs); 4] = [
            (b"a\0merge\0yonk\0b\0merge\0yo", &[("a", "yonk")]),
            (b"a\0merge\0", &[]),
            (b"a\0merge\0\0", &[("a", "")]),
            (b"", &[]),
        ];
        for (out, want) in cases {
            let want: HashMap<String, String> = want
                .iter()
                .map(|(p, v)| (p.to_string(), v.to_string()))
                .collect();
            assert_eq!(parse_check_attrs(out), want, "{out:?}");
        }
    }

    #[test]
    fn kept_repo_drivers_are_repo_attribute_not_setup() {
        // (path, merge attribute, setting reported as repo_attribute)
        let cases: &[(&str, Option<&str>, Option<&str>)] = &[
            ("a.py", Some("mydriver"), Some("merge=mydriver")),
            ("CHANGES.md", Some("union"), Some("merge=union")),
            (
                "web/package-lock.json",
                Some("npm-merge"),
                Some("merge=npm-merge"),
            ),
            // yonk-9m6a: the repo asked for a conflict; setup keeps it.
            ("a.py", Some("unset"), Some("-merge")),
            ("package-lock.json", Some("binary"), Some("merge=binary")),
            // yonk setup overrides git's line merge settings, or yonk has it.
            ("a.py", Some("set"), None),
            ("a.py", Some("text"), None),
            ("a.py", Some("unspecified"), None),
            ("a.py", Some("yonk"), None),
            ("a.py", None, None),
            // Yonk's lines would not route it anyway: unsupported_file.
            ("notes.rst", Some("union"), None),
            ("notes.txt", Some("union"), Some("merge=union")),
        ];
        for (path, attr, want) in cases {
            assert_eq!(
                kept_repo_driver(path, *attr).as_deref(),
                *want,
                "{path} {attr:?}"
            );
        }
        let attrs = parse_check_attrs(b"a.py\0merge\0yonk\0b c.py\0merge\0union\0");
        assert_eq!(attrs.get("a.py").map(String::as_str), Some("yonk"));
        assert_eq!(attrs.get("b c.py").map(String::as_str), Some("union"));
        let why = FileWhy {
            path: String::new(),
            reason: Reason::RepoAttribute,
            detail: Some("merge=mydriver".to_owned()),
            keys: Vec::new(),
        };
        let next = next_step("a.py", &why, false, None, None, false, None);
        assert!(next.contains("`merge=mydriver`"), "{next}");
        assert!(!next.contains("yonk setup"), "{next}");
        // Bead yonk-uczi: a built-in setting from a file read after Yonk's
        // root lines names that file.
        let unset = FileWhy {
            detail: Some("-merge".to_owned()),
            ..why
        };
        let next = next_step(
            "a.py",
            &unset,
            false,
            None,
            Some("vendor/.gitattributes"),
            false,
            None,
        );
        assert!(
            next.contains("`-merge` in `vendor/.gitattributes`"),
            "{next}"
        );
        assert!(!next.contains("yonk setup"), "{next}");
    }

    /// Bead yonk-dwlt: a deeper `!merge` reads as itself; the other values
    /// as the repo's own settings do.
    #[test]
    fn builtin_settings_read_as_written() {
        for (value, want) in [
            ("unspecified", Some("!merge")),
            ("unset", Some("-merge")),
            ("set", Some("merge")),
            ("binary", Some("merge=binary")),
            ("text", Some("merge=text")),
            ("yonk", None),
        ] {
            assert_eq!(builtin_setting(value).as_deref(), want, "{value}");
        }
    }

    /// The probe line tells a path the lines leave alone from one they set
    /// `!merge` for, and the temporary file is gone afterwards.
    #[test]
    fn isolated_attrs_tell_unmentioned_from_unspecified() {
        let dir = std::env::temp_dir().join(format!("yonk-why-iso-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ok = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .status()
            .is_ok_and(|s| s.success());
        assert!(ok, "git init");
        let got = isolated_attrs(
            &dir,
            b"a.py !merge\nb.py -merge\nd.py merge=union\n",
            &["a.py", "b.py", "c.py", "d.py"],
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let get = |p: &str| got.get(p).map(String::as_str);
        assert_eq!(get("a.py"), Some("unspecified"));
        assert_eq!(get("b.py"), Some("unset"));
        assert_eq!(get("c.py"), Some(PROBE));
        assert_eq!(get("d.py"), Some("union"));
        let left = std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(&format!("yonk-why-attrs-{}-", std::process::id()))
            });
        assert!(!left, "the temporary attributes file was left behind");
    }
}

/// Bead yonk-yd6i4: the printed commands are safe to paste, and `git
/// check-attr -z` output reads back, for any path.
#[cfg(all(test, unix))]
mod property {
    use super::*;
    use proptest::{
        prelude::*,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;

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

    /// How often the cases reached each shape, so no test passes vacuously.
    #[derive(Default)]
    struct Counts(RefCell<BTreeMap<String, usize>>);

    impl Counts {
        fn add(&self, key: impl Into<String>) {
            *self.0.borrow_mut().entry(key.into()).or_default() += 1;
        }

        fn floor(&self, key: &str, min: usize) {
            let counts = self.0.borrow();
            let got = counts.get(key).copied().unwrap_or(0);
            assert!(got >= min, "`{key}` {got} times, want {min}: {counts:?}");
        }
    }

    /// In every generated path and in no other text a step is made of, so a
    /// path that escaped its quotes shows.
    const MARKER: &str = "zqj";

    fn path() -> impl Strategy<Value = String> {
        let prefix = prop_oneof![
            6 => Just(""),
            2 => Just("-"),
            1 => Just("--"),
            1 => Just(":"),
        ];
        let piece = prop::sample::select(vec![
            " ", "'", "\"", "$(x)", "`", "\n", "\\", ";", "&", "*", "~", "!", "é", "日", "a", "/b",
        ]);
        let suffix = prop::sample::select(vec![
            "",
            ".py",
            ".ts",
            ".go",
            ".txt",
            ".json",
            "/Cargo.lock",
            "/package-lock.json",
        ]);
        (prefix, prop::collection::vec(piece, 0..8), suffix)
            .prop_map(|(pre, mid, suf)| format!("{pre}{MARKER}{}{suf}", mid.concat()))
    }

    fn text_without_nul() -> impl Strategy<Value = String> {
        any::<String>().prop_map(|s| s.replace('\0', ""))
    }

    /// What `sh` makes of `words`, each ended by a NUL.
    fn sh_words(words: &[String]) -> Vec<u8> {
        let out = Command::new("sh")
            .arg("-c")
            .arg(format!("printf '%s\\0' {}", words.join(" ")))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "{words:?}: {out:?}");
        out.stdout
    }

    #[test]
    fn quoted_paths_survive_a_shell() {
        let counts = Counts::default();
        let paths = prop::collection::vec(
            prop_oneof![
                3 => path().prop_map(|p| (true, p)),
                1 => text_without_nul().prop_map(|p| (false, p)),
            ],
            1..16,
        );
        TestRunner::new(config())
            .run(&paths, |paths| {
                let mut words = Vec::new();
                let mut want = Vec::new();
                for (generated, p) in &paths {
                    let arg = command_path(p);
                    prop_assert!(*arg == **p || *arg == format!("./{p}"), "{arg:?}");
                    prop_assert!(!arg.starts_with(['-', ':']), "{arg:?}");
                    for s in [p.as_str(), &arg] {
                        words.push(shell_quote(s));
                        want.extend_from_slice(s.as_bytes());
                        want.push(0);
                    }
                    if *generated {
                        for (key, hit) in [
                            ("quote", p.contains('\'')),
                            ("newline", p.contains('\n')),
                            ("substitution", p.contains("$(")),
                            ("backtick", p.contains('`')),
                            ("leading dash", p.starts_with('-')),
                            ("non-ascii", !p.is_ascii()),
                        ] {
                            if hit {
                                counts.add(key);
                            }
                        }
                    }
                }
                let got = sh_words(&words);
                prop_assert_eq!(
                    String::from_utf8_lossy(&got),
                    String::from_utf8_lossy(&want)
                );
                Ok(())
            })
            .unwrap();
        for (key, min) in [
            ("quote", 160),
            ("newline", 140),
            ("substitution", 150),
            ("backtick", 140),
            ("leading dash", 230),
            ("non-ascii", 270),
        ] {
            counts.floor(key, min);
        }
    }

    #[test]
    fn next_steps_hold_the_path_only_quoted() {
        const COMMANDS: [&str; 6] = [
            "`git add ",
            "`git rm ",
            "`git checkout -m -- ",
            "`yonk conflicts ",
            "`yonk lock fix ",
            "`yonk show ",
        ];
        let counts = Counts::default();
        let hint = RestackHint {
            branch: "my branch".into(),
            onto: "main".into(),
            parent: "abc1234def5678".into(),
        };
        let details = [
            (None, None),
            (Some(".py"), None),
            (Some("-merge"), None),
            (Some("package_lock:a"), None),
            (Some("o.go::run"), None),
            (Some(why::NESTED_INSERT), None),
            (Some(why::NESTED_INSERT), Some(&hint)),
        ];
        let mut whys = Vec::new();
        for reason in Reason::ALL {
            for (detail, restack) in details {
                let why = FileWhy {
                    path: String::new(),
                    reason,
                    detail: detail.map(str::to_owned),
                    keys: Vec::new(),
                };
                whys.push((why, restack));
            }
        }
        let check = |path: &str, step: &str, entity: Option<&str>| {
            // The rule spelled out again, not taken from `command_path`.
            let want = if path.starts_with(['-', ':']) {
                format!("./{path}")
            } else {
                path.to_owned()
            };
            let q = shell_quote(&want);
            let t = entity.map(|e| shell_quote(&format!("{want}::{e}")));
            for command in COMMANDS {
                let arg = match (command, &t) {
                    ("`yonk show ", Some(t)) => format!("{t} --rev :2`"),
                    _ => format!("{q}`"),
                };
                for (at, _) in step.match_indices(command) {
                    let rest = &step[at + command.len()..];
                    prop_assert!(rest.starts_with(&arg), "{path:?}: {step}");
                    counts.add(command);
                }
            }
            // The entity form first: an unquoted `q` is a prefix of it.
            let mut rest = step.to_owned();
            if let Some(t) = &t {
                rest = rest.replace(t.as_str(), "");
            }
            rest = rest.replace(&q, "");
            prop_assert!(!rest.contains(MARKER), "{path:?}: {step}");
            Ok(())
        };
        TestRunner::new(config())
            .run(&path(), |path| {
                for (why, restack) in &whys {
                    for flags in 0..8 {
                        let (routed, packet) = (flags & 1 != 0, flags & 2 != 0);
                        let decider = (flags & 4 != 0).then_some("sub/.gitattributes");
                        for entity in [None, Some("f"), Some("it's m")] {
                            let step =
                                next_step(&path, why, routed, entity, decider, packet, *restack);
                            check(&path, &step, entity)?;
                        }
                    }
                }
                Ok(())
            })
            .unwrap();
        for (command, min) in COMMANDS
            .into_iter()
            .zip([21_000, 21_000, 8_000, 75_000, 5_000, 5_000])
        {
            counts.floor(command, min);
        }
    }

    #[test]
    fn check_attrs_give_every_path_back() {
        let counts = Counts::default();
        let value = prop::sample::select(vec![
            "yonk",
            "union",
            "unset",
            "unspecified",
            "set",
            "my-driver",
            "",
        ]);
        let input = (
            prop::collection::btree_map(path(), value, 0..6),
            prop::collection::vec(any::<prop::sample::Index>(), 8),
        );
        TestRunner::new(config())
            .run(&input, |(records, cuts)| {
                let mut out = Vec::new();
                let mut ends = Vec::new();
                for (path, value) in &records {
                    out.extend_from_slice(format!("{path}\0merge\0{value}\0").as_bytes());
                    ends.push(out.len());
                    counts.add("record");
                }
                let mut at = vec![0, out.len()];
                at.extend(ends.iter().flat_map(|&end| [end - 1, end]));
                at.extend(cuts.iter().map(|cut| cut.index(out.len() + 1)));
                for cut in at {
                    let want: HashMap<String, String> = records
                        .iter()
                        .zip(&ends)
                        .filter(|(_, &end)| end <= cut)
                        .map(|((p, v), _)| (p.clone(), v.to_string()))
                        .collect();
                    prop_assert_eq!(parse_check_attrs(&out[..cut]), want, "cut at {}", cut);
                    if ends.contains(&(cut + 1)) {
                        counts.add("cut before the last NUL");
                    } else if cut != 0 && !ends.contains(&cut) {
                        counts.add("cut inside a record");
                    }
                }
                Ok(())
            })
            .unwrap();
        counts.floor("record", 300);
        counts.floor("cut before the last NUL", 340);
        counts.floor("cut inside a record", 750);
    }

    #[test]
    fn garbage_never_panics() {
        let counts = Counts::default();
        let bytes = prop::collection::vec(prop_oneof![1 => Just(0u8), 3 => any::<u8>()], 0..64);
        TestRunner::new(config())
            .run(
                &(bytes, any::<String>(), any::<String>()),
                |(bytes, a, b)| {
                    let parsed = parse_check_attrs(&bytes);
                    let nuls = bytes.iter().filter(|&&b| b == 0).count();
                    prop_assert!(parsed.len() <= nuls / 3, "{parsed:?}");
                    if !parsed.is_empty() {
                        counts.add("garbage record");
                    }
                    let lossy = String::from_utf8_lossy(&bytes);
                    for (x, y) in [(&*a, &*b), (&*b, &*lossy), (&*lossy, &*a)] {
                        shell_quote(x);
                        command_path(x);
                        repo_path(x, y);
                        relative(x, y);
                        covers(x, y);
                        for reason in Reason::ALL {
                            let why = FileWhy {
                                path: String::new(),
                                reason,
                                detail: Some(y.to_owned()),
                                keys: Vec::new(),
                            };
                            for on in [false, true] {
                                next_step(x, &why, on, Some(y), on.then_some(y), on, None);
                            }
                        }
                    }
                    Ok(())
                },
            )
            .unwrap();
        counts.floor("garbage record", 100);
    }
}
