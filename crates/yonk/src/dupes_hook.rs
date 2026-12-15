//! `yonk dupes --from-hook`: pre-edit drift warning for Claude Code, Codex
//! and Grok Build.
//!
//! Reads a `PreToolUse` payload on stdin and works out the text of each file
//! the edit writes:
//! - Claude Code: `Write` (`tool_input.content`), `Edit` (`old_string`,
//!   `new_string`, `replace_all`) or `MultiEdit` (`edits`), on
//!   `tool_input.file_path`.
//! - Codex: `tool_name` `apply_patch` with the patch in `tool_input.command`
//!   (https://developers.openai.com/codex/hooks); every file it adds or
//!   updates, applied as Codex applies it (`dupes_patch.rs`). Codex reads the
//!   same `systemMessage` and `hookSpecificOutput.additionalContext` output
//!   as Claude Code.
//! - Grok Build (see [`grok_payload`]): the camelCase envelope (`toolName`,
//!   `toolInput`, `cwd`, `workspaceRoot`; https://docs.grok.com/build/features/hooks)
//!   plus snake_case copies of those keys, so it is told apart by `toolName`.
//!   Grok Build reads Claude Code's `hookSpecificOutput.additionalContext`
//!   from a `PreToolUse` hook and hands it to the model after the call, so
//!   it gets the same output (grok-build's bundled hook guide,
//!   `crates/codegen/xai-grok-pager/docs/user-guide/10-hooks.md`).
//!   Grok Build also runs the hooks in `.claude/settings.json`, so with both
//!   Claude Code's and Grok Build's copy installed, two copies see the same
//!   tool call. The first to run claims it ([`first_to_answer`]) and the
//!   other stays silent, so the agent is warned once per edit.
//!
//! For each file it then
//! fingerprints the functions ([`fingerprint_source`]). Functions that are new,
//! or whose fingerprint differs from the file on disk (same name, other exact
//! hash), are looked up in the drift radar index of this worktree, the other
//! local worktrees and the local branches ([`build_index`]). When one looks
//! like a function that already exists elsewhere, the hook prints Claude
//! Code's hook JSON: the matches in `hookSpecificOutput.additionalContext`,
//! so Claude can reuse the existing helper instead of writing a copy, and a
//! one-line `systemMessage` for the user.
//!
//! Never blocks an edit and makes no permission decision. Silent by design
//! (prints nothing, exits 0) on a non-edit tool, a malformed payload, an
//! unsupported language, a parse failure, a scan error or no matches.
//! `YONK_DUPES_HOOK=off` turns it off. The index is only built when the
//! edit writes at least one function big enough to fingerprint.
//!
//! Matches that are not drift are dropped: the function itself (same path
//! and name, in any origin: another branch editing the same function is the
//! radar's business, not a duplicate) and this worktree's pre-edit copy of
//! the edited file, which the edit replaces; the edited file's other
//! functions are compared in their post-edit form instead.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{json, Value};
use yonk_core::dupes::scan::{build_index, Loc, Origin, Scan, ScanOptions};
use yonk_core::dupes::{fingerprint_source, similarity, DupesOptions, FnPrint};
use yonk_core::{EntityKind, Language};

/// Hook payloads are a few KB (a `Write` holds the whole file); anything past
/// this is not a payload.
const MAX_PAYLOAD: u64 = 16 * 1024 * 1024;
/// Matches reported per new function.
const MAX_MATCHES: usize = 3;
/// New functions reported per edit.
const MAX_FUNCTIONS: usize = 5;
/// Set to `off` (or `0`, `false`, `no`) to disable the hook.
const ENV_SWITCH: &str = "YONK_DUPES_HOOK";
/// Where Grok Build tool calls already answered are marked, under the
/// repository's common git dir.
const SEEN_DIR: &str = "yonk/dupes-hook-seen";
/// How long a mark holds. Grok Build runs a call's `PreToolUse` hooks within
/// their timeouts (30 s here), so a mark this old belongs to no live call
/// and is pruned.
const SEEN_TTL: std::time::Duration = std::time::Duration::from_secs(600);

#[path = "dupes_patch.rs"]
mod patch;

