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
/// as Claude Code applies it
/// (https://code.claude.com/docs/en/tools-reference#edit-tool-behavior):
/// - `old_string` must match exactly as written, and exactly once unless
///   `replace_all` is true. An edit that matches several places fails, so it
///   writes nothing to warn about.
/// - An edit whose `new_string` equals its `old_string` fails.
/// - An empty `old_string` creates a new file.
/// - In a file with a CRLF, line endings do not count: the file and both
///   strings are matched with CRLF read as LF, so an LF `old_string`, which is
///   what an agent writes, applies. Seen in Claude Code 2.1.358 (undocumented),
///   which also counts matches that way. Grok Build's `search_replace` does the
///   same (`grok_build/search_replace/mod.rs` at 2bdd1d6a).
///
/// The result of an edit to such a file is all CRLF, as Grok Build writes it.
/// Claude Code keeps the LF lines of a file that mixes the two, and Grok
/// Build's `edit` matches exactly, so it may fail where this applies. Neither
/// matters here: the hook compares only structure, and a warning about an edit
/// that then fails is harmless.
fn apply_edit(text: &str, edit: &Value) -> Option<String> {
    let old = edit.get("old_string")?.as_str()?;
    let new = edit.get("new_string")?.as_str()?;
    let all = edit
        .get("replace_all")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if old == new {
        return None;
    }
    if old.is_empty() {
        return text.is_empty().then(|| new.to_owned());
    }
    if !text.contains("\r\n") {
        return replace_exact(text, old, new, all);
    }
    let fold = |s: &str| s.replace("\r\n", "\n");
    let (old, new) = (fold(old), fold(new));
    if old == new {
        return None;
    }
    let edited = replace_exact(&fold(text), &old, &new, all)?;
    // Fold again: the edit may have put an LF after a lone CR.
    Some(fold(&edited).replace('\n', "\r\n"))
}

/// `text` with `old` replaced by `new`: every match if `all`, else the only
/// one. `None` if there is no match, or several without `all`.
fn replace_exact(text: &str, old: &str, new: &str, all: bool) -> Option<String> {
    let mut found = text.matches(old);
    found.next()?;
    if !all && found.next().is_some() {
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
                Some("a c"),
                Some("b c"),
            ),
            // Several matches without `replace_all`: the edit fails.
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"a","new_string":"b"}}),
                Some("a a"),
                None,
            ),
            (
                json!({"tool_name":"MultiEdit","tool_input":{"edits":[
                    {"old_string":"c","new_string":"a"},
                    {"old_string":"a","new_string":"b"}
                ]}}),
                Some("a c"),
                None,
            ),
            // Matches do not overlap: `aa` is in `aaa` once.
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"aa","new_string":"b"}}),
                Some("aaa"),
                Some("ba"),
            ),
            // An edit that changes nothing fails.
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"a","new_string":"a"}}),
                Some("a"),
                None,
            ),
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"","new_string":""}}),
                None,
                None,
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
            // An LF edit applies to a CRLF file, which stays CRLF.
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"a\nb","new_string":"x\ny\nz"}}),
                Some("a\r\nb\r\nc\r\n"),
                Some("x\r\ny\r\nz\r\nc\r\n"),
            ),
            // So does a CRLF edit, but not to an LF file.
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"a\r\nb","new_string":"x\r\ny"}}),
                Some("a\r\nb\r\nc\r\n"),
                Some("x\r\ny\r\nc\r\n"),
            ),
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"a\r\nb","new_string":"x"}}),
                Some("a\nb\n"),
                None,
            ),
            // Mixed line endings: matches are counted with CRLF read as LF.
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"a\nb","new_string":"x"}}),
                Some("a\r\nb\na\nb\n"),
                None,
            ),
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"a\nb","new_string":"x","replace_all":true}}),
                Some("a\r\nb\na\nb\n"),
                Some("x\r\nx\r\n"),
            ),
            // Only the line ending differs: nothing changes.
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"a\n","new_string":"a\r\n"}}),
                Some("a\r\nb\r\n"),
                None,
            ),
            // An LF put after a lone CR makes one line ending, not two CRs.
            (
                json!({"tool_name":"Edit","tool_input":{"old_string":"b","new_string":"\nb"}}),
                Some("a\rb\r\n"),
                Some("a\r\nb\r\n"),
            ),
            // The second edit targets what the first one wrote.
            (
                json!({"tool_name":"MultiEdit","tool_input":{"edits":[
                    {"old_string":"a\nb","new_string":"x\ny"},
                    {"old_string":"x\ny\nc","new_string":"z\nc"}
                ]}}),
                Some("a\r\nb\r\nc\r\n"),
                Some("z\r\nc\r\n"),
            ),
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

#[cfg(test)]
mod properties {
    //! Check the text the hook works out against a model of the edit tools.
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;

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

    fn count(hits: &Cell<u32>, hit: bool) {
        hits.set(hits.get() + u32::from(hit));
    }

    /// The generator must reach each named situation in one of `share` cases.
    fn assert_reached(share: u32, hits: &[(&str, &Cell<u32>)]) {
        for (what, n) in hits {
            let want = config().cases / share;
            assert!(n.get() >= want, "{what}: only {} of {want}", n.get());
        }
    }

