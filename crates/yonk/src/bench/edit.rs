//! `yonk bench edit [PATH...]`: editing code by entity name (`yonk edit`)
//! against search-and-replace edits (an agent's `Edit` tool: `old_string`
//! must occur exactly once in the file, byte for byte).
//!
//! For every function and method of two lines or more in the corpus, the
//! benchmark simulates one agent edit: the entity's text with a marker
//! comment inserted before its last line (a change that parses in every
//! language yonk reads). It then measures, per entity:
//!
//! 1. exact search-and-replace: `old_string` is the entity's text verbatim;
//!    it fails when that text occurs more than once in the file;
//! 2. search-and-replace with whitespace drift, one drift at a time:
//!    leading tabs written as four spaces, the common indent stripped (text
//!    copied out of a view), trailing whitespace stripped, and LF sent for
//!    a file with CRLF line endings. A drift that changes nothing counts as a
//!    success; a drifted text that is unique but sits somewhere else is a
//!    wrong-place edit, counted as a failure;
//! 3. the minimal unique snippet: the fewest leading lines of the entity
//!    that occur exactly once in the file;
//! 4. the entity edit: [`symbol::resolve`] by full name, then
//!    [`edit::replace`], [`edit::apply`] and [`edit::verify`]; a success
//!    must give the intended file (modulo trailing whitespace, which
//!    re-indenting drops);
//! 5. request size: `old_string + new_string` against `path::name + new`;
//! 6. wall time of both paths (search-and-replace is not re-parsed).
//!
//! Nothing is written to disk.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::edit;
use yonk_core::{EntityKind, Language};

use crate::outline::{self, Item, Outline};
use crate::show::{self, Lookup};
use crate::symbol::{self, ResolveError};

/// Version of the `bench edit --json` document.
pub const JSON_VERSION: u64 = 1;

/// Directories never walked: VCS data, build output, vendored code.
const SKIP_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".jj",
    "target",
    "node_modules",
    "vendor",
    "third_party",
    "third-party",
    ".venv",
    "venv",
    "__pycache__",
];

/// The text a simulated edit inserts.
const MARKER: &str = "yonk-bench: edited";

#[derive(Args, Debug)]
pub struct EditBenchArgs {
    /// Files or directories to benchmark (default: the current directory).
    #[arg(value_name = "PATH")]
    pub paths: Vec<PathBuf>,
    /// Benchmark at most this many functions and methods per file.
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,
    /// Print one JSON document on stdout instead of the table.
    #[arg(long, conflicts_with = "markdown")]
    pub json: bool,
    /// Print a short markdown table instead of the text table.
    #[arg(long)]
    pub markdown: bool,
}

pub fn run(args: EditBenchArgs) -> Result<ExitCode> {
    let roots = if args.paths.is_empty() {
        vec![PathBuf::from(".")]
    } else {
        args.paths
    };
    let mut files = Vec::new();
    for root in &roots {
        collect(root, &mut files).with_context(|| format!("walking {}", root.display()))?;
    }
    let mut bench = Bench::default();
    for path in &files {
        let Ok(src) = std::fs::read_to_string(path) else {
            bench.skipped_files += 1;
            continue;
        };
        bench.file(&path.to_string_lossy(), &src, args.limit);
    }
    let report = bench.report();
    if args.json {
        let doc = crate::json_out::stamp("bench-edit", report.to_json());
        println!("{}", serde_json::to_string_pretty(&doc)?);
    } else if args.markdown {
        print!("{}", report.render_markdown());
    } else {
        print!("{}", report.render_text());
    }
    Ok(ExitCode::SUCCESS)
}

/// The language yonk parses `path` as, if it is one of the real packs.
fn lang_of(path: &Path) -> Option<Language> {
    Language::from_path(path).filter(|l| l.name() != "toy")
}

/// Push every parseable file under `path` (sorted, symlinks not followed).
fn collect(path: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.is_file() {
        if lang_of(path).is_some() {
            out.push(path.to_path_buf());
        }
        return Ok(());
    }
    if !meta.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<_> = std::fs::read_dir(path)?.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Ok(ft) = e.file_type() else { continue };
        let name = e.file_name();
        if ft.is_dir() {
            if name.to_str().is_some_and(|n| SKIP_DIRS.contains(&n)) {
                continue;
            }
            collect(&e.path(), out)?;
        } else if ft.is_file() && lang_of(&e.path()).is_some() {
            out.push(e.path());
        }
    }
    Ok(())
}