/// Grok Build edit tools and how each maps onto a Claude Code tool (or
/// Codex's `apply_patch`). Confirmed in Grok Build's source
/// (github.com/xai-org/grok-build at 2bdd1d6a,
/// `crates/codegen/xai-grok-tools/src/implementations/`): `search_replace`
/// (`file_path`, `old_string`, `new_string`, `replace_all`; an empty
/// `old_string` creates the file), `write` (`file_path`, `content`), `edit`
/// (the same fields in camelCase: `filePath`, `oldString`, `newString`,
/// `replaceAll`) and `apply_patch` (a Codex patch in `patch`). `hashline_edit`
/// addresses lines by hash, so its result cannot be worked out here and it is
/// left out. Claude Code's names are kept in case Grok sends them. Anything
/// else stays silent. Keep in step with `integrations/grok-build/hooks/dupes.json`.
const GROK_TOOLS: &[(&str, &str)] = &[
    ("search_replace", "Edit"),
    ("write", "Write"),
    ("edit", "Edit"),
    ("apply_patch", "apply_patch"),
    ("Edit", "Edit"),
    ("MultiEdit", "MultiEdit"),
    ("Write", "Write"),
];

pub fn run() -> ExitCode {
    if disabled(std::env::var(ENV_SWITCH).ok().as_deref()) {
        return ExitCode::SUCCESS;
    }
    let mut input = Vec::new();
    if std::io::stdin()
        .take(MAX_PAYLOAD)
        .read_to_end(&mut input)
        .is_ok()
    {
        // Silent by design: a pre-edit hook must never disturb the agent.
        if let Some(out) = from_hook(&input) {
            println!("{out}");
        }
    }
    ExitCode::SUCCESS
}

fn disabled(v: Option<&str>) -> bool {
    v.map(str::trim).is_some_and(|v| {
        ["off", "0", "false", "no"]
            .iter()
            .any(|o| v.eq_ignore_ascii_case(o))
    })
}

/// The hook output for `input`, or `None` when there is nothing to say.
fn from_hook(input: &[u8]) -> Option<Value> {
    let raw: Value = serde_json::from_slice(input).ok()?;
    let payload = match grok_payload(&raw) {
        Some(p) => {
            if p["tool_name"] == "" || !first_to_answer(&raw) {
                return None;
            }
            p
        }
        None => raw,
    };
    let files = edited_files(&payload)?;
    let opts = DupesOptions::default();
    let mut scan: Option<Scan> = None;
    let mut parts: Vec<(String, String, usize)> = Vec::new();
    for e in files {
        if let Some(part) = drift(&e, &opts, &mut scan) {
            parts.push(part);
        }
    }
    combine(parts)
}

/// A Grok Build payload rewritten in Claude Code's shape (`tool_name`,
/// `tool_input`, `cwd`), or `None` when `raw` is not one. Grok Build is told
/// apart by its camelCase `toolName`: it also sends snake_case copies
/// (`tool_name`, `tool_input`) holding its own tool names and fields. A
/// tool not in [`GROK_TOOLS`] maps to an empty name, which is silent.
fn grok_payload(raw: &Value) -> Option<Value> {
    let tool = raw.get("toolName")?.as_str()?;
    let mapped = GROK_TOOLS
        .iter()
        .find(|(t, _)| *t == tool)
        .map(|(_, m)| *m)
        .unwrap_or("");
    let cwd = ["cwd", "workspaceRoot"].iter().find_map(|k| {
        raw.get(*k)
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
    });
    let input = raw.get("toolInput").cloned().unwrap_or(Value::Null);
    let input = match tool {
        // Codex's field name for the patch.
        "apply_patch" => json!({ "command": input.get("patch").cloned().unwrap_or(Value::Null) }),
        // camelCase fields onto Claude Code's `Edit`.
        "edit" => {
            let mut out = serde_json::Map::new();
            for (from, to) in [
                ("filePath", "file_path"),
                ("oldString", "old_string"),
                ("newString", "new_string"),
                ("replaceAll", "replace_all"),
            ] {
                if let Some(v) = input.get(from) {
                    out.insert(to.to_owned(), v.clone());
                }
            }
            Value::Object(out)
        }
        _ => input,
    };
    Some(json!({
        "tool_name": mapped,
        "tool_input": input,
        "cwd": cwd,
    }))
}