    // ---- Edits and their model ------------------------------------------

    /// A field that should hold a string.
    #[derive(Debug, Clone)]
    enum Field {
        Text(String),
        Missing,
        Wrong(Value),
    }

    impl Field {
        fn text(&self) -> Option<&str> {
            match self {
                Field::Text(t) => Some(t),
                _ => None,
            }
        }

        fn put(&self, out: &mut Value, key: &str) {
            match self {
                Field::Text(t) => out[key] = json!(t),
                Field::Missing => {}
                Field::Wrong(v) => out[key] = v.clone(),
            }
        }
    }

    #[derive(Debug, Clone)]
    enum All {
        Absent,
        Is(bool),
        Wrong(Value),
    }

    #[derive(Debug, Clone)]
    struct EditSpec {
        old: Field,
        new: Field,
        all: All,
    }

    impl EditSpec {
        /// The edit's fields under Claude Code's names, or in Grok Build's
        /// camelCase.
        fn put(&self, out: &mut Value, camel: bool) {
            let [old, new, all] = if camel {
                ["oldString", "newString", "replaceAll"]
            } else {
                ["old_string", "new_string", "replace_all"]
            };
            self.old.put(out, old);
            self.new.put(out, new);
            match &self.all {
                All::Absent => {}
                All::Is(b) => out[all] = json!(b),
                All::Wrong(v) => out[all] = v.clone(),
            }
        }

        fn json(&self) -> Value {
            let mut out = json!({});
            self.put(&mut out, false);
            out
        }
    }

    #[derive(Debug, Clone)]
    enum Call {
        Write(Field),
        Edit(EditSpec),
        Multi(Vec<EditSpec>),
        /// `MultiEdit` whose `edits` is missing or not a list.
        BadMulti(Field),
        /// A Codex patch.
        Patch(Field),
    }

    #[derive(Debug, Clone)]
    struct Case {
        /// The tool under Grok Build's name.
        tool: &'static str,
        current: Option<String>,
        call: Call,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Fail {
        BadField,
        NoChange,
        Missing,
        Repeated,
        /// An empty `old_string` on a file with text.
        NotEmpty,
    }

    /// Where `old` occurs in `text`, left to right and without overlaps.
    fn find(text: &str, old: &str) -> Vec<usize> {
        let (mut at, mut out) = (0, Vec::new());
        while let Some(c) = text[at..].chars().next() {
            if text[at..].starts_with(old) {
                out.push(at);
                at += old.len();
            } else {
                at += c.len_utf8();
            }
        }
        out
    }

    /// `text` with each CRLF as LF.
    fn lf(text: &str) -> String {
        text.split("\r\n").collect::<Vec<_>>().join("\n")
    }

    /// `text` and `old` as the edit tools compare them: in a text with a
    /// CRLF, line endings do not count.
    fn compared(text: &str, old: &str) -> (String, String) {
        if text.contains("\r\n") {
            (lf(text), lf(old))
        } else {
            (text.to_owned(), old.to_owned())
        }
    }

    /// How often an edit tool finds `old` in `text`.
    fn occurrences(text: &str, old: &str) -> usize {
        let (text, old) = compared(text, old);
        find(&text, &old).len()
    }

    fn model_edit(text: &str, edit: &EditSpec) -> Result<String, Fail> {
        let (Some(old), Some(new)) = (edit.old.text(), edit.new.text()) else {
            return Err(Fail::BadField);
        };
        if old == new {
            return Err(Fail::NoChange);
        }
        if old.is_empty() {
            return if text.is_empty() {
                Ok(new.to_owned())
            } else {
                Err(Fail::NotEmpty)
            };
        }
        let crlf = text.contains("\r\n");
        let new = if crlf { lf(new) } else { new.to_owned() };
        let (text, old) = compared(text, old);
        if old == new {
            return Err(Fail::NoChange);
        }
        let found = find(&text, &old);
        match found.len() {
            0 => return Err(Fail::Missing),
            1 => {}
            _ if matches!(edit.all, All::Is(true)) => {}
            _ => return Err(Fail::Repeated),
        }
        let (mut out, mut from) = (String::new(), 0);
        for at in found {
            out.push_str(&text[from..at]);
            out.push_str(&new);
            from = at + old.len();
        }
        out.push_str(&text[from..]);
        if crlf {
            out = lf(&out).split('\n').collect::<Vec<_>>().join("\r\n");
        }
        Ok(out)
    }

    /// One edit of a call: the text it meets, and what it does to it.
    struct Step<'a> {
        before: String,
        edit: &'a EditSpec,
        after: Result<String, Fail>,
    }

    /// The edits of `case` up to the first that fails, and the final text.
    fn model(case: &Case) -> (Vec<Step<'_>>, Option<String>) {
        let mut text = case.current.clone().unwrap_or_default();
        let edits = match &case.call {
            Call::Write(content) => return (Vec::new(), content.text().map(str::to_owned)),
            Call::BadMulti(_) | Call::Patch(_) => return (Vec::new(), None),
            Call::Edit(e) => std::slice::from_ref(e),
            Call::Multi(edits) => edits,
        };
        let mut steps = Vec::new();
        for edit in edits {
            let after = model_edit(&text, edit);
            steps.push(Step {
                before: text.clone(),
                edit,
                after: after.clone(),
            });
            match after {
                Ok(t) => text = t,
                Err(_) => return (steps, None),
            }
        }
        (steps, Some(text))
    }