/// The whitespace drifts an agent's reproduced `old_string` is tested with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drift {
    /// Leading tabs written as four spaces each.
    TabsToSpaces,
    /// The indent all lines share stripped (copied out of a view).
    Dedent,
    /// Trailing whitespace stripped from every line.
    TrailingSpace,
    /// LF sent for an entity whose file uses CRLF (a no-op for LF files:
    /// agents write LF).
    LineEndings,
}

const DRIFTS: [Drift; 4] = [
    Drift::TabsToSpaces,
    Drift::Dedent,
    Drift::TrailingSpace,
    Drift::LineEndings,
];

impl Drift {
    fn key(self) -> &'static str {
        match self {
            Drift::TabsToSpaces => "tabs_to_spaces",
            Drift::Dedent => "dedent",
            Drift::TrailingSpace => "trailing_space",
            Drift::LineEndings => "line_endings",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Drift::TabsToSpaces => "indent: tabs as 4 spaces",
            Drift::Dedent => "indent: common indent stripped",
            Drift::TrailingSpace => "trailing whitespace stripped",
            Drift::LineEndings => "LF sent for CRLF lines",
        }
    }

    /// `text` as the agent reproduces it under this drift.
    fn apply(self, text: &str) -> String {
        match self {
            Drift::TabsToSpaces => map_lines(text, |body, out| {
                let ws = body.len() - body.trim_start().len();
                for c in body[..ws].chars() {
                    if c == '\t' {
                        out.push_str("    ");
                    } else {
                        out.push(c);
                    }
                }
                out.push_str(&body[ws..]);
            }),
            Drift::Dedent => {
                let common = text
                    .lines()
                    .map(|l| l.trim_end_matches('\r'))
                    .filter(|l| !l.trim().is_empty())
                    .map(|l| &l[..l.len() - l.trim_start().len()])
                    .reduce(common_prefix)
                    .unwrap_or("")
                    .len();
                map_lines(text, |body, out| {
                    out.push_str(if body.trim().is_empty() {
                        body
                    } else {
                        &body[common..]
                    })
                })
            }
            Drift::TrailingSpace => map_lines(text, |body, out| out.push_str(body.trim_end())),
            Drift::LineEndings => text.replace("\r\n", "\n"),
        }
    }
}

/// Rebuild `text` line by line: `f` writes each line's body (without its
/// line ending), the original line ending follows.
fn map_lines(text: &str, mut f: impl FnMut(&str, &mut String)) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        f(body, &mut out);
        out.push_str(&line[body.len()..]);
    }
    out
}

fn common_prefix<'a>(a: &'a str, b: &'a str) -> &'a str {
    let n = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    &a[..n]
}

/// Occurrences of `needle` in `hay` (overlapping), capped at 2, and the
/// first one's offset.
fn occurrences(hay: &str, needle: &str) -> (usize, Option<usize>) {
    if needle.is_empty() {
        return (2, None);
    }
    let Some(first) = hay.find(needle) else {
        return (0, None);
    };
    let next = first + needle.chars().next().map_or(1, char::len_utf8);
    let count = if hay[next..].contains(needle) { 2 } else { 1 };
    (count, Some(first))
}

/// The simulated edit: `text` with a marker comment inserted before its
/// last non-blank line, at the indentation of the line before that.
fn modified(lang: Language, text: &str) -> Option<String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let nonblank: Vec<usize> = (0..lines.len())
        .filter(|&i| !lines[i].trim().is_empty())
        .collect();
    let [.., prev, last] = nonblank[..] else {
        return None;
    };
    let p = lines[prev];
    let indent = &p[..p.len() - p.trim_start().len()];
    let comment = if lang.name() == "python" { "#" } else { "//" };
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(text.len() + indent.len() + MARKER.len() + 4);
    for (i, l) in lines.iter().enumerate() {
        if i == last {
            out.push_str(indent);
            out.push_str(comment);
            out.push(' ');
            out.push_str(MARKER);
            out.push_str(nl);
        }
        out.push_str(l);
    }
    Some(out)
}

/// Lines with trailing whitespace stripped, for comparing a re-indented
/// result with the intended one.
fn normalized(text: &str) -> String {
    map_lines(text, |body, out| out.push_str(body.trim_end())).replace('\r', "")
}

/// Outcome of one drifted search-and-replace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DriftOutcome {
    /// The drift changed nothing; same as the exact edit.
    NoOp,
    Ok,
    NotFound,
    NotUnique,
    /// Unique, but not where the entity is: a silent wrong edit.
    WrongPlace,
}