/// Whether this run is the first copy of the hook to see the Grok Build
/// tool call in `raw`. Grok Build runs `.claude/settings.json` hooks next to
/// its own `.grok/hooks/*.json` (https://docs.grok.com/build/features/hooks),
/// so with both installed `yonk dupes --from-hook` runs twice for one call,
/// possibly at once. Each run tries to create a mark named after the call
/// (session, `toolUseId`, tool, input, `cwd`) under the common git dir with
/// `create_new`, which only one can win; the loser stays silent. Fails open:
/// no `toolUseId`, no git dir or a mark that cannot be written means answer
/// (at worst the agent is warned twice, as before).
fn first_to_answer(raw: &Value) -> bool {
    let Some(call) = raw
        .get("toolUseId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return true;
    };
    let cwd = ["cwd", "workspaceRoot"].iter().find_map(|k| {
        raw.get(*k)
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
    });
    let start = match cwd {
        Some(c) => PathBuf::from(c),
        None => match std::env::current_dir() {
            Ok(d) => d,
            Err(_) => return true,
        },
    };
    let Some(common) = yonk_core::stats::find_git_common_dir(&start, None, None) else {
        return true;
    };
    let mut key = Vec::new();
    for part in [
        raw.get("sessionId").and_then(Value::as_str).unwrap_or(""),
        call,
        raw.get("toolName").and_then(Value::as_str).unwrap_or(""),
        cwd.unwrap_or(""),
    ] {
        key.extend_from_slice(part.as_bytes());
        key.push(0);
    }
    if let Some(input) = raw.get("toolInput") {
        key.extend_from_slice(input.to_string().as_bytes());
    }
    claim_mark(&common.join(SEEN_DIR), &format!("{:016x}", fnv1a(&key)))
}

/// Create mark `name` in `dir`: `false` when a live one is already there.
/// Prunes marks older than [`SEEN_TTL`] after a win.
fn claim_mark(dir: &Path, name: &str) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return true;
    }
    let mark = dir.join(name);
    let fresh = |p: &Path| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age < SEEN_TTL)
    };
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&mark)
    {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if fresh(&mark) {
                return false;
            }
            // A stale mark: same call id long after; answer and renew it.
            let _ = std::fs::write(&mark, b"");
        }
        Err(_) => return true,
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p != mark && !fresh(&p) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    true
}

/// 64-bit FNV-1a: a hash that is stable across runs and builds, so every
/// copy of the hook names a call's mark the same way.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// One file an edit writes.
struct Edited {
    /// Absolute path after the edit.
    file: PathBuf,
    /// Its text now (`None`: the file does not exist yet).
    current: Option<String>,
    after: String,
    /// The path it had before, when the edit moves it (Codex `Move to:`).
    moved_from: Option<PathBuf>,
}