    // ---- Generator ------------------------------------------------------

    const PIECES: &[&str] = &["a", "aa", "ab", "b", " ", "\n", "\r\n", "é"];

    fn text(max: usize) -> impl Strategy<Value = String> {
        prop::collection::vec(select(PIECES), 0..=max).prop_map(|p| p.concat())
    }

    fn wrong_text() -> impl Strategy<Value = Field> {
        prop_oneof![
            1 => Just(Field::Missing),
            2 => select(vec![json!(null), json!(3), json!(["a"]), json!({"a": "b"}), json!(true)])
                .prop_map(Field::Wrong),
        ]
    }

    /// How to pick an `old_string` once the text it meets is known.
    #[derive(Debug, Clone)]
    enum Pick {
        /// The shortest run from here that occurs once.
        Unique(Index),
        /// A run of up to four characters that is so, if there is one.
        Run(Index, fn(&str, &str) -> bool),
        /// A run of up to four characters with a CRLF, written with LF.
        Lf(Index),
        Fixed(&'static str),
    }

    fn repeats(text: &str, old: &str) -> bool {
        occurrences(text, old) > 1
    }

    /// Whether some occurrence of `old` starts inside another one.
    fn overlaps(text: &str, old: &str) -> bool {
        let (text, old) = compared(text, old);
        let starts = text.char_indices();
        let all = starts.filter(|(at, _)| text[*at..].starts_with(&old));
        all.count() > find(&text, &old).len()
    }

    impl Pick {
        fn resolve(&self, text: &str) -> String {
            let chars: Vec<char> = text.chars().collect();
            if chars.is_empty() && !matches!(self, Pick::Fixed(_)) {
                return String::new();
            }
            let run = |from: usize, len: usize| chars[from..].iter().take(len).collect::<String>();
            let (at, fits) = match self {
                Pick::Unique(at) => (at, None),
                Pick::Run(at, fits) => (at, Some(fits)),
                Pick::Lf(at) => {
                    let crlf = Pick::Run(*at, |_, old| old.contains("\r\n"));
                    return lf(&crlf.resolve(text));
                }
                Pick::Fixed(old) => return (*old).to_owned(),
            };
            if let Some(fits) = fits {
                let runs: Vec<String> = (0..chars.len())
                    .flat_map(|from| (1..=4.min(chars.len() - from)).map(move |len| (from, len)))
                    .map(|(from, len)| run(from, len))
                    .filter(|old| fits(text, old))
                    .collect();
                if !runs.is_empty() {
                    return at.get(&runs).clone();
                }
            }
            let from = at.index(chars.len());
            (1..=chars.len() - from)
                .map(|len| run(from, len))
                .find(|old| occurrences(text, old) == 1)
                .unwrap_or_else(|| text.to_owned())
        }
    }

    #[derive(Debug, Clone)]
    struct RawEdit {
        old: Pick,
        new: String,
        all: All,
        /// `new_string` repeats `old_string`.
        same: bool,
        bad_old: Option<Field>,
        bad_new: Option<Field>,
    }

    fn raw_edit() -> impl Strategy<Value = RawEdit> {
        let old = prop_oneof![
            4 => any::<Index>().prop_map(Pick::Unique),
            4 => any::<Index>().prop_map(|at| Pick::Run(at, repeats)),
            2 => any::<Index>().prop_map(|at| Pick::Run(at, overlaps)),
            2 => any::<Index>().prop_map(|at| Pick::Run(at, |_, old| old.contains("\r\n"))),
            4 => any::<Index>().prop_map(Pick::Lf),
            1 => select(PIECES).prop_map(Pick::Fixed),
            2 => Just(Pick::Fixed("")),
            2 => Just(Pick::Fixed("zz")),
        ];
        let all = prop_oneof![
            5 => Just(All::Absent),
            4 => Just(All::Is(true)),
            1 => Just(All::Is(false)),
            2 => select(vec![json!("true"), json!(1), json!(null), json!([true])])
                .prop_map(All::Wrong),
        ];
        let bad = || prop::option::weighted(0.06, wrong_text());
        let same = prop::bool::weighted(0.07);
        (old, text(3), all, same, bad(), bad()).prop_map(
            |(old, new, all, same, bad_old, bad_new)| RawEdit {
                old,
                new,
                all,
                same,
                bad_old,
                bad_new,
            },
        )
    }

    /// An edit that mostly applies, so that a `MultiEdit` gets past its first.
    fn good_edit() -> impl Strategy<Value = RawEdit> {
        let at = any::<Index>;
        let how = prop_oneof![
            2 => at().prop_map(|at| (Pick::Unique(at), All::Absent)),
            1 => at().prop_map(|at| (Pick::Run(at, repeats), All::Is(true))),
        ];
        (how, text(3)).prop_map(|((old, all), new)| RawEdit {
            old,
            new,
            all,
            same: false,
            bad_old: None,
            bad_new: None,
        })
    }