/// Outcome of one entity edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntityOutcome {
    /// Gave the intended file; `identical`: byte for byte.
    Ok {
        identical: bool,
    },
    Ambiguous,
    Missing,
    /// Verify refused the result.
    Refused,
    /// Parsed, but not the intended file.
    Mismatch,
}

/// What an entity's short name (the last part of its full name) resolves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShortName {
    /// The short name is the full name (a top-level entity).
    Same,
    /// It resolves to this entity.
    Unique,
    Ambiguous,
    /// It resolves to another entity (one whose full name it is).
    Other,
}

impl ShortName {
    fn of(all: &[&Item], name: &str) -> ShortName {
        let short = show::last_part(name);
        if short == name {
            return ShortName::Same;
        }
        match show::lookup(None, all, short) {
            Lookup::Found(i) if i.name == name => ShortName::Unique,
            Lookup::Found(_) => ShortName::Other,
            Lookup::Ambiguous(_) => ShortName::Ambiguous,
            // Unreachable: the entity itself matches.
            Lookup::Missing => ShortName::Unique,
        }
    }
}

/// One benchmarked entity.
#[derive(Debug, Clone)]
struct Sample {
    lang: &'static str,
    /// Occurrences of the entity's text in its file (capped at 2).
    exact: usize,
    drift: [DriftOutcome; 4],
    /// Leading lines and bytes of the minimal unique snippet; `None` when
    /// even the whole entity is not unique.
    min_snippet: Option<(usize, usize)>,
    entity_lines: usize,
    entity: EntityOutcome,
    /// What the last part of the name alone (`reset` for `A.reset`)
    /// resolves to, for an agent that sends the short name.
    short: ShortName,
    sr_bytes: usize,
    entity_bytes: usize,
    sr_ns: u64,
    entity_ns: u64,
}

#[derive(Debug, Default)]
struct Bench {
    files: usize,
    skipped_files: usize,
    /// Entities whose simulated edit did not parse (not benchmarked).
    skipped_entities: usize,
    samples: Vec<Sample>,
}

impl Bench {
    fn file(&mut self, path: &str, src: &str, limit: Option<usize>) {
        let Some(lang) = lang_of(Path::new(path)) else {
            self.skipped_files += 1;
            return;
        };
        let Outline::Entities { items, .. } = outline::outline(Some(lang), src) else {
            self.skipped_files += 1;
            return;
        };
        self.files += 1;
        let all = show::flat(&items);
        let picked = all
            .iter()
            .filter(|i| matches!(i.kind, EntityKind::Function | EntityKind::Method))
            .filter(|i| i.end > i.start)
            .take(limit.unwrap_or(usize::MAX));
        for item in picked {
            match sample(path, src, lang, &item.name, item.bytes.clone()) {
                Some(mut s) => {
                    s.short = ShortName::of(&all, &item.name);
                    self.samples.push(s);
                }
                None => self.skipped_entities += 1,
            }
        }
    }

    fn report(&self) -> Report {
        let mut by_lang: BTreeMap<&str, Vec<&Sample>> = BTreeMap::new();
        for s in &self.samples {
            by_lang.entry(s.lang).or_default().push(s);
        }
        Report {
            files: self.files,
            skipped_files: self.skipped_files,
            skipped_entities: self.skipped_entities,
            total: Stats::of("all", &self.samples.iter().collect::<Vec<_>>()),
            langs: by_lang.iter().map(|(l, s)| Stats::of(l, s)).collect(),
        }
    }
}