/// The files the tool call in `payload` (Claude Code's shape) writes, with
/// their text after it. `None` for anything that is not a supported edit.
fn edited_files(payload: &Value) -> Option<Vec<Edited>> {
    let read = |file: &Path| match std::fs::read_to_string(file) {
        Ok(s) => Some(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(None),
        Err(_) => None,
    };
    if payload.get("tool_name").and_then(Value::as_str) == Some("apply_patch") {
        let input = payload.get("tool_input")?;
        let text = input
            .get("command")
            .and_then(Value::as_str)
            .or_else(|| input.as_str())?;
        let base = match payload
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
        {
            Some(c) => PathBuf::from(c),
            None => std::env::current_dir().ok()?,
        };
        let mut out = Vec::new();
        for f in patch::parse(text)? {
            if language(Path::new(&f.path)).is_none() {
                continue;
            }
            let file = base.join(&f.path);
            let source = base.join(f.moved_from.as_deref().unwrap_or(&f.path));
            // One file the hook cannot read or patch is skipped, not the call.
            let Some(current) = read(&source) else {
                continue;
            };
            let after = match &f.op {
                patch::Op::Add(text) => Some(text.clone()),
                patch::Op::Update(hunks) => current.as_deref().and_then(|c| patch::apply(c, hunks)),
            };
            let Some(after) = after else { continue };
            out.push(Edited {
                file,
                current,
                after,
                moved_from: f.moved_from.as_ref().map(|_| source),
            });
        }
        return Some(out);
    }
    let bytes = serde_json::to_vec(payload).ok()?;
    let file = crate::who_hook::hook_file(&bytes)?;
    language(&file)?;
    let current = read(&file)?;
    let after = post_edit(payload, current.as_deref())?;
    Some(vec![Edited {
        file,
        current,
        after,
        moved_from: None,
    }])
}

/// The drift report for one edited file: (context, system message, number
/// of functions reported), or `None` when nothing in it looks like a copy.
/// `scan` is the index, built on first need and reused for the next file.
fn drift(
    e: &Edited,
    opts: &DupesOptions,
    scan: &mut Option<Scan>,
) -> Option<(String, String, usize)> {
    let lang = language(&e.file)?;
    let after_prints = fingerprint_source(lang, &e.after, opts).ok()?;
    let before_prints = match e.current.as_deref() {
        Some(src) if !src.is_empty() => fingerprint_source(lang, src, opts).unwrap_or_default(),
        _ => Vec::new(),
    };
    let fresh = changed(&before_prints, &after_prints);
    if fresh.is_empty() {
        return None;
    }
    let (repo, rel) = crate::who_hook::locate(&e.file).ok()?;
    let old_rel = match &e.moved_from {
        Some(p) => Some(crate::who_hook::locate(p).ok()?.1),
        None => None,
    };
    if !matches!(scan, Some(s) if s.top == repo.top) {
        *scan = Some(
            build_index(&ScanOptions {
                repo: repo.top.clone(),
                dupes: *opts,
                branches: true,
                cache: true,
                exclude: Default::default(),
            })
            .ok()?,
        );
    }
    let scan = scan.as_ref()?;
    let mut found = Vec::new();
    for f in fresh {
        let mut hits = matches(scan, &rel, f, &after_prints, opts.threshold);
        // A moved file's old copy in this worktree is the file itself.
        if let Some(old) = &old_rel {
            hits.retain(|h| !(h.loc.origin == Origin::Here && h.loc.path == *old));
        }
        if !hits.is_empty() {
            found.push((f, hits));
            if found.len() == MAX_FUNCTIONS {
                break;
            }
        }
    }
    let n = found.len();
    let out = render(&rel, &before_prints, &found)?;
    let context = out["hookSpecificOutput"]["additionalContext"]
        .as_str()?
        .to_owned();
    let system = out["systemMessage"].as_str()?.to_owned();
    Some((context, system, n))
}

/// One hook output for the reports of every file an edit writes.
fn combine(parts: Vec<(String, String, usize)>) -> Option<Value> {
    let (context, system) = match parts.as_slice() {
        [] => return None,
        [(c, s, _)] => (c.clone(), s.clone()),
        _ => {
            let n: usize = parts.iter().map(|p| p.2).sum();
            (
                parts
                    .iter()
                    .map(|p| p.0.as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n"),
                format!(
                    "yonk: {n} functions in {} files look like copies of existing ones",
                    parts.len()
                ),
            )
        }
    };
    Some(json!({
        "systemMessage": system,
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "additionalContext": context,
        }
    }))
}

/// The file's text after the edit in `payload`, from its text now
/// (`None`: the file does not exist). `None` for a tool that is not a
/// supported edit, or an edit that does not apply.
fn post_edit(payload: &Value, current: Option<&str>) -> Option<String> {
    let tool = payload.get("tool_name")?.as_str()?;
    let input = payload.get("tool_input")?;
    match tool {
        "Write" => Some(input.get("content")?.as_str()?.to_owned()),
        "Edit" => apply_edit(current.unwrap_or(""), input),
        "MultiEdit" => {
            let mut text = current.unwrap_or("").to_owned();
            for e in input.get("edits")?.as_array()? {
                text = apply_edit(&text, e)?;
            }
            Some(text)
        }
        _ => None,
    }
}

/// One `Edit` (`old_string`, `new_string`, `replace_all`) applied to `text`,
/// as Claude Code applies it. An empty `old_string` creates a new file.
fn apply_edit(text: &str, edit: &Value) -> Option<String> {
    let old = edit.get("old_string")?.as_str()?;
    let new = edit.get("new_string")?.as_str()?;
    let all = edit
        .get("replace_all")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if old.is_empty() {
        return text.is_empty().then(|| new.to_owned());
    }
    if !text.contains(old) {
        return None;
    }
    Some(if all {
        text.replace(old, new)
    } else {
        text.replacen(old, new, 1)
    })
}

/// Functions of `after` that are new, or whose structure changed, compared
/// with `before` (by name and exact hash).
fn changed<'a>(before: &[FnPrint], after: &'a [FnPrint]) -> Vec<&'a FnPrint> {
    let old: HashSet<(&str, u64)> = before
        .iter()
        .map(|f| (f.name.as_str(), f.print.exact))
        .collect();
    after
        .iter()
        .filter(|f| !old.contains(&(f.name.as_str(), f.print.exact)))
        .collect()
}