    /// `raw` against the text each edit meets, so later edits of a
    /// `MultiEdit` can target what earlier ones wrote.
    fn resolve(current: &str, raw: &[RawEdit]) -> Vec<EditSpec> {
        let mut text = current.to_owned();
        raw.iter()
            .map(|r| {
                let old = r.old.resolve(&text);
                let new = if r.same { &old } else { &r.new }.clone();
                let edit = EditSpec {
                    old: r.bad_old.clone().unwrap_or(Field::Text(old)),
                    new: r.bad_new.clone().unwrap_or(Field::Text(new)),
                    all: r.all.clone(),
                };
                if let Ok(t) = model_edit(&text, &edit) {
                    text = t;
                }
                edit
            })
            .collect()
    }

    /// Calls of `tools` (Grok Build's names).
    fn case(tools: Vec<&'static str>) -> impl Strategy<Value = Case> {
        let field = || prop_oneof![5 => text(8).prop_map(Field::Text), 1 => wrong_text()];
        (
            select(tools),
            prop::option::weighted(0.85, text(12)),
            field(),
            prop::collection::vec(prop_oneof![5 => good_edit(), 1 => raw_edit()], 4),
            0usize..=4,
            prop::option::weighted(0.32, wrong_text()),
        )
            .prop_map(|(tool, current, content, raw, n, bad_edits)| {
                let edits = |n: usize| resolve(current.as_deref().unwrap_or(""), &raw[..n]);
                let call = match tool {
                    "write" | "Write" => Call::Write(content),
                    "apply_patch" => Call::Patch(match content {
                        Field::Text(t) => Field::Text(add_patch(&t)),
                        bad => bad,
                    }),
                    "MultiEdit" => match bad_edits {
                        // A list is what `edits` should be.
                        Some(Field::Wrong(Value::Array(_))) | None => Call::Multi(edits(n)),
                        Some(bad) => Call::BadMulti(bad),
                    },
                    _ => Call::Edit(edits(1).remove(0)),
                };
                Case {
                    tool,
                    current,
                    call,
                }
            })
    }

    fn add_patch(text: &str) -> String {
        let mut out = String::from("*** Begin Patch\n*** Add File: a.ts\n");
        for line in text.lines() {
            out.push_str(&format!("+{line}\n"));
        }
        out + "*** End Patch"
    }

    // ---- Envelopes ------------------------------------------------------

    /// `tool_input` of `case`, with the field names of Grok Build's tool
    /// `case.tool` or of Claude Code.
    fn input(case: &Case, path: &str, grok: bool) -> Value {
        let camel = grok && case.tool == "edit";
        let mut out = json!({ (if camel { "filePath" } else { "file_path" }): path });
        match &case.call {
            Call::Write(content) => content.put(&mut out, "content"),
            Call::Edit(edit) => edit.put(&mut out, camel),
            Call::Multi(edits) => {
                out["edits"] = edits.iter().map(EditSpec::json).collect();
            }
            Call::BadMulti(edits) => edits.put(&mut out, "edits"),
            Call::Patch(patch) => {
                out = json!({});
                patch.put(&mut out, if grok { "patch" } else { "command" });
            }
        }
        out
    }

    fn claude(case: &Case, path: &str, cwd: &str) -> Value {
        let tool = match &case.call {
            Call::Write(_) => "Write",
            Call::Edit(_) => "Edit",
            Call::Multi(_) | Call::BadMulti(_) => "MultiEdit",
            Call::Patch(_) => "apply_patch",
        };
        json!({
            "hook_event_name": "PreToolUse",
            "tool_name": tool,
            "tool_input": input(case, path, false),
            "cwd": cwd,
        })
    }

    /// The same call from Grok Build, with the snake_case copies it sends.
    /// `cwd`: `None` leaves the directory to `workspaceRoot`.
    fn grok(case: &Case, path: &str, root: &str, cwd: Option<&str>) -> Value {
        let input = input(case, path, true);
        let mut out = json!({
            "hookEventName": "PreToolUse",
            "toolName": case.tool,
            "toolInput": input,
            "tool_name": case.tool,
            "tool_input": input,
            "workspaceRoot": root,
        });
        if let Some(cwd) = cwd {
            out["cwd"] = json!(cwd);
        }
        out
    }

    fn put_file(dir: &Path, current: Option<&str>) {
        let file = dir.join("a.ts");
        match current {
            Some(text) => std::fs::write(file, text).unwrap(),
            None => {
                if let Err(e) = std::fs::remove_file(file) {
                    assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
                }
            }
        }
    }

    // ---- Properties -----------------------------------------------------