/// Benchmark one entity, `name` on bytes `range` of `src`. `None` when the
/// simulated edit itself does not parse (nothing fair to measure).
fn sample(
    path: &str,
    src: &str,
    lang: Language,
    name: &str,
    range: std::ops::Range<usize>,
) -> Option<Sample> {
    let old = src.get(range.clone())?;
    let new = modified(lang, old)?;
    let mut intended = String::with_capacity(src.len() + new.len());
    intended.push_str(&src[..range.start]);
    intended.push_str(&new);
    intended.push_str(&src[range.end..]);
    if edit::verify(lang, &intended).is_err() {
        return None;
    }

    // 1. Exact search-and-replace, timed: find, check unique, replace.
    let t = Instant::now();
    let (exact, at) = occurrences(src, old);
    let sr_result = (exact == 1).then(|| {
        let at = at.unwrap_or(range.start);
        let mut out = String::with_capacity(src.len() + new.len());
        out.push_str(&src[..at]);
        out.push_str(&new);
        out.push_str(&src[at + old.len()..]);
        out
    });
    let sr_ns = t.elapsed().as_nanos() as u64;
    debug_assert!(sr_result.as_ref().map_or(true, |r| *r == intended));

    // 2. Drifted search-and-replace.
    let drift = DRIFTS.map(|d| {
        let drifted = d.apply(old);
        if drifted == old {
            return DriftOutcome::NoOp;
        }
        match occurrences(src, &drifted) {
            (0, _) => DriftOutcome::NotFound,
            (1, Some(at)) if at == range.start => DriftOutcome::Ok,
            (1, _) => DriftOutcome::WrongPlace,
            _ => DriftOutcome::NotUnique,
        }
    });

    // 3. Minimal unique leading snippet.
    let mut min_snippet = None;
    let mut end = 0;
    for (i, line) in old.split_inclusive('\n').enumerate() {
        end += line.len();
        if occurrences(src, &old[..end]).0 == 1 {
            min_snippet = Some((i + 1, end));
            break;
        }
    }

    // 4. Entity edit, timed: resolve, splice, apply, verify.
    let t = Instant::now();
    let result = symbol::resolve(path, src, name).map(|r| {
        let splice = edit::replace(src, r.range, &new);
        edit::apply(src, &[splice]).map(|out| {
            let ok = edit::verify(lang, &out).is_ok();
            (out, ok)
        })
    });
    let entity_ns = t.elapsed().as_nanos() as u64;
    let entity = match result {
        Err(ResolveError::Ambiguous { .. }) => EntityOutcome::Ambiguous,
        Err(_) => EntityOutcome::Missing,
        Ok(Err(_)) | Ok(Ok((_, false))) => EntityOutcome::Refused,
        Ok(Ok((out, true))) => {
            if out == intended {
                EntityOutcome::Ok { identical: true }
            } else if normalized(&out) == normalized(&intended) {
                EntityOutcome::Ok { identical: false }
            } else {
                EntityOutcome::Mismatch
            }
        }
    };

    Some(Sample {
        lang: lang.name(),
        exact,
        drift,
        min_snippet,
        entity_lines: old.lines().count(),
        entity,
        short: ShortName::Same,
        sr_bytes: old.len() + new.len(),
        entity_bytes: path.len() + 2 + name.len() + new.len(),
        sr_ns,
        entity_ns,
    })
}

/// Aggregates over a set of samples.
#[derive(Debug, Clone, PartialEq)]
struct Stats {
    label: String,
    entities: usize,
    exact_ok: usize,
    exact_not_unique: usize,
    /// Per drift: (applies, fails, wrong place).
    drift: [(usize, usize, usize); 4],
    min_lines_median: usize,
    min_bytes_median: usize,
    entity_lines_median: usize,
    never_unique: usize,
    entity_ok: usize,
    entity_identical: usize,
    entity_ambiguous: usize,
    entity_missing: usize,
    entity_refused: usize,
    entity_mismatch: usize,
    /// Members (short name differs from the full name), and how many of
    /// their short names are ambiguous or name another entity.
    members: usize,
    short_ambiguous: usize,
    short_other: usize,
    sr_bytes: usize,
    entity_bytes: usize,
    sr_ns: (u64, u64),
    entity_ns: (u64, u64),
}

fn median<T: Copy + Ord + Default>(v: &mut [T]) -> T {
    percentile(v, 50)
}

/// The `p`th percentile (nearest rank) of `v`, which is sorted in place.
fn percentile<T: Copy + Ord + Default>(v: &mut [T], p: usize) -> T {
    if v.is_empty() {
        return T::default();
    }
    v.sort_unstable();
    let rank = (p * v.len()).div_ceil(100).max(1);
    v[rank - 1]
}