/// A function that `f` looks like: where it is and how similar.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Hit {
    pub loc: Loc,
    pub similarity: f64,
}

/// Functions in `scan` (and in the edited file after the edit, `siblings`)
/// at least `threshold` similar to `f`, most similar first, at most
/// [`MAX_MATCHES`].
fn matches(scan: &Scan, rel: &str, f: &FnPrint, siblings: &[FnPrint], threshold: f64) -> Vec<Hit> {
    // This worktree's copy of the edited file is the pre-edit version: its
    // post-edit functions are the siblings below.
    let mut hits = similar_in(scan, &f.print, threshold, rel, &f.name, |loc| {
        !(loc.origin == Origin::Here && loc.path == rel)
    });
    for s in siblings {
        if s.name == f.name {
            continue;
        }
        let sim = similarity(&f.print, &s.print);
        if sim >= threshold {
            hits.push(Hit {
                loc: Loc {
                    origin: Origin::Here,
                    branch: String::new(),
                    worktree: None,
                    path: rel.to_owned(),
                    name: s.name.clone(),
                    kind: kind_name(s.kind),
                    start_line: s.lines.0,
                    end_line: s.lines.1,
                },
                similarity: sim,
            });
        }
    }
    hits.sort_by(|a, b| b.similarity.total_cmp(&a.similarity));
    hits.truncate(MAX_MATCHES);
    hits
}

/// Entries of `scan` similar to `print`, without the function itself
/// (`rel` + `name`, in any origin) and entries `keep` rejects.
pub(crate) fn similar_in(
    scan: &Scan,
    print: &yonk_core::dupes::Fingerprint,
    threshold: f64,
    rel: &str,
    name: &str,
    keep: impl Fn(&Loc) -> bool,
) -> Vec<Hit> {
    scan.index
        .similar(print, threshold)
        .into_iter()
        .filter_map(|(i, sim)| scan.index.get(i).map(|e| (&e.loc, sim)))
        .filter(|(loc, _)| !(loc.path == rel && loc.name == name) && keep(loc))
        .map(|(loc, sim)| Hit {
            loc: loc.clone(),
            similarity: sim,
        })
        .collect()
}

pub(crate) fn kind_name(kind: EntityKind) -> &'static str {
    match kind {
        EntityKind::Method => "method",
        _ => "function",
    }
}

/// `100%`, `92%`: rounded down, so a near miss never reads as a clone.
pub(crate) fn percent(sim: f64) -> String {
    let p = (sim.clamp(0.0, 1.0) * 100.0).floor();
    format!("{p:.0}%")
}

/// `formatDate at src/util/date.ts:3-9 (this worktree)`.
pub(crate) fn describe(loc: &Loc) -> String {
    let place = match loc.origin {
        Origin::Here => "(this worktree)".to_owned(),
        Origin::Worktree => match &loc.worktree {
            Some(w) => format!("on branch {} (worktree {w})", loc.branch),
            None => format!("on branch {} (another worktree)", loc.branch),
        },
        Origin::Branch => format!("on branch {}", loc.branch),
    };
    format!(
        "{} at {}:{}-{} {place}",
        loc.name, loc.path, loc.start_line, loc.end_line
    )
}