    #[test]
    fn edits_match_the_model() {
        let hits: [Cell<u32>; 15] = Default::default();
        let [applied, repeated, missing, creates, many, overlap, crlf, lf_on_crlf, bad, bad_all, multi, write, no_change, not_empty, bad_multi] =
            &hits;
        // Repeated names weigh the tools.
        let tools = vec![
            "Edit",
            "Edit",
            "Edit",
            "MultiEdit",
            "MultiEdit",
            "MultiEdit",
            "MultiEdit",
            "Write",
            "Write",
        ];
        // Single edits of the same file, next to the call's own.
        let singles = prop::collection::vec(raw_edit(), 4);
        TestRunner::new(config())
            .run(&(case(tools), singles), |(case, singles)| {
                let (mut steps, want) = model(&case);
                let in_call = steps.len();
                let text = case.current.as_deref().unwrap_or("");
                let singles: Vec<EditSpec> = singles
                    .iter()
                    .flat_map(|raw| resolve(text, std::slice::from_ref(raw)))
                    .collect();
                steps.extend(singles.iter().map(|edit| Step {
                    before: text.to_owned(),
                    edit,
                    after: model_edit(text, edit),
                }));
                for s in &steps {
                    prop_assert_eq!(
                        apply_edit(&s.before, &s.edit.json()),
                        s.after.clone().ok(),
                        "{:?} on {:?}",
                        s.edit,
                        s.before
                    );
                }
                let payload = claude(&case, "a.ts", "");
                prop_assert_eq!(post_edit(&payload, case.current.as_deref()), want.clone());

                let any = |f: &dyn Fn(&Step) -> bool| steps.iter().any(f);
                let failed = |why: Fail| any(&|s| s.after == Err(why));
                // Applied by replacing text, with these matches of `old`.
                let replaced = |f: &dyn Fn(&str, &str, usize) -> bool| {
                    any(&|s| {
                        let old = s.edit.old.text().unwrap_or("");
                        s.after.is_ok()
                            && !old.is_empty()
                            && f(&s.before, old, occurrences(&s.before, old))
                    })
                };
                count(applied, replaced(&|_, _, _| true));
                count(many, replaced(&|_, _, n| n > 1));
                count(crlf, replaced(&|_, old, _| old.contains("\r\n")));
                count(
                    lf_on_crlf,
                    replaced(&|text, old, _| old.contains('\n') && !text.contains(old)),
                );
                count(repeated, failed(Fail::Repeated));
                count(missing, failed(Fail::Missing));
                count(bad, failed(Fail::BadField));
                count(no_change, failed(Fail::NoChange));
                count(not_empty, failed(Fail::NotEmpty));
                count(
                    creates,
                    any(&|s| s.after.is_ok() && s.edit.old.text() == Some("")),
                );
                count(overlap, replaced(&|text, old, _| overlaps(text, old)));
                count(bad_all, any(&|s| matches!(s.edit.all, All::Wrong(_))));
                count(multi, want.is_some() && in_call > 1);
                count(write, matches!(case.call, Call::Write(Field::Text(_))));
                count(bad_multi, matches!(case.call, Call::BadMulti(_)));
                Ok(())
            })
            .unwrap();
        assert_reached(
            8,
            &[
                ("applied", applied),
                ("not unique", repeated),
                ("wrong-typed replace_all", bad_all),
            ],
        );
        assert_reached(
            16,
            &[
                ("missing", missing),
                ("creates a file", creates),
                ("replace_all with several matches", many),
                ("overlapping old_string", overlap),
                ("CRLF in a match", crlf),
                ("LF old_string on CRLF text", lf_on_crlf),
                ("missing or wrong-typed string", bad),
                ("MultiEdit applying several edits", multi),
                ("Write", write),
                ("old_string equals new_string", no_change),
                ("empty old_string on a file with text", not_empty),
                ("missing or wrong-typed edits", bad_multi),
            ],
        );
    }

    type EditedTuple = (PathBuf, Option<String>, String, Option<PathBuf>);

    fn tuples(files: Option<Vec<Edited>>) -> Option<Vec<EditedTuple>> {
        let tuple = |e: Edited| (e.file, e.current, e.after, e.moved_from);
        files.map(|files| files.into_iter().map(tuple).collect())
    }

    #[test]
    fn grok_payload_edits_the_same_files() {
        let tmp = TempDir::new("dupes-hook-grok");
        let root = tmp.path().to_str().unwrap();
        let tools: Vec<&'static str> = GROK_TOOLS.iter().map(|(t, _)| *t).collect();
        // `MultiEdit` fails more often than the others, so it comes twice.
        let weighted = [&tools[..], &["MultiEdit"]].concat();
        let by_tool: Vec<Cell<u32>> = tools.iter().map(|_| Cell::new(0)).collect();
        let (some, none) = (Cell::new(0), Cell::new(0));
        let call = (case(weighted), any::<bool>(), 0usize..3);
        // Two calls a case, so that each tool has its share.
        let strategy = prop::collection::vec(call, 2);
        TestRunner::new(config())
            .run(&strategy, |calls| {
                for (case, absolute, cwd) in calls {
                    put_file(tmp.path(), case.current.as_deref());
                    let file = tmp.path().join("a.ts");
                    let path = if absolute {
                        file.to_str().unwrap()
                    } else {
                        "a.ts"
                    };
                    let cwd = [Some(root), None, Some("")][cwd];
                    let grok = grok_payload(&grok(&case, path, root, cwd));
                    prop_assert!(grok.is_some());
                    let got = tuples(edited_files(&grok.unwrap()));
                    let want = tuples(edited_files(&claude(&case, path, root)));
                    prop_assert_eq!(&got, &want);
                    // Both could be wrong alike, so check them with the model too.
                    if !matches!(case.call, Call::Patch(_)) {
                        let model = model(&case).1;
                        let model =
                            model.map(|after| vec![(file, case.current.clone(), after, None)]);
                        prop_assert_eq!(&got, &model);
                    }
                    let tool = tools.iter().position(|t| *t == case.tool).unwrap();
                    count(&by_tool[tool], got.is_some());
                    count(&some, got.is_some());
                    count(&none, got.is_none());
                }
                Ok(())
            })
            .unwrap();
        assert_reached(8, &[("edited files", &some), ("no edit", &none)]);
        for (tool, hits) in tools.iter().zip(&by_tool) {
            assert_reached(16, &[(tool, hits)]);
        }
    }