impl Stats {
    fn of(label: &str, samples: &[&Sample]) -> Stats {
        let count = |f: &dyn Fn(&Sample) -> bool| samples.iter().filter(|s| f(s)).count();
        let mut drift = [(0, 0, 0); 4];
        for (i, d) in drift.iter_mut().enumerate() {
            for s in samples {
                let o = s.drift[i];
                if o != DriftOutcome::NoOp {
                    d.0 += 1;
                }
                if !matches!(o, DriftOutcome::NoOp | DriftOutcome::Ok) {
                    d.1 += 1;
                }
                if o == DriftOutcome::WrongPlace {
                    d.2 += 1;
                }
            }
        }
        let mut min_lines: Vec<usize> = samples
            .iter()
            .filter_map(|s| s.min_snippet.map(|m| m.0))
            .collect();
        let mut min_bytes: Vec<usize> = samples
            .iter()
            .filter_map(|s| s.min_snippet.map(|m| m.1))
            .collect();
        let mut lines: Vec<usize> = samples.iter().map(|s| s.entity_lines).collect();
        let mut sr: Vec<u64> = samples.iter().map(|s| s.sr_ns).collect();
        let mut en: Vec<u64> = samples.iter().map(|s| s.entity_ns).collect();
        Stats {
            label: label.to_string(),
            entities: samples.len(),
            exact_ok: count(&|s| s.exact == 1),
            exact_not_unique: count(&|s| s.exact > 1),
            drift,
            min_lines_median: median(&mut min_lines),
            min_bytes_median: median(&mut min_bytes),
            entity_lines_median: median(&mut lines),
            never_unique: count(&|s| s.min_snippet.is_none()),
            entity_ok: count(&|s| matches!(s.entity, EntityOutcome::Ok { .. })),
            entity_identical: count(&|s| s.entity == EntityOutcome::Ok { identical: true }),
            entity_ambiguous: count(&|s| s.entity == EntityOutcome::Ambiguous),
            entity_missing: count(&|s| s.entity == EntityOutcome::Missing),
            entity_refused: count(&|s| s.entity == EntityOutcome::Refused),
            entity_mismatch: count(&|s| s.entity == EntityOutcome::Mismatch),
            members: count(&|s| s.short != ShortName::Same),
            short_ambiguous: count(&|s| s.short == ShortName::Ambiguous),
            short_other: count(&|s| s.short == ShortName::Other),
            sr_bytes: samples.iter().map(|s| s.sr_bytes).sum(),
            entity_bytes: samples.iter().map(|s| s.entity_bytes).sum(),
            sr_ns: (median(&mut sr), percentile(&mut sr, 95)),
            entity_ns: (median(&mut en), percentile(&mut en, 95)),
        }
    }

    fn pct(&self, n: usize) -> f64 {
        pct(n, self.entities)
    }

    fn drift_fail_pct(&self, i: usize) -> f64 {
        self.pct(self.drift[i].1)
    }

    fn to_json(&self) -> Value {
        let drift: serde_json::Map<String, Value> = DRIFTS
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let (applies, fails, wrong) = self.drift[i];
                (
                    d.key().to_string(),
                    json!({
                        "applies": applies,
                        "fails": fails,
                        "wrong_place": wrong,
                        "fail_rate": ratio(fails, self.entities),
                    }),
                )
            })
            .collect();
        json!({
            "label": self.label,
            "entities": self.entities,
            "search_replace": {
                "exact_ok": self.exact_ok,
                "exact_not_unique": self.exact_not_unique,
                "exact_fail_rate": ratio(self.exact_not_unique, self.entities),
                "drift": drift,
                "min_unique_snippet": {
                    "median_lines": self.min_lines_median,
                    "median_bytes": self.min_bytes_median,
                    "entity_median_lines": self.entity_lines_median,
                    "never_unique": self.never_unique,
                },
                "request_bytes": self.sr_bytes,
                "request_tokens_est": self.sr_bytes / 4,
                "latency_ns": {"median": self.sr_ns.0, "p95": self.sr_ns.1},
            },
            "entity_edit": {
                "ok": self.entity_ok,
                "byte_identical": self.entity_identical,
                "ambiguous": self.entity_ambiguous,
                "missing": self.entity_missing,
                "refused": self.entity_refused,
                "mismatch": self.entity_mismatch,
                "members": self.members,
                "short_name_ambiguous": self.short_ambiguous,
                "short_name_other_entity": self.short_other,
                "fail_rate": ratio(self.entities - self.entity_ok, self.entities),
                "request_bytes": self.entity_bytes,
                "request_tokens_est": self.entity_bytes / 4,
                "latency_ns": {"median": self.entity_ns.0, "p95": self.entity_ns.1},
            },
            "request_ratio": ratio(self.entity_bytes, self.sr_bytes),
        })
    }
}

fn pct(n: usize, of: usize) -> f64 {
    if of == 0 {
        0.0
    } else {
        100.0 * n as f64 / of as f64
    }
}

fn ratio(n: usize, of: usize) -> f64 {
    if of == 0 {
        0.0
    } else {
        ((n as f64 / of as f64) * 10_000.0).round() / 10_000.0
    }
}

fn micros(ns: u64) -> String {
    format!("{:.1}us", ns as f64 / 1000.0)
}

#[derive(Debug)]
struct Report {
    files: usize,
    skipped_files: usize,
    skipped_entities: usize,
    total: Stats,
    langs: Vec<Stats>,
}