/// `is 100% structurally similar to A at ..., and 92% to B at ...`.
fn similar_to(hits: &[Hit]) -> String {
    let mut out = String::from("is ");
    for (i, h) in hits.iter().enumerate() {
        if i > 0 {
            out.push_str(if i + 1 == hits.len() { ", and " } else { ", " });
            out.push_str(&format!("{} to ", percent(h.similarity)));
        } else {
            out.push_str(&format!(
                "{} structurally similar to ",
                percent(h.similarity)
            ));
        }
        out.push_str(&describe(&h.loc));
    }
    out
}

/// The `PreToolUse` hook output for `found`, or `None` when it is empty.
fn render(rel: &str, before: &[FnPrint], found: &[(&FnPrint, Vec<Hit>)]) -> Option<Value> {
    let existed: HashSet<&str> = before.iter().map(|f| f.name.as_str()).collect();
    let verb = |f: &FnPrint| {
        if existed.contains(f.name.as_str()) {
            "changing"
        } else {
            "adding"
        }
    };
    let (context, system) = match found {
        [] => return None,
        [(f, hits)] => (
            format!(
                "yonk drift radar: the {} you are {}, {} ({rel}), {}. Reuse or import it \
                 instead of writing a copy, unless the duplication is intended.",
                kind_name(f.kind),
                verb(f),
                f.name,
                similar_to(hits),
            ),
            format!(
                "yonk: {} looks like a copy of {} ({})",
                f.name, hits[0].loc.name, hits[0].loc.path
            ),
        ),
        _ => {
            let mut c = format!(
                "yonk drift radar: {} functions you are writing in {rel} look like existing ones:\n",
                found.len()
            );
            for (f, hits) in found {
                c.push_str(&format!(
                    "- {} ({}, {}) {}\n",
                    f.name,
                    kind_name(f.kind),
                    verb(f),
                    similar_to(hits)
                ));
            }
            c.push_str(
                "Reuse or import them instead of writing copies, unless the duplication is intended.",
            );
            (
                c,
                format!(
                    "yonk: {} functions in {rel} look like copies of existing ones",
                    found.len()
                ),
            )
        }
    };
    Some(json!({
        "systemMessage": system,
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "additionalContext": context,
        }
    }))
}