    // ---- Functions ------------------------------------------------------

    /// A TypeScript function, big enough to be fingerprinted.
    #[derive(Debug, Clone)]
    struct Func {
        id: usize,
        renames: usize,
        shape: usize,
        /// The method it calls that others call too.
        shared: Option<&'static str>,
        // Not structure: none of these may count as a change.
        literal: usize,
        note: usize,
        local: usize,
        blank_lines: usize,
    }

    impl Func {
        fn new(id: usize, shared: bool) -> Func {
            Func {
                id,
                renames: 0,
                shape: 0,
                shared: shared.then_some("shared"),
                literal: 0,
                note: 0,
                local: 0,
                blank_lines: 0,
            }
        }

        fn name(&self) -> String {
            format!("f{}_{}", self.id, self.renames)
        }
        fn method(&self) -> String {
            format!("m{}_{}", self.id, self.shape)
        }
        fn literal(&self) -> String {
            format!("\"lit{}_{}\"", self.id, self.literal)
        }
        fn note(&self) -> String {
            format!("// note{}_{}", self.id, self.note)
        }
        fn local(&self) -> String {
            format!("loc{}_{}", self.id, self.local)
        }

        fn render(&self, eol: &str) -> String {
            let local = self.local();
            let mut lines = vec![
                format!("export function {}(x: any): string {{", self.name()),
                format!("  {}", self.note()),
            ];
            lines.extend((0..self.blank_lines).map(|_| String::new()));
            lines.push(format!("  const {local} = x.{}();", self.method()));
            if let Some(shared) = self.shared {
                lines.push(format!("  x.{shared}();"));
            }
            lines.push(format!("  if ({local} > x.low && {local} < x.high) {{"));
            lines.push(format!("    x.log({}, {local});", self.literal()));
            lines.push("  }".into());
            lines.push(format!("  return x.show({local}, x.width);"));
            lines.push("}".into());
            lines.push(String::new());
            lines.iter().map(|l| format!("{l}{eol}")).collect()
        }