impl Report {
    fn to_json(&self) -> Value {
        json!({
            "version": JSON_VERSION,
            "files": self.files,
            "skipped_files": self.skipped_files,
            "skipped_entities": self.skipped_entities,
            "total": self.total.to_json(),
            "languages": self.langs.iter().map(Stats::to_json).collect::<Vec<_>>(),
        })
    }

    fn render_text(&self) -> String {
        let t = &self.total;
        let mut out = String::new();
        let _ = writeln!(
            out,
            "yonk bench edit: {} functions/methods in {} files ({} files skipped, {} entities skipped)\n",
            t.entities, self.files, self.skipped_files, self.skipped_entities
        );
        let _ = writeln!(out, "{:<44} {:>10} {:>8}", "failure rate", "count", "rate");
        let mut row = |label: &str, n: usize| {
            let _ = writeln!(out, "{label:<44} {n:>10} {:>7.1}%", t.pct(n));
        };
        row("search/replace, exact: not unique", t.exact_not_unique);
        for (i, d) in DRIFTS.iter().enumerate() {
            row(&format!("search/replace, {}", d.label()), t.drift[i].1);
        }
        row("entity edit (any failure)", t.entities - t.entity_ok);
        row("  name ambiguous", t.entity_ambiguous);
        row("  name not found", t.entity_missing);
        row("  refused by verify", t.entity_refused);
        row("  wrong result", t.entity_mismatch);
        let _ = writeln!(out, "(member rows: share of {} members)", t.members);
        for (label, n) in [
            ("member by short name: ambiguous", t.short_ambiguous),
            ("member by short name: other entity", t.short_other),
        ] {
            let _ = writeln!(out, "{label:<44} {n:>10} {:>7.1}%", pct(n, t.members));
        }
        let _ = writeln!(
            out,
            "\nminimal unique snippet: median {} lines / {} bytes (entity median {} lines); \
             {} entities ({:.1}%) not unique even in full",
            t.min_lines_median,
            t.min_bytes_median,
            t.entity_lines_median,
            t.never_unique,
            t.pct(t.never_unique)
        );
        let _ = writeln!(
            out,
            "request size: search/replace {} bytes (~{} tokens), entity edit {} bytes (~{} tokens), ratio {:.2}",
            t.sr_bytes,
            t.sr_bytes / 4,
            t.entity_bytes,
            t.entity_bytes / 4,
            ratio(t.entity_bytes, t.sr_bytes)
        );
        let _ = writeln!(
            out,
            "latency: search/replace median {} p95 {}; entity edit (resolve+splice+verify) median {} p95 {}",
            micros(t.sr_ns.0),
            micros(t.sr_ns.1),
            micros(t.entity_ns.0),
            micros(t.entity_ns.1)
        );
        if self.langs.len() > 1 {
            let _ = writeln!(
                out,
                "\n{:<12} {:>8} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9} {:>11} {:>11}",
                "language",
                "entities",
                "exact",
                "tabs",
                "dedent",
                "trail",
                "eol",
                "entity",
                "s&r p50",
                "entity p50"
            );
            for s in &self.langs {
                let _ = writeln!(
                    out,
                    "{:<12} {:>8} {:>8.1}% {:>8.1}% {:>8.1}% {:>8.1}% {:>8.1}% {:>8.1}% {:>11} {:>11}",
                    s.label,
                    s.entities,
                    s.pct(s.exact_not_unique),
                    s.drift_fail_pct(0),
                    s.drift_fail_pct(1),
                    s.drift_fail_pct(2),
                    s.drift_fail_pct(3),
                    s.pct(s.entities - s.entity_ok),
                    micros(s.sr_ns.0),
                    micros(s.entity_ns.0),
                );
            }
            let _ = writeln!(out, "(failure rates; median latency)");
        }
        out
    }