/// Whether `path` names a file drift radar can fingerprint.
pub(crate) fn language(path: &Path) -> Option<Language> {
    Language::from_path(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELPER: &str = "export function formatDate(d: Date): string {\n  const y = d.getFullYear();\n  const m = String(d.getMonth() + 1).padStart(2, \"0\");\n  const day = String(d.getDate()).padStart(2, \"0\");\n  return `${y}-${m}-${day}`;\n}\n";
    const COPY: &str = "export function fmtDay(x: Date): string {\n  const year = x.getFullYear();\n  const month = String(x.getMonth() + 1).padStart(2, \"0\");\n  const dd = String(x.getDate()).padStart(2, \"0\");\n  return `${year}-${month}-${dd}`;\n}\n";

    fn prints(src: &str) -> Vec<FnPrint> {
        let opts = DupesOptions {
            min_tokens: 10,
            ..DupesOptions::default()
        };
        fingerprint_source(Language::TypeScript, src, &opts).unwrap()
    }

    #[test]
    fn env_switch_turns_the_hook_off() {
        for (v, want) in [
            (None, false),
            (Some("off"), true),
            (Some("OFF"), true),
            (Some(" 0 "), true),
            (Some("false"), true),
            (Some("on"), false),
            (Some(""), false),
        ] {
            assert_eq!(disabled(v), want, "{v:?}");
        }
    }

    #[test]
    fn post_edit_applies_write_edit_and_multiedit() {
        let cases: Vec<(Value, Option<&str>, Option<&str>)> = vec![
            (
                json!({"tool_name":"Write","tool_input":{"file_path":"a.ts","content":"x"}}),
                Some("old"),
                Some("x"),
            ),
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"a","new_string":"b"}}),
                Some("a a"),
                Some("b a"),
            ),
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"a","new_string":"b","replace_all":true}}),
                Some("a a"),
                Some("b b"),
            ),
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"zz","new_string":"b"}}),
                Some("a a"),
                None,
            ),
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"","new_string":"new"}}),
                None,
                Some("new"),
            ),
            (
                json!({"tool_name":"MultiEdit","tool_input":{"edits":[
                    {"old_string":"a","new_string":"b"},
                    {"old_string":"b","new_string":"c","replace_all":true}
                ]}}),
                Some("a b"),
                Some("c c"),
            ),
            (
                json!({"tool_name":"MultiEdit","tool_input":{"edits":[{"old_string":"q","new_string":"b"}]}}),
                Some("a"),
                None,
            ),
            (
                json!({"tool_name":"Read","tool_input":{"file_path":"a.ts"}}),
                Some("a"),
                None,
            ),
            (json!({"tool_name":"Write","tool_input":{}}), None, None),
            (json!([1]), None, None),
        ];
        for (payload, current, want) in cases {
            assert_eq!(post_edit(&payload, current).as_deref(), want, "{payload}");
        }
    }

    #[test]
    fn changed_keeps_new_and_restructured_functions() {
        let before = prints(HELPER);
        // Unchanged file: nothing new.
        assert!(changed(&before, &prints(HELPER)).is_empty());
        // A renamed copy is new.
        let both = format!("{HELPER}\n{COPY}");
        let after = prints(&both);
        let names: Vec<&str> = changed(&before, &after)
            .iter()
            .map(|f| f.name.as_str())
            .collect();
        assert_eq!(names, ["fmtDay"]);
        // A comment or whitespace change keeps the exact hash.
        let commented = HELPER.replace("const y", "// year\n  const y");
        assert!(changed(&before, &prints(&commented)).is_empty());
    }

    #[test]
    fn render_names_each_match_and_never_decides_permission() {
        let after = prints(COPY);
        let hit = |origin, branch: &str, worktree: Option<&str>, sim| Hit {
            loc: Loc {
                origin,
                branch: branch.into(),
                worktree: worktree.map(str::to_owned),
                path: "src/util/date.ts".into(),
                name: "formatDate".into(),
                kind: "function",
                start_line: 3,
                end_line: 9,
            },
            similarity: sim,
        };
        assert_eq!(render("src/a.ts", &[], &[]), None);
        let found = vec![(
            &after[0],
            vec![
                hit(Origin::Here, "main", Some("/r"), 1.0),
                hit(Origin::Worktree, "agent/x", Some("/w/x"), 0.929),
                hit(Origin::Branch, "agent/y", None, 0.85),
            ],
        )];
        let out = render("src/a.ts", &[], &found).unwrap();
        assert_eq!(out["hookSpecificOutput"]["hookEventName"], "PreToolUse");
        assert!(out["hookSpecificOutput"]
            .get("permissionDecision")
            .is_none());
        let ctx = out["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap();
        assert_eq!(
            ctx,
            "yonk drift radar: the function you are adding, fmtDay (src/a.ts), is 100% \
             structurally similar to formatDate at src/util/date.ts:3-9 (this worktree), \
             92% to formatDate at src/util/date.ts:3-9 on branch agent/x (worktree /w/x), \
             and 85% to formatDate at src/util/date.ts:3-9 on branch agent/y. Reuse or import \
             it instead of writing a copy, unless the duplication is intended."
        );
        assert_eq!(
            out["systemMessage"],
            "yonk: fmtDay looks like a copy of formatDate (src/util/date.ts)"
        );

        // Two functions: one line each.
        let two = vec![found[0].clone(), found[0].clone()];
        let out = render("src/a.ts", &prints(COPY), &two).unwrap();
        let ctx = out["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap();
        assert!(ctx.starts_with("yonk drift radar: 2 functions"), "{ctx}");
        assert!(
            ctx.contains("- fmtDay (function, changing) is 100%"),
            "{ctx}"
        );
    }

    #[test]
    fn call_marks_are_named_by_a_stable_hash() {
        // Published FNV-1a 64 vectors: two yonk builds name a mark alike.
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn percent_rounds_down() {
        assert_eq!(percent(1.0), "100%");
        assert_eq!(percent(0.999), "99%");
        assert_eq!(percent(0.8), "80%");
    }
}