        /// What the hook compares: the name and the structure.
        fn structure(&self) -> (String, usize, Option<&'static str>) {
            (self.name(), self.shape, self.shared)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Change {
        Shape,
        Rename,
        Append,
        Delete,
        Shared,
        Literal,
        Comment,
        Local,
        Layout,
    }

    const CHANGES: &[Change] = &[
        Change::Shape,
        Change::Rename,
        Change::Append,
        Change::Delete,
        Change::Shared,
        Change::Literal,
        Change::Comment,
        Change::Local,
        Change::Layout,
    ];

    /// Make `change` to function `at` of `funcs`, and return the edit that
    /// makes it in the text. `None` when it does not fit.
    fn change(funcs: &mut Vec<Func>, change: Change, at: Index, eol: &str) -> Option<EditSpec> {
        let i = at.index(funcs.len());
        let before = funcs[i].clone();
        let f = &mut funcs[i];
        let mut all = All::Absent;
        let (old, new) = match change {
            Change::Shape => {
                f.shape += 1;
                (before.method(), f.method())
            }
            Change::Rename => {
                f.renames += 1;
                (before.name(), f.name())
            }
            Change::Append => {
                let id = 100 + funcs.len() + funcs.iter().map(|f| f.id).max()?;
                let new = Func::new(id, false);
                let last = funcs.last()?.render(eol);
                let both = format!("{last}{}", new.render(eol));
                funcs.push(new);
                (last, both)
            }
            Change::Delete => {
                if funcs.len() == 1 {
                    return None;
                }
                funcs.remove(i);
                (before.render(eol), String::new())
            }
            Change::Shared => {
                let mut any = false;
                for f in funcs.iter_mut().filter(|f| f.shared == Some("shared")) {
                    f.shared = Some("other");
                    any = true;
                }
                if !any {
                    return None;
                }
                all = All::Is(true);
                ("x.shared()".into(), "x.other()".into())
            }
            Change::Literal => {
                f.literal += 1;
                (before.literal(), f.literal())
            }
            Change::Comment => {
                f.note += 1;
                (before.note(), f.note())
            }
            Change::Local => {
                f.local += 1;
                all = All::Is(true);
                (before.local(), f.local())
            }
            Change::Layout => {
                f.blank_lines += 1;
                (before.note(), format!("{}{eol}", before.note()))
            }
        };
        Some(EditSpec {
            old: Field::Text(old),
            new: Field::Text(new),
            all,
        })
    }

    #[derive(Debug, Clone)]
    struct FuncCase {
        before: Vec<Func>,
        after: Vec<Func>,
        made: Vec<Change>,
        /// The file's line ending.
        eol: &'static str,
        /// The line ending of the edit's strings.
        edit_eol: &'static str,
        case: Case,
    }

    fn render(funcs: &[Func], eol: &str) -> String {
        funcs.iter().map(|f| f.render(eol)).collect()
    }

    fn func_case() -> impl Strategy<Value = FuncCase> {
        (
            prop::collection::vec(any::<bool>(), 2..=6),
            prop::collection::vec((select(CHANGES), any::<Index>()), 1..=3),
            select(vec![("\n", "\n"), ("\r\n", "\r\n"), ("\r\n", "\n")]),
        )
            .prop_map(|(shared, changes, (eol, edit_eol))| {
                let before: Vec<Func> = (0..shared.len())
                    .map(|id| Func::new(id, shared[id]))
                    .collect();
                let mut after = before.clone();
                let (mut made, mut edits) = (Vec::new(), Vec::new());
                for (what, at) in changes {
                    if let Some(edit) = change(&mut after, what, at, edit_eol) {
                        made.push(what);
                        edits.push(edit);
                    }
                }
                let (tool, call) = if edits.len() == 1 {
                    ("search_replace", Call::Edit(edits.remove(0)))
                } else {
                    ("MultiEdit", Call::Multi(edits))
                };
                let case = Case {
                    tool,
                    current: Some(render(&before, eol)),
                    call,
                };
                FuncCase {
                    before,
                    after,
                    made,
                    eol,
                    edit_eol,
                    case,
                }
            })
    }

    /// `changed` compares structure by design: an edit to only a literal, a
    /// comment, a local name or the layout lists nothing. A deleted function
    /// is not listed either, since the edit writes no code for it.
    #[test]
    fn changed_lists_exactly_the_edited_functions() {
        let by_change: Vec<Cell<u32>> = CHANGES.iter().map(|_| Cell::new(0)).collect();
        let hits: [Cell<u32>; 6] = Default::default();
        let [lf, crlf, lf_on_crlf, nothing, one, several] = &hits;
        let opts = DupesOptions::default();
        TestRunner::new(config())
            .run(&func_case(), |c| {
                let current = c.case.current.as_deref().unwrap();
                let after = post_edit(&claude(&c.case, "a.ts", ""), Some(current));
                let text = render(&c.after, c.eol);
                prop_assert_eq!(after.as_deref(), Some(text.as_str()));

                let prints = |src: &str| fingerprint_source(Language::TypeScript, src, &opts);
                let names = |prints: &[FnPrint]| -> Vec<String> {
                    prints.iter().map(|f| f.name.clone()).collect()
                };
                let all = |funcs: &[Func]| funcs.iter().map(Func::name).collect::<Vec<_>>();
                let before_prints = prints(current).unwrap();
                let after_prints = prints(&text).unwrap();
                prop_assert_eq!(names(&before_prints), all(&c.before));
                prop_assert_eq!(names(&after_prints), all(&c.after));

                let old: Vec<_> = c.before.iter().map(Func::structure).collect();
                let want: Vec<String> = c
                    .after
                    .iter()
                    .filter(|f| !old.contains(&f.structure()))
                    .map(Func::name)
                    .collect();
                let got: Vec<String> = changed(&before_prints, &after_prints)
                    .iter()
                    .map(|f| f.name.clone())
                    .collect();
                prop_assert_eq!(&got, &want);

                for (what, hits) in CHANGES.iter().zip(&by_change) {
                    count(hits, c.made.contains(what));
                }
                count(lf, c.eol == "\n");
                count(crlf, c.edit_eol == "\r\n");
                count(lf_on_crlf, c.eol != c.edit_eol);
                count(nothing, got.is_empty() && !c.made.is_empty());
                count(one, got.len() == 1);
                count(several, got.len() > 1);
                Ok(())
            })
            .unwrap();
        assert_reached(
            8,
            &[
                ("LF", lf),
                ("CRLF", crlf),
                ("LF edit of a CRLF file", lf_on_crlf),
                ("nothing listed", nothing),
                ("one listed", one),
                ("several listed", several),
            ],
        );
        for (what, hits) in CHANGES.iter().zip(&by_change) {
            assert_reached(16, &[(&format!("{what:?}"), hits)]);
        }
    }

    // ---- Garbage --------------------------------------------------------

    #[derive(Debug, Clone)]
    enum Damage {
        Replace(Index, Value),
        Drop(Index),
        Swap(Index, Index),
        /// Cut a string short.
        Cut(Index, Index),
    }

    #[derive(Debug, Clone)]
    enum Bytes {
        Keep,
        Cut(Index),
        Flip(Index, u8),
    }

    fn damage() -> impl Strategy<Value = Damage> {
        let at = any::<Index>;
        let junk = select(vec![
            json!(null),
            json!(-1),
            json!(1.5e300),
            json!(""),
            json!("é\u{0}*** Begin Patch"),
            json!([]),
            json!([{}, "a"]),
            json!({}),
            json!({"old_string": "a"}),
            json!(true),
        ]);
        prop_oneof![
            (at(), junk).prop_map(|(i, v)| Damage::Replace(i, v)),
            at().prop_map(Damage::Drop),
            (at(), at()).prop_map(|(a, b)| Damage::Swap(a, b)),
            (at(), at()).prop_map(|(i, n)| Damage::Cut(i, n)),
        ]
    }

    /// JSON pointers of every value under `v`, but not of `v` itself.
    fn pointers(v: &Value, at: &str, out: &mut Vec<String>) {
        let children: Vec<(String, &Value)> = match v {
            Value::Object(m) => m.iter().map(|(k, v)| (k.clone(), v)).collect(),
            Value::Array(a) => (0..a.len()).map(|i| (i.to_string(), &a[i])).collect(),
            _ => Vec::new(),
        };
        for (key, child) in children {
            let at = format!("{at}/{key}");
            pointers(child, &at, out);
            out.push(at);
        }
    }

    fn apply_damage(v: &mut Value, damage: &Damage) {
        let mut all = Vec::new();
        pointers(v, "", &mut all);
        if all.is_empty() {
            return;
        }
        let pick = |i: &Index| all[i.index(all.len())].as_str();
        match damage {
            Damage::Replace(i, new) => *v.pointer_mut(pick(i)).unwrap() = new.clone(),
            Damage::Drop(i) => {
                let (parent, key) = pick(i).rsplit_once('/').unwrap();
                match v.pointer_mut(parent).unwrap() {
                    Value::Object(m) => {
                        m.remove(key);
                    }
                    Value::Array(a) => {
                        a.remove(key.parse().unwrap());
                    }
                    _ => unreachable!("a value's parent holds values"),
                }
            }
            Damage::Swap(a, b) => {
                let (a, b) = (pick(a), pick(b));
                let (va, vb) = (v.pointer(a).cloned(), v.pointer(b).cloned());
                *v.pointer_mut(a).unwrap() = vb.unwrap();
                // Gone when `b` was inside `a`.
                if let Some(slot) = v.pointer_mut(b) {
                    *slot = va.unwrap();
                }
            }
            Damage::Cut(i, n) => {
                if let Value::String(s) = v.pointer_mut(pick(i)).unwrap() {
                    let keep = n.index(s.chars().count() + 1);
                    *s = s.chars().take(keep).collect();
                }
            }
        }
    }

    #[test]
    fn never_panics_on_cut_or_garbage_payloads() {
        let tmp = TempDir::new("dupes-hook-garbage");
        let root = tmp.path().to_str().unwrap();
        let hits: [Cell<u32>; 4] = Default::default();
        let [parsed, unparsed, edits, prints] = &hits;
        let tools: Vec<&'static str> = GROK_TOOLS.iter().map(|(t, _)| *t).collect();
        let case = prop_oneof![1 => case(tools), 2 => func_case().prop_map(|c| c.case)];
        let at = any::<Index>;
        let bytes = prop_oneof![
            4 => Just(Bytes::Keep),
            1 => at().prop_map(Bytes::Cut),
            2 => (at(), any::<u8>()).prop_map(|(i, b)| Bytes::Flip(i, b)),
        ];
        let strategy = (
            case,
            any::<bool>(),
            prop::collection::vec(damage(), 0..3),
            bytes,
            at(),
        );
        TestRunner::new(config())
            .run(&strategy, |(case, from_grok, damage, bytes, cut)| {
                put_file(tmp.path(), case.current.as_deref());
                let mut payload = if from_grok {
                    grok(&case, "a.ts", root, Some(root))
                } else {
                    claude(&case, "a.ts", root)
                };
                let whole = serde_json::to_vec(&payload).unwrap();
                // Only cut payloads, which never parse, go through `from_hook`:
                // one that parses with a damaged `cwd` would index this repo.
                prop_assert_eq!(from_hook(&whole[..cut.index(whole.len())]), None);

                for d in &damage {
                    apply_damage(&mut payload, d);
                }
                let mut input = serde_json::to_vec(&payload).unwrap();
                match bytes {
                    Bytes::Keep => {}
                    Bytes::Cut(i) => input.truncate(i.index(input.len())),
                    Bytes::Flip(i, b) => {
                        let i = i.index(input.len());
                        input[i] ^= b;
                    }
                }
                let value = serde_json::from_slice::<Value>(&input).ok();
                count(parsed, value.is_some());
                count(unparsed, value.is_none());
                let Some(value) = value else { return Ok(()) };
                let (mut any_edit, mut any_print) = (false, false);
                for payload in [grok_payload(&value), Some(value)].into_iter().flatten() {
                    let _ = post_edit(&payload, case.current.as_deref());
                    for e in edited_files(&payload).unwrap_or_default() {
                        any_edit = true;
                        let opts = DupesOptions::default();
                        let lang = language(&e.file).unwrap();
                        let print =
                            |src: &str| fingerprint_source(lang, src, &opts).unwrap_or_default();
                        let before = print(e.current.as_deref().unwrap_or(""));
                        let after = print(&e.after);
                        any_print |= !after.is_empty();
                        prop_assert!(changed(&before, &after).len() <= after.len());
                    }
                }
                count(edits, any_edit);
                count(prints, any_print);
                Ok(())
            })
            .unwrap();
        assert_reached(
            8,
            &[
                ("still parses", parsed),
                ("no longer parses", unparsed),
                ("edited files", edits),
                ("fingerprinted functions", prints),
            ],
        );
    }
}