    fn render_markdown(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "| Language | Entities | S&R exact fail | Tabs drift fail | Dedent drift fail | Trailing-ws drift fail | EOL drift fail | Entity edit fail | Request bytes S&R / entity |"
        );
        let _ = writeln!(out, "|---|---:|---:|---:|---:|---:|---:|---:|---:|");
        for s in self.langs.iter().chain(std::iter::once(&self.total)) {
            let _ = writeln!(
                out,
                "| {} | {} | {:.1}% | {:.1}% | {:.1}% | {:.1}% | {:.1}% | {:.1}% | {} / {} ({:.2}x) |",
                s.label,
                s.entities,
                s.pct(s.exact_not_unique),
                s.drift_fail_pct(0),
                s.drift_fail_pct(1),
                s.drift_fail_pct(2),
                s.drift_fail_pct(3),
                s.pct(s.entities - s.entity_ok),
                s.sr_bytes,
                s.entity_bytes,
                ratio(s.entity_bytes, s.sr_bytes),
            );
        }
        let t = &self.total;
        let _ = writeln!(
            out,
            "\nMinimal unique snippet: median {} lines / {} bytes; {:.1}% not unique in full. \
             Latency median (p95): search/replace {} ({}), entity edit {} ({}).",
            t.min_lines_median,
            t.min_bytes_median,
            t.pct(t.never_unique),
            micros(t.sr_ns.0),
            micros(t.sr_ns.1),
            micros(t.entity_ns.0),
            micros(t.entity_ns.1)
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_one(path: &str, src: &str) -> Bench {
        let mut b = Bench::default();
        b.file(path, src, None);
        b
    }

    fn by_name<'a>(b: &'a Bench, path: &str, src: &str) -> Vec<(String, &'a Sample)> {
        let lang = lang_of(Path::new(path)).unwrap();
        let Outline::Entities { items, .. } = outline::outline(Some(lang), src) else {
            panic!("fixture does not parse");
        };
        let names: Vec<String> = show::flat(&items)
            .iter()
            .filter(|i| matches!(i.kind, EntityKind::Function | EntityKind::Method))
            .filter(|i| i.end > i.start)
            .map(|i| i.name.clone())
            .collect();
        assert_eq!(names.len(), b.samples.len(), "{path}: every entity sampled");
        names.into_iter().zip(b.samples.iter()).collect()
    }

    /// Identical method text in two classes: exact search-and-replace is
    /// not unique, the entity edit (by full name) still lands. Two Go
    /// `init` functions share text and name; the parser keys the second
    /// `init#2`, so it resolves too.
    #[test]
    fn duplicate_entity_text_fails_search_replace_not_entity_edit() {
        let cases: &[(&str, &str)] = &[
            (
                "a.ts",
                "class A {\n  reset() {\n    this.n = 0;\n  }\n}\n\nclass B {\n  reset() {\n    this.n = 0;\n  }\n}\n",
            ),
            (
                "a.py",
                "class A:\n    def reset(self):\n        self.n = 0\n\n\nclass B:\n    def reset(self):\n        self.n = 0\n",
            ),
            (
                "a.go",
                "package p\n\nfunc init() {\n\tn = 0\n}\n\nfunc init() {\n\tn = 0\n}\n\nfunc helper() {\n\treturn\n}\n",
            ),
            (
                "a.rs",
                "struct A;\nstruct B;\n\nimpl A {\n    fn reset(&mut self) {\n        self.0 = 0;\n    }\n}\n\nimpl B {\n    fn reset(&mut self) {\n        self.0 = 0;\n    }\n}\n",
            ),
        ];
        for (path, src) in cases {
            let b = run_one(path, src);
            assert!(!b.samples.is_empty(), "{path}: no samples");
            for (name, s) in by_name(&b, path, src) {
                let dup = name.ends_with("reset") || name.starts_with("init");
                assert_eq!(s.exact > 1, dup, "{path}::{name}: exact count {}", s.exact);
                if dup {
                    assert_eq!(s.min_snippet, None, "{path}::{name}");
                }
                // `reset` alone names both methods; `init` has no short form.
                let short = if name.ends_with("reset") {
                    ShortName::Ambiguous
                } else {
                    ShortName::Same
                };
                assert_eq!(s.short, short, "{path}::{name}");
                assert!(
                    matches!(s.entity, EntityOutcome::Ok { .. }),
                    "{path}::{name}: {:?}",
                    s.entity
                );
            }
        }
    }

    #[test]
    fn drifts_rewrite_whitespace() {
        let cases: &[(Drift, &str, &str)] = &[
            (
                Drift::TabsToSpaces,
                "\tf() {\n\t\tx\n\t}\n",
                "    f() {\n        x\n    }\n",
            ),
            (Drift::TabsToSpaces, "f() {\n  x\n}\n", "f() {\n  x\n}\n"),
            (
                Drift::Dedent,
                "  f() {\n    x\n\n  }\n",
                "f() {\n  x\n\n}\n",
            ),
            (
                Drift::TrailingSpace,
                "f() { \n  x\t\r\n}\n",
                "f() {\n  x\r\n}\n",
            ),
            (Drift::LineEndings, "a\nb\n", "a\nb\n"),
            (Drift::LineEndings, "a\r\nb\r\n", "a\nb\n"),
        ];
        for (d, input, want) in cases {
            assert_eq!(d.apply(input), *want, "{d:?} on {input:?}");
        }
    }

    /// A method indented in its class: dedent drift is not found; a Go
    /// function with tabs: tab drift is not found; a top-level function
    /// without trailing spaces: those drifts are no-ops.
    #[test]
    fn drift_outcomes_per_entity() {
        let ts = "class A {\n  go() {\n    return 1;\n  }\n}\n";
        let b = run_one("a.ts", ts);
        let s = &b.samples[0];
        assert_eq!(s.drift[0], DriftOutcome::NoOp);
        assert_eq!(s.drift[1], DriftOutcome::NotFound);
        assert_eq!(s.drift[2], DriftOutcome::NoOp);
        assert_eq!(s.drift[3], DriftOutcome::NoOp);

        let go = "package p\n\nfunc F() int {\n\treturn 1\n}\n";
        let s = &run_one("a.go", go).samples[0];
        assert_eq!(s.drift[0], DriftOutcome::NotFound);
        assert_eq!(s.drift[1], DriftOutcome::NoOp);

        let crlf = "def f():\r\n    return 1\r\n";
        let s = &run_one("a.py", crlf).samples[0];
        assert_eq!(s.drift[3], DriftOutcome::NotFound);
        assert!(
            matches!(s.entity, EntityOutcome::Ok { .. }),
            "{:?}",
            s.entity
        );

        let py = "def f():   \n    return 1\n";
        let s = &run_one("a.py", py).samples[0];
        assert_eq!(s.drift[2], DriftOutcome::NotFound);
        assert!(matches!(s.entity, EntityOutcome::Ok { identical: true }));
    }

    #[test]
    fn entity_edit_succeeds_and_sizes_add_up() {
        let cases: &[(&str, &str)] = &[
            (
                "x.ts",
                "export function add(a: number, b: number) {\n  return a + b;\n}\n",
            ),
            ("x.py", "def add(a, b):\n    return a + b\n"),
            (
                "x.go",
                "package p\n\nfunc Add(a, b int) int {\n\treturn a + b\n}\n",
            ),
            (
                "x.rs",
                "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
            ),
        ];
        for (path, src) in cases {
            let b = run_one(path, src);
            assert_eq!(b.samples.len(), 1, "{path}");
            let s = &b.samples[0];
            assert_eq!(s.entity, EntityOutcome::Ok { identical: true }, "{path}");
            assert_eq!(s.exact, 1, "{path}");
            assert_eq!(s.min_snippet.map(|m| m.0), Some(1), "{path}");
            assert!(s.entity_bytes < s.sr_bytes, "{path}");
            let r = b.report();
            assert_eq!(r.total.entity_ok, 1);
            assert!(r.render_text().contains("entity edit"));
            assert!(r.render_markdown().contains("| all | 1 |"));
            assert_eq!(r.to_json()["total"]["entity_edit"]["ok"], 1);
        }
    }

    #[test]
    fn modified_inserts_a_comment_before_the_last_line() {
        let ts = Language::from_path(Path::new("a.ts")).unwrap();
        assert_eq!(
            modified(ts, "  f() {\n    x();\n  }\n").as_deref(),
            Some("  f() {\n    x();\n    // yonk-bench: edited\n  }\n")
        );
        let py = Language::from_path(Path::new("a.py")).unwrap();
        assert_eq!(
            modified(py, "def f():\n    return 1\n").as_deref(),
            Some("def f():\n# yonk-bench: edited\n    return 1\n")
        );
        assert_eq!(modified(py, "def f(): pass\n"), None);
    }

    #[test]
    fn occurrences_and_percentiles() {
        assert_eq!(occurrences("aaa", "aa"), (2, Some(0)));
        assert_eq!(occurrences("abc", "bc"), (1, Some(1)));
        assert_eq!(occurrences("abc", "x"), (0, None));
        let mut v = vec![5u64, 1, 4, 2, 3];
        assert_eq!(median(&mut v), 3);
        let mut v: Vec<u64> = (1..=100).collect();
        assert_eq!(percentile(&mut v, 95), 95);
        assert_eq!(median::<u64>(&mut []), 0);
    }

    #[test]
    fn walk_skips_vendored_dirs() {
        let dir = std::env::temp_dir().join(format!("yonk-bench-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.as_path();
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("node_modules/x/a.ts"), "function f() {\n}\n").unwrap();
        std::fs::write(root.join("src/a.ts"), "function f() {\n}\n").unwrap();
        std::fs::write(root.join("src/notes.txt"), "hi\n").unwrap();
        let mut files = Vec::new();
        collect(root, &mut files).unwrap();
        assert_eq!(files, vec![root.join("src/a.ts")]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
