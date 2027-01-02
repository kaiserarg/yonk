//! Local merge statistics: how many merges yonk ran and how many conflicts it
//! avoided compared to a plain line merge. No telemetry: everything stays in
//! `<git-common-dir>/yonk/stats.jsonl`, one JSON object per line.
//!
//! The merge driver appends a [`Record`] after each merge, best effort: a
//! stats write failure never changes or fails the merge. Agent-mode views
//! (`yonk diff`, `outline`, `show`, `context`, `log`) append a
//! [`ViewRecord`]: the bytes they printed and an estimate of what the
//! equivalent git command would have printed ([`git_diff_bytes`],
//! [`git_file_bytes`], [`git_grep_bytes`], [`git_log_bytes`]), so
//! `yonk stats` can show tokens saved. `yonk stats`
//! reads the file back with [`aggregate`].

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::entity_diff::{Fallback, FileDiff};
use crate::merge::{EntityCounts, FallbackReason, MergeStrategy};
use crate::Language;

/// Set to `0`, `false` or `off` to disable recording.
pub const ENV_DISABLE: &str = "YONK_STATS";

/// One merge, as one line of `stats.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// Unix seconds.
    #[serde(default)]
    pub ts: u64,
    /// `clean` or `conflict`.
    pub outcome: String,
    /// Language name ([`language_name`]), `other` when unsupported.
    #[serde(default)]
    pub language: String,
    /// Merge path taken ([`strategy_name`]).
    #[serde(default)]
    pub strategy: String,
    /// Conflict blocks left by yonk.
    #[serde(default)]
    pub conflicts: usize,
    /// Conflict blocks a plain line merge would have left.
    #[serde(default)]
    pub line_conflicts: usize,
    /// Entity counts, for merges that went entity by entity; absent for
    /// trivial merges, line fallbacks and records written before they existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entities: Option<EntityCounts>,
    /// Semantic breaks yonk flagged in this merge (a clean text merge that
    /// a check found broken, or that holds one literal key twice; see
    /// [`crate::merge::MergeReport::breaks`]). Omitted when zero.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub breaks: usize,
    /// Git's line merge was clean, yonk kept a conflict on structure alone
    /// (no semantic finding, so not in `breaks`; see
    /// [`crate::merge::MergeReport::refused_clean`]). Omitted when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub refused_clean: bool,
    /// Yonk's own merge and git's were both clean with different texts, and
    /// git's is the result ([`crate::merge::MergeReport::git_text_taken`]).
    /// Omitted when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub git_text_taken: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Record {
    /// Build a record for a finished merge.
    pub fn new(
        ts: u64,
        language: Option<Language>,
        strategy: MergeStrategy,
        conflicts: usize,
        line_conflicts: usize,
    ) -> Self {
        Self {
            ts,
            outcome: if conflicts == 0 { "clean" } else { "conflict" }.to_owned(),
            language: language_name(language).to_owned(),
            strategy: strategy_name(strategy).to_owned(),
            conflicts,
            line_conflicts,
            entities: None,
            breaks: 0,
            refused_clean: false,
            git_text_taken: false,
        }
    }

    /// Attach the merge's entity counts ([`crate::merge::MergeReport::entities`]).
    pub fn with_entities(mut self, entities: Option<EntityCounts>) -> Self {
        self.entities = entities;
        self
    }

    /// Set how many semantic breaks were flagged for this merge.
    pub fn with_breaks(mut self, breaks: usize) -> Self {
        self.breaks = breaks;
        self
    }

    /// Mark a merge whose clean git result yonk refused without a semantic
    /// finding ([`crate::merge::MergeReport::refused_clean`]).
    pub fn with_refused_clean(mut self, refused: bool) -> Self {
        self.refused_clean = refused;
        self
    }

    /// Mark a merge that took git's clean text over yonk's own
    /// ([`crate::merge::MergeReport::git_text_taken`]).
    pub fn with_git_text_taken(mut self, taken: bool) -> Self {
        self.git_text_taken = taken;
        self
    }

    /// Whether yonk merged cleanly where git's line merge would have
    /// conflicted: a false conflict avoided.
    pub fn saved(&self) -> bool {
        self.is_clean() && self.line_conflicts > 0
    }

    /// Conflict blocks yonk removed compared to a line merge.
    pub fn avoided(&self) -> usize {
        self.line_conflicts.saturating_sub(self.conflicts)
    }

    fn is_clean(&self) -> bool {
        self.conflicts == 0 && self.outcome != "conflict"
    }
}

/// Bytes per token, to turn bytes saved into tokens saved: the ratio the
/// global `--budget <tokens>` flag already uses ("1 token is about 4 bytes",
/// `crates/yonk/src/agent_out.rs`). An estimate, like the tokens it gives.
pub const BYTES_PER_TOKEN: u64 = 4;

/// One agent-mode view (such as `yonk diff`), as one line of `stats.jsonl`:
/// what yonk printed and what the equivalent git command would have.
/// Told apart from a merge [`Record`] by its `view` key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewRecord {
    /// Unix seconds.
    #[serde(default)]
    pub ts: u64,
    /// The view's name, such as `diff` or `diff:entity`.
    pub view: String,
    /// Bytes yonk printed.
    pub bytes: u64,
    /// Estimated bytes of the equivalent git output (see [`git_diff_bytes`]).
    pub git_bytes: u64,
}

impl ViewRecord {
    pub fn new(ts: u64, view: &str, bytes: u64, git_bytes: u64) -> Self {
        Self {
            ts,
            view: view.to_owned(),
            bytes,
            git_bytes,
        }
    }
}

/// One line of `stats.jsonl`. A view line has a `view` key a merge line
/// never has, and a merge line an `outcome` key a view line never has, so
/// the untagged match is unambiguous.
#[derive(Deserialize)]
#[serde(untagged)]
enum Line {
    View(ViewRecord),
    Merge(Record),
}

/// The bytes `git diff` would print for one file, estimated from what the
/// entity diff already has in hand (both texts and its line and entity
/// counts), without running a second diff: git's file header, a hunk per
/// changed entity (at least one), each with its
/// `@@` line and up to 3 lines of context either side, and every added and
/// removed line at the average line length of its side. `old`/`new` are
/// `None` for a side that does not exist (an added or deleted file).
pub fn git_diff_bytes(path: &str, old: Option<&str>, new: Option<&str>, diff: &FileDiff) -> u64 {
    const CONTEXT: u64 = 3;
    let p = path.len() as u64;
    // `diff --git a/<p> b/<p>`
    let mut bytes = 17 + 2 * p;
    if matches!(diff.fallback, Some(Fallback::Binary)) {
        // `index <7>..<7> 100644` + `Binary files a/<p> and b/<p> differ`
        return bytes + 30 + 30 + 2 * p;
    }
    if diff.added + diff.removed == 0 {
        // A mode change or a pure rename: header lines only.
        return bytes + 30;
    }
    let (old_lines, old_avg) = line_shape(old);
    let (new_lines, new_avg) = line_shape(new);
    // Every changed line, plus its `+`/`-` sign.
    bytes += diff.removed as u64 * (old_avg + 1) + diff.added as u64 * (new_avg + 1);
    let hunk_header = |hunks: u64, funcname: u64| {
        // `@@ -<a>,<b> +<c>,<d> @@` with a function name after it.
        hunks * (10 + 2 * digits(old_lines) + 2 * digits(new_lines) + funcname)
    };
    match (old.is_some(), new.is_some()) {
        // `new file mode 100644`, `index 0000000..<7>`, `--- /dev/null`,
        // `+++ b/<p>`, and one hunk with no context.
        (false, _) => bytes + 21 + 23 + 14 + 7 + p + hunk_header(1, 0),
        (_, false) => bytes + 25 + 23 + 7 + p + 14 + hunk_header(1, 0),
        (true, true) => {
            let hunks = if diff.fallback.is_some() {
                1
            } else {
                let entities = diff
                    .entities
                    .iter()
                    .filter(|d| d.added + d.removed > 0)
                    .count() as u64;
                // Changes between entities (blank lines, comments) mostly
                // sit next to a changed entity, inside its hunk.
                entities.max(1)
            };
            let unchanged = old_lines.saturating_sub(diff.removed as u64);
            let context = (hunks * 2 * CONTEXT).min(unchanged) * (old_avg + 1);
            // `index <7>..<7> 100644`, `--- a/<p>`, `+++ b/<p>`
            bytes + 30 + 2 * (7 + p) + hunk_header(hunks, 1 + old_avg.min(80)) + context
        }
    }
}

/// Line count and average line length (with its newline) of a text.
fn line_shape(text: Option<&str>) -> (u64, u64) {
    let Some(t) = text.filter(|t| !t.is_empty()) else {
        return (0, 0);
    };
    let newlines = t.bytes().filter(|&b| b == b'\n').count() as u64;
    let lines = newlines + u64::from(!t.ends_with('\n'));
    (lines, t.len() as u64 / lines.max(1))
}

fn digits(n: u64) -> u64 {
    n.max(1).ilog10() as u64 + 1
}

/// The bytes reading a whole file prints (`cat <path>`, or
/// `git show <rev>:<path>`): the git equivalent of `yonk outline` and
/// `yonk show`, which an agent uses instead of reading the file.
pub fn git_file_bytes(src: &str) -> u64 {
    src.len() as u64
}

/// The bytes `git grep -n` prints for these hits, one
/// `<path>:<line>:<text>` line each: the git equivalent of a list of
/// callers or mentions. `text` is the matching line (yonk trims it, so the
/// estimate is a little low, never high).
pub fn git_grep_bytes<'a>(hits: impl IntoIterator<Item = (&'a str, usize, &'a str)>) -> u64 {
    hits.into_iter()
        .map(|(path, line, text)| path.len() as u64 + digits(line as u64) + text.len() as u64 + 3)
        .sum()
}

/// One commit as `git log` would print it, for [`git_log_bytes`].
#[derive(Debug, Clone, Copy, Default)]
pub struct LogCommit<'a> {
    /// Number of parents (2 or more prints a `Merge:` line).
    pub parents: usize,
    pub author: &'a str,
    pub email: &'a str,
    pub subject: &'a str,
    /// The message after the subject's blank line (`%b`), possibly empty.
    pub body: &'a str,
    /// `(path, renamed_from)` per changed file, for a `--name-status`
    /// block; empty for none.
    pub files: &'a [(&'a str, Option<&'a str>)],
}

/// The bytes `git log` (default `medium` format, as `git log -n N` prints
/// it) would print for these commits: `commit <sha>`, `Merge:` for a
/// merge, `Author:`, `Date:`, the message indented by 4, and a blank line
/// between commits. A commit with `files` also gets a `--name-status`
/// block, the git equivalent of `yonk log --entities`'s file list. Computed
/// from the fields `yonk log` already read, without running git again.
pub fn git_log_bytes<'a>(commits: impl IntoIterator<Item = LogCommit<'a>>) -> u64 {
    let mut total = 0;
    let mut n = 0u64;
    for c in commits {
        n += 1;
        // `commit <40>`, `Author: <name> <<email>>`, and
        // `Date:   Mon Dec 14 10:00:00 2026 +0000`, each with a newline.
        let mut bytes = 48 + 12 + c.author.len() as u64 + c.email.len() as u64 + 39;
        if c.parents > 1 {
            // `Merge: <7> <7>`
            bytes += 7 + 8 * c.parents as u64;
        }
        // A blank line, then each message line indented by 4, the blank
        // line after the subject included.
        bytes += 1 + indented(c.subject);
        let body = c.body.trim_end();
        if !body.is_empty() {
            bytes += 5 + indented(body);
        }
        if !c.files.is_empty() {
            // A blank line, then `M\t<path>` or `R100\t<from>\t<path>`.
            bytes += 1;
            for (path, from) in c.files {
                bytes += match from {
                    Some(from) => 7 + from.len() as u64 + path.len() as u64,
                    None => 2 + path.len() as u64 + 1,
                };
            }
        }
        total += bytes;
    }
    // A blank line between commits.
    total + n.saturating_sub(1)
}

/// `text`'s lines, each indented by 4 spaces and ending in a newline.
fn indented(text: &str) -> u64 {
    text.lines().map(|l| 4 + l.len() as u64 + 1).sum()
}

/// Stable name of a language in the stats file.
pub fn language_name(lang: Option<Language>) -> &'static str {
    lang.map_or("other", Language::name)
}

/// Stable name of a merge strategy in the stats file.
pub fn strategy_name(s: MergeStrategy) -> &'static str {
    match s {
        MergeStrategy::Trivial => "trivial",
        MergeStrategy::Entity => "entity",
        MergeStrategy::GitIdentical => "git-identical",
        MergeStrategy::Line(r) => match r {
            FallbackReason::UnsupportedLanguage => "line:unsupported-language",
            FallbackReason::TooLarge => "line:too-large",
            FallbackReason::ParseError => "line:parse-error",
            FallbackReason::ParseCancelled => "line:parse-cancelled",
            FallbackReason::InvalidResult(_) => "line:invalid-result",
            FallbackReason::Ambiguous => "line:ambiguous",
            FallbackReason::EntityConflict => "line:entity-conflict",
            FallbackReason::CrossFileConflict => "line:cross-file-conflict",
            FallbackReason::LinesNotKept => "line:lines-not-kept",
        },
    }
}

/// Whether recording is enabled, given the value of [`ENV_DISABLE`].
pub fn enabled(env_value: Option<&str>) -> bool {
    !matches!(
        env_value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("0" | "false" | "off" | "no")
    )
}

/// The stats file for a repo whose common git dir is `git_common_dir`.
pub fn stats_path(git_common_dir: &Path) -> PathBuf {
    git_common_dir.join("yonk").join("stats.jsonl")
}

/// Append one record to `path`, creating its directory if needed.
pub fn append(path: &Path, record: &Record) -> io::Result<()> {
    append_line(path, record)
}

/// Append one view record to `path`, creating its directory if needed.
pub fn append_view(path: &Path, record: &ViewRecord) -> io::Result<()> {
    append_line(path, record)
}

fn append_line<T: Serialize>(path: &Path, record: &T) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut line = serde_json::to_string(record).map_err(io::Error::other)?;
    line.push('\n');
    // One write call per record so concurrent drivers don't interleave lines.
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())
}

/// Find the common git dir without spawning `git` (the merge driver runs
/// thousands of times a day): `$GIT_COMMON_DIR`, else `$GIT_DIR` (following
/// its `commondir` file), else the nearest `.git` above `start`, following
/// worktree `gitdir:` files.
pub fn find_git_common_dir(
    start: &Path,
    git_common_dir: Option<&Path>,
    git_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(d) = git_common_dir.filter(|d| d.is_dir()) {
        return Some(absolute(start, d));
    }
    if let Some(d) = git_dir.filter(|d| d.is_dir()) {
        return Some(follow_commondir(&absolute(start, d)));
    }
    for dir in start.ancestors() {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            return Some(follow_commondir(&dot_git));
        }
        if dot_git.is_file() {
            let text = std::fs::read_to_string(&dot_git).ok()?;
            let gitdir = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?;
            let gitdir = absolute(dir, Path::new(gitdir.trim()));
            return gitdir.is_dir().then(|| follow_commondir(&gitdir));
        }
    }
    None
}

fn absolute(base: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

/// A linked worktree's git dir names the shared dir in its `commondir` file.
fn follow_commondir(git_dir: &Path) -> PathBuf {
    match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(s) if !s.trim().is_empty() => absolute(git_dir, Path::new(s.trim())),
        _ => git_dir.to_path_buf(),
    }
}

/// Counts for one group of merges (a language or a strategy).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Bucket {
    pub merges: u64,
    pub conflicts_avoided: u64,
}

/// Totals over a stats file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Totals {
    /// Merges recorded.
    pub merges: u64,
    /// Merges that ended clean.
    pub clean: u64,
    /// Merges that left conflicts.
    pub conflicted: u64,
    /// Merges a line merge would have conflicted on but yonk merged cleanly.
    pub merges_saved: u64,
    /// Conflict blocks yonk removed compared to a line merge.
    pub conflicts_avoided: u64,
    /// Conflict blocks left for a person or agent to resolve.
    pub conflicts_left: u64,
    /// Lines that did not parse as a record (skipped).
    pub skipped_lines: u64,
    /// Merges that went entity by entity (records with entity counts).
    pub entity_merges: u64,
    /// Entities seen by those merges.
    pub entities: u64,
    /// Entities changed on both sides.
    pub entities_changed_both: u64,
    /// Entities left with a conflict.
    pub entities_conflicted: u64,
    /// Semantic breaks flagged (that a plain git merge would have let
    /// through): semantic check findings and literal keys merged twice.
    pub breaks_caught: u64,
    /// Merges git's line merge would have merged cleanly where yonk kept a
    /// conflict without a semantic finding (an edit against a delete or a
    /// move, overlapping edits git lined up differently). Kept apart from
    /// `breaks_caught`: git's result there hides a conflict but is not
    /// shown broken.
    pub clean_merges_refused: u64,
    /// Merges where yonk's own clean text differed from git's clean text and
    /// git's was taken.
    pub git_text_taken: u64,
    /// Agent-mode views recorded ([`ViewRecord`]).
    pub views: u64,
    /// Bytes those views printed.
    pub view_bytes: u64,
    /// Estimated bytes the equivalent git output would have printed.
    pub view_git_bytes: u64,
    pub by_language: BTreeMap<String, Bucket>,
    pub by_strategy: BTreeMap<String, Bucket>,
}

/// Add a recorded count, stopping at `u64::MAX`: a corrupt or absurd count
/// must not panic or wrap the total, and the result stays order-independent.
fn add_capped(total: &mut u64, n: u64) {
    *total = total.saturating_add(n);
}

impl Totals {
    /// Add one agent-mode view.
    pub fn add_view(&mut self, v: &ViewRecord) {
        self.views += 1;
        add_capped(&mut self.view_bytes, v.bytes);
        add_capped(&mut self.view_git_bytes, v.git_bytes);
    }

    /// Tokens the recorded views saved compared with the equivalent git
    /// output, net over all views (a view longer than git's output counts
    /// against the total), at [`BYTES_PER_TOKEN`].
    pub fn tokens_saved(&self) -> u64 {
        self.view_git_bytes.saturating_sub(self.view_bytes) / BYTES_PER_TOKEN
    }

    /// Add one record.
    pub fn add(&mut self, r: &Record) {
        let avoided = r.avoided() as u64;
        self.merges += 1;
        if r.is_clean() {
            self.clean += 1;
        } else {
            self.conflicted += 1;
        }
        if r.saved() {
            self.merges_saved += 1;
        }
        if let Some(e) = &r.entities {
            self.entity_merges += 1;
            add_capped(&mut self.entities, e.total as u64);
            add_capped(&mut self.entities_changed_both, e.both as u64);
            add_capped(&mut self.entities_conflicted, e.conflicted as u64);
        }
        add_capped(&mut self.breaks_caught, r.breaks as u64);
        self.clean_merges_refused += u64::from(r.refused_clean && r.breaks == 0);
        self.git_text_taken += u64::from(r.git_text_taken && r.is_clean());
        add_capped(&mut self.conflicts_avoided, avoided);
        add_capped(&mut self.conflicts_left, r.conflicts as u64);
        for (map, key) in [
            (&mut self.by_language, &r.language),
            (&mut self.by_strategy, &r.strategy),
        ] {
            let key = if key.is_empty() { "unknown" } else { key };
            let b = map.entry(key.to_owned()).or_default();
            b.merges += 1;
            add_capped(&mut b.conflicts_avoided, avoided);
        }
    }
}

/// Aggregate the contents of a stats file. Blank lines are ignored;
/// malformed lines (a torn write, a future format) are counted in
/// [`Totals::skipped_lines`] and otherwise skipped.
pub fn aggregate(text: &str) -> Totals {
    aggregate_since(text, None)
}

/// A time window for `yonk stats`: the last 7 days, the last 30 days, or
/// everything recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Period {
    Week,
    Month,
    #[default]
    All,
}

impl Period {
    /// Stable name, as accepted by `--period`.
    pub fn name(self) -> &'static str {
        match self {
            Period::Week => "week",
            Period::Month => "month",
            Period::All => "all",
        }
    }

    /// Human label for a card or report header.
    pub fn label(self) -> &'static str {
        match self {
            Period::Week => "this week",
            Period::Month => "this month",
            Period::All => "all time",
        }
    }

    /// The earliest Unix second inside the window ending at `now`, or `None`
    /// for [`Period::All`].
    pub fn since(self, now: u64) -> Option<u64> {
        const DAY: u64 = 24 * 60 * 60;
        match self {
            Period::Week => Some(now.saturating_sub(7 * DAY)),
            Period::Month => Some(now.saturating_sub(30 * DAY)),
            Period::All => None,
        }
    }
}

impl std::str::FromStr for Period {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "week" => Ok(Period::Week),
            "month" => Ok(Period::Month),
            "all" => Ok(Period::All),
            other => Err(format!(
                "unknown period `{other}` (expected week, month or all)"
            )),
        }
    }
}

/// Like [`aggregate`], but only records with `ts >= since` count (all of them
/// when `since` is `None`). Records without a timestamp (`ts` 0) fall outside
/// every bounded window.
pub fn aggregate_since(text: &str, since: Option<u64>) -> Totals {
    let mut t = Totals::default();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        // `max(1)`: `ts` 0 means no timestamp, outside even a window from 0.
        let inside = |ts: u64| since.map_or(true, |s| ts >= s.max(1));
        // Serde would also read a JSON array as a record, field by field.
        if !line.trim_start().starts_with('{') {
            t.skipped_lines += 1;
            continue;
        }
        match serde_json::from_str::<Line>(line) {
            Ok(Line::Merge(r)) => {
                if inside(r.ts) {
                    t.add(&r);
                }
            }
            Ok(Line::View(v)) => {
                if inside(v.ts) {
                    t.add_view(&v);
                }
            }
            Err(_) => t.skipped_lines += 1,
        }
    }
    t
}

/// Up to `n` languages with the most merges (ties broken by conflicts
/// avoided, then name), skipping `other` and `unknown`.
pub fn top_languages(t: &Totals, n: usize) -> Vec<(&str, &Bucket)> {
    let mut v: Vec<(&str, &Bucket)> = t
        .by_language
        .iter()
        .map(|(k, b)| (k.as_str(), b))
        .filter(|(k, _)| !matches!(*k, "other" | "unknown"))
        .collect();
    v.sort_by(|a, b| {
        b.1.merges
            .cmp(&a.1.merges)
            .then(b.1.conflicts_avoided.cmp(&a.1.conflicts_avoided))
            .then(a.0.cmp(b.0))
    });
    v.truncate(n);
    v
}

/// A shields.io static badge, in markdown, showing conflicts avoided.
pub fn badge_markdown(t: &Totals) -> String {
    let n = t.conflicts_avoided;
    let message = format!("{n} conflict{} avoided", if n == 1 { "" } else { "s" });
    let color = if n > 0 { "brightgreen" } else { "lightgrey" };
    format!(
        "[![yonk: {message}](https://img.shields.io/badge/{}-{}-{color})](https://github.com/kaiserarg/yonk)",
        shields_escape("yonk"),
        shields_escape(&message),
    )
}

/// Escape one field of a shields.io static badge path.
fn shields_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '-' => out.push_str("--"),
            '_' => out.push_str("__"),
            ' ' => out.push_str("%20"),
            c if c.is_ascii_alphanumeric() || c == '.' || c == '~' => out.push(c),
            c => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(lang: &str, strategy: &str, conflicts: usize, line_conflicts: usize) -> String {
        format!(
            r#"{{"ts":1,"outcome":"{}","language":"{lang}","strategy":"{strategy}","conflicts":{conflicts},"line_conflicts":{line_conflicts}}}"#,
            if conflicts == 0 { "clean" } else { "conflict" }
        )
    }

    #[test]
    fn aggregates_totals() {
        struct Case {
            name: &'static str,
            lines: Vec<String>,
            merges: u64,
            clean: u64,
            conflicted: u64,
            saved: u64,
            avoided: u64,
            left: u64,
            skipped: u64,
        }
        let cases = [
            Case {
                name: "empty file",
                lines: vec![],
                merges: 0,
                clean: 0,
                conflicted: 0,
                saved: 0,
                avoided: 0,
                left: 0,
                skipped: 0,
            },
            Case {
                name: "entity merge saves a conflicted merge",
                lines: vec![rec("go", "entity", 0, 2)],
                merges: 1,
                clean: 1,
                conflicted: 0,
                saved: 1,
                avoided: 2,
                left: 0,
                skipped: 0,
            },
            Case {
                name: "partial win: fewer conflicts but not clean",
                lines: vec![rec("python", "entity", 1, 3)],
                merges: 1,
                clean: 0,
                conflicted: 1,
                saved: 0,
                avoided: 2,
                left: 1,
                skipped: 0,
            },
            Case {
                name: "line fallback avoids nothing",
                lines: vec![rec("other", "line:unsupported-language", 2, 2)],
                merges: 1,
                clean: 0,
                conflicted: 1,
                saved: 0,
                avoided: 0,
                left: 2,
                skipped: 0,
            },
            Case {
                name: "yonk worse than line never counts negative",
                lines: vec![rec("typescript", "entity", 3, 1)],
                merges: 1,
                clean: 0,
                conflicted: 1,
                saved: 0,
                avoided: 0,
                left: 3,
                skipped: 0,
            },
            Case {
                name: "mixed, with blank and malformed lines",
                lines: vec![
                    rec("go", "trivial", 0, 0),
                    String::new(),
                    "{not json".into(),
                    rec("go", "entity", 0, 1),
                    rec("python", "git-identical", 0, 0),
                    r#"{"ts":1,"outcome":"clean"}"#.into(),
                ],
                merges: 4,
                clean: 4,
                conflicted: 0,
                saved: 1,
                avoided: 1,
                left: 0,
                skipped: 1,
            },
        ];
        for c in cases {
            let t = aggregate(&c.lines.join("\n"));
            let got = (
                t.merges,
                t.clean,
                t.conflicted,
                t.merges_saved,
                t.conflicts_avoided,
                t.conflicts_left,
                t.skipped_lines,
            );
            let want = (
                c.merges,
                c.clean,
                c.conflicted,
                c.saved,
                c.avoided,
                c.left,
                c.skipped,
            );
            assert_eq!(got, want, "{}", c.name);
        }
    }

    #[test]
    fn groups_by_language_and_strategy() {
        let text = [
            rec("go", "entity", 0, 2),
            rec("go", "trivial", 0, 0),
            rec("python", "entity", 0, 1),
            r#"{"outcome":"clean"}"#.to_owned(),
        ]
        .join("\n");
        let t = aggregate(&text);
        let b = |m: &BTreeMap<String, Bucket>, k: &str| {
            m.get(k).map(|b| (b.merges, b.conflicts_avoided))
        };
        assert_eq!(b(&t.by_language, "go"), Some((2, 2)));
        assert_eq!(b(&t.by_language, "python"), Some((1, 1)));
        assert_eq!(b(&t.by_language, "unknown"), Some((1, 0)));
        assert_eq!(b(&t.by_strategy, "entity"), Some((2, 3)));
        assert_eq!(b(&t.by_strategy, "trivial"), Some((1, 0)));
    }

    #[test]
    fn record_round_trips_through_append() {
        let dir = std::env::temp_dir().join(format!("yonk-stats-append-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = stats_path(&dir);
        let r1 = Record::new(5, Some(Language::Go), MergeStrategy::Entity, 0, 2);
        let r2 = Record::new(
            6,
            None,
            MergeStrategy::Line(FallbackReason::UnsupportedLanguage),
            1,
            1,
        );
        append(&path, &r1).unwrap();
        append(&path, &r2).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let back: Vec<Record> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(back, vec![r1, r2]);
        assert_eq!(back[1].outcome, "conflict");
        assert_eq!(back[1].strategy, "line:unsupported-language");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn entity_counts_are_recorded_and_totalled() {
        let e = EntityCounts {
            total: 5,
            ours: 1,
            theirs: 2,
            both: 1,
            conflicted: 0,
        };
        let r =
            Record::new(1, Some(Language::Go), MergeStrategy::Entity, 0, 1).with_entities(Some(e));
        let line = serde_json::to_string(&r).unwrap();
        assert!(
            line.contains(r#""entities":{"total":5,"ours":1,"theirs":2,"both":1,"conflicted":0}"#),
            "{line}"
        );
        assert_eq!(serde_json::from_str::<Record>(&line).unwrap(), r);
        assert!(r.saved());

        // Records without entity counts omit the field, and older lines
        // without it still parse.
        let plain = Record::new(1, None, MergeStrategy::Trivial, 0, 0);
        assert!(!serde_json::to_string(&plain).unwrap().contains("entities"));
        assert_eq!(
            serde_json::from_str::<Record>(&rec("go", "entity", 0, 2))
                .unwrap()
                .entities,
            None
        );

        let conflicted = Record::new(1, Some(Language::Python), MergeStrategy::Entity, 1, 1)
            .with_entities(Some(EntityCounts {
                total: 3,
                both: 2,
                conflicted: 1,
                ..EntityCounts::default()
            }));
        let text = [
            line,
            serde_json::to_string(&conflicted).unwrap(),
            rec("go", "entity", 0, 2),
            rec("other", "line:unsupported-language", 1, 1),
        ]
        .join("\n");
        let t = aggregate(&text);
        assert_eq!(
            (
                t.entity_merges,
                t.entities,
                t.entities_changed_both,
                t.entities_conflicted
            ),
            (2, 8, 3, 1)
        );
        assert_eq!(t.merges_saved, 2);
    }

    #[test]
    fn append_to_unwritable_path_is_an_error_not_a_panic() {
        let dir = std::env::temp_dir().join(format!("yonk-stats-ro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // `yonk` is a file, so `yonk/stats.jsonl` can't be created (even as root).
        std::fs::write(dir.join("yonk"), "").unwrap();
        let r = Record::new(1, None, MergeStrategy::Trivial, 0, 0);
        assert!(append(&stats_path(&dir), &r).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn badge_markdown_escapes_and_pluralizes() {
        let cases = [
            (
                0,
                "yonk-0%20conflicts%20avoided-lightgrey",
                "yonk: 0 conflicts avoided",
            ),
            (
                1,
                "yonk-1%20conflict%20avoided-brightgreen",
                "yonk: 1 conflict avoided",
            ),
            (
                42,
                "yonk-42%20conflicts%20avoided-brightgreen",
                "yonk: 42 conflicts avoided",
            ),
        ];
        for (n, path, alt) in cases {
            let t = Totals {
                conflicts_avoided: n,
                ..Totals::default()
            };
            let md = badge_markdown(&t);
            assert!(md.starts_with(&format!("[![{alt}](")), "{md}");
            assert!(
                md.contains(&format!("https://img.shields.io/badge/{path})")),
                "{md}"
            );
        }
        assert_eq!(shields_escape("a-b_c d/é"), "a--b__c%20d%2F%C3%A9");
    }

    #[test]
    fn period_filters_by_timestamp() {
        const DAY: u64 = 86_400;
        let now = 100 * DAY;
        let at = |ts: u64, line_conflicts: usize| {
            format!(
                r#"{{"ts":{ts},"outcome":"clean","language":"go","strategy":"entity","conflicts":0,"line_conflicts":{line_conflicts}}}"#
            )
        };
        let text = [
            at(now, 1),                                                            // today
            at(now - 6 * DAY, 2),  // inside the week
            at(now - 8 * DAY, 4),  // inside the month only
            at(now - 31 * DAY, 8), // outside both
            r#"{"outcome":"clean","conflicts":0,"line_conflicts":16}"#.to_owned(), // no ts
            "garbage".to_owned(),
        ]
        .join("\n");
        for (p, merges, avoided) in [
            (Period::Week, 2, 3),
            (Period::Month, 3, 7),
            (Period::All, 5, 31),
        ] {
            let t = aggregate_since(&text, p.since(now));
            assert_eq!((t.merges, t.conflicts_avoided), (merges, avoided), "{p:?}");
            assert_eq!(t.skipped_lines, 1, "{p:?}");
        }
        assert_eq!(aggregate(&text), aggregate_since(&text, None));
        assert_eq!(Period::Week.since(10), Some(0));
    }

    #[test]
    fn period_parses() {
        for (s, want) in [
            ("week", Ok(Period::Week)),
            ("Month", Ok(Period::Month)),
            ("all", Ok(Period::All)),
        ] {
            assert_eq!(s.parse::<Period>(), want);
        }
        assert!("year".parse::<Period>().unwrap_err().contains("year"));
        for p in [Period::Week, Period::Month, Period::All] {
            assert_eq!(p.name().parse::<Period>(), Ok(p));
        }
    }

    #[test]
    fn breaks_are_recorded_and_totalled() {
        let r = Record::new(1, Some(Language::Go), MergeStrategy::Entity, 0, 0).with_breaks(2);
        let line = serde_json::to_string(&r).unwrap();
        assert!(line.contains(r#""breaks":2"#), "{line}");
        let plain = Record::new(1, None, MergeStrategy::Trivial, 0, 0);
        assert!(!serde_json::to_string(&plain).unwrap().contains("breaks"));
        let t = aggregate(&[line, rec("go", "entity", 0, 1)].join("\n"));
        assert_eq!(t.breaks_caught, 2);
        assert_eq!(t.clean_merges_refused, 0);
    }

    #[test]
    fn refused_clean_merges_are_recorded_apart_from_breaks() {
        let r = Record::new(1, Some(Language::Python), MergeStrategy::Entity, 1, 0)
            .with_refused_clean(true);
        let line = serde_json::to_string(&r).unwrap();
        assert!(line.contains(r#""refused_clean":true"#), "{line}");
        assert!(!line.contains("breaks"), "{line}");
        // Omitted when false, and old records (without the key) read as false.
        let plain = Record::new(1, None, MergeStrategy::Trivial, 0, 0);
        assert!(!serde_json::to_string(&plain)
            .unwrap()
            .contains("refused_clean"));
        let old = r#"{"outcome":"conflict","language":"go","strategy":"entity","conflicts":1,"line_conflicts":0,"breaks":1}"#;
        let t = aggregate(&[line.as_str(), old].join("\n"));
        assert_eq!((t.breaks_caught, t.clean_merges_refused), (1, 1));
        assert_eq!(t.skipped_lines, 0);
        // A record with both counts its breaks only: a merge is never both.
        let both = Record::new(1, None, MergeStrategy::Entity, 1, 0)
            .with_breaks(1)
            .with_refused_clean(true);
        let t = aggregate(&serde_json::to_string(&both).unwrap());
        assert_eq!((t.breaks_caught, t.clean_merges_refused), (1, 0));
    }

    #[test]
    fn top_languages_ranks_and_skips_other() {
        let text = [
            rec("go", "entity", 0, 1),
            rec("python", "entity", 0, 1),
            rec("python", "entity", 0, 0),
            rec("other", "line:unsupported-language", 0, 0),
            rec("other", "line:unsupported-language", 0, 0),
            rec("other", "line:unsupported-language", 0, 0),
            rec("typescript", "entity", 0, 3),
            rec("rust", "entity", 0, 0),
        ]
        .join("\n");
        let t = aggregate(&text);
        let top: Vec<&str> = top_languages(&t, 3).into_iter().map(|(k, _)| k).collect();
        assert_eq!(top, ["python", "typescript", "go"]);
        assert!(top_languages(&Totals::default(), 3).is_empty());
    }

    /// The estimate against the real `git diff` output recorded next to each
    /// fixture (`crates/yonk-core/tests/fixtures/stats_tokens/<case>/git.diff`, from git
    /// 2.x with default settings).
    #[test]
    fn git_diff_estimate_tracks_real_git_output() {
        macro_rules! case {
            ($dir:literal, $old:expr, $new:expr) => {
                (
                    $dir,
                    include_str!(concat!("../tests/fixtures/stats_tokens/", $dir, "/path")),
                    $old,
                    $new,
                    include_str!(concat!(
                        "../tests/fixtures/stats_tokens/",
                        $dir,
                        "/git.diff"
                    )),
                )
            };
        }
        let cases = [
            case!(
                "go_modify",
                Some(include_str!("../tests/fixtures/stats_tokens/go_modify/old")),
                Some(include_str!("../tests/fixtures/stats_tokens/go_modify/new"))
            ),
            case!(
                "py_add_function",
                Some(include_str!(
                    "../tests/fixtures/stats_tokens/py_add_function/old"
                )),
                Some(include_str!(
                    "../tests/fixtures/stats_tokens/py_add_function/new"
                ))
            ),
            case!(
                "ts_delete_file",
                Some(include_str!(
                    "../tests/fixtures/stats_tokens/ts_delete_file/old"
                )),
                None
            ),
        ];
        for (name, path, old, new, git) in cases {
            let d =
                crate::entity_diff::diff_file(path, old.map(str::as_bytes), new.map(str::as_bytes));
            assert!(d.fallback.is_none(), "{name}: {:?}", d.fallback);
            let est = git_diff_bytes(path, old, new, &d) as f64;
            let real = git.len() as f64;
            assert!(
                (est - real).abs() <= real * 0.25,
                "{name}: estimated {est} bytes, git printed {real}"
            );
        }
    }

    #[test]
    fn git_diff_estimate_edge_cases() {
        use crate::entity_diff::diff_file;
        // Added file: header plus every line once, no context.
        let new = "a\nbb\nccc\n";
        let d = diff_file("notes.txt", None, Some(new.as_bytes()));
        let est = git_diff_bytes("notes.txt", None, Some(new), &d);
        // Real: `git diff --cached` of this new file is 137 bytes.
        assert!((110..=165).contains(&est), "{est}");
        // A binary file: a fixed line, whatever its size.
        let bin = diff_file("x.png", Some(&[0, 159, 146, 150]), Some(&[0, 1]));
        assert_eq!(bin.fallback, Some(Fallback::Binary));
        assert_eq!(git_diff_bytes("x.png", None, None, &bin), 17 + 10 + 60 + 10);
        // No line changed (a mode change): header only, never a panic.
        let same = diff_file("a.go", Some(b"package a\n"), Some(b"package a\n"));
        assert_eq!(
            git_diff_bytes("a.go", Some("package a\n"), Some("package a\n"), &same),
            17 + 8 + 30
        );
        // Text without a final newline, and an empty side.
        let d = diff_file("a.txt", Some(b""), Some(b"x"));
        assert!(git_diff_bytes("a.txt", Some(""), Some("x"), &d) > 0);
        // An unsupported language is one hunk of line changes.
        let (o, n) = ("k: 1\nj: 2\n", "k: 1\nj: 3\n");
        let d = diff_file("c.yaml", Some(o.as_bytes()), Some(n.as_bytes()));
        assert!(d.fallback.is_some());
        assert!(git_diff_bytes("c.yaml", Some(o), Some(n), &d) > 60);
    }

    /// The git-equivalent estimates of `yonk outline`/`show` (the file),
    /// `context` (a grep line per caller) and `log` (default `git log`
    /// format), against output git really prints (bead yonk-6osy).
    #[test]
    fn view_estimates_match_git_output() {
        assert_eq!(git_file_bytes("package a\n\nfunc A() {}\n"), 23);
        assert_eq!(git_file_bytes(""), 0);

        // `git grep -n add`: `a.py:2:b = add(1)` and `src/c.py:10:add(2)`.
        let real = "a.py:2:b = add(1)\nsrc/c.py:10:add(2)\n";
        let hits = [("a.py", 2, "b = add(1)"), ("src/c.py", 10, "add(2)")];
        assert_eq!(git_grep_bytes(hits), real.len() as u64);
        assert_eq!(git_grep_bytes([]), 0);

        // `git log -n 3` of a merge, a commit with a body (git indents its
        // blank lines too) and one with `--name-status`, in git 2.x's
        // format; dates with a two-digit day.
        let real = "\
commit 4e0b8a3d0f0f2d6d1b7c35b8d3a76b1f3c7e2a11
Merge: 1a2b3c4 5d6e7f8
Author: Tester <t@example.com>
Date:   Mon Dec 14 10:00:00 2026 +0000

    Merge branch 'side'

commit 1a2b3c4d0f0f2d6d1b7c35b8d3a76b1f3c7e2a11
Author: Tester <t@example.com>
Date:   Mon Dec 14 09:59:00 2026 +0000

    feat: config loader
\x20\x20\x20\x20
    Reads key = value files.
\x20\x20\x20\x20
    Bead: yonk-1

commit 5d6e7f8d0f0f2d6d1b7c35b8d3a76b1f3c7e2a11
Author: Ann <ann@example.com>
Date:   Mon Dec 14 09:58:00 2026 +0000

    fix: one line

R100\ttests/a.py\ttests/b.py
M\tapp.py
";
        let commit = |parents, author, email, subject, body, files| LogCommit {
            parents,
            author,
            email,
            subject,
            body,
            files,
        };
        let renamed = [("tests/b.py", Some("tests/a.py")), ("app.py", None)];
        let est = git_log_bytes([
            commit(2, "Tester", "t@example.com", "Merge branch 'side'", "", &[]),
            commit(
                1,
                "Tester",
                "t@example.com",
                "feat: config loader",
                "Reads key = value files.\n\nBead: yonk-1\n",
                &[],
            ),
            commit(1, "Ann", "ann@example.com", "fix: one line", "", &renamed),
        ]);
        assert_eq!(est, real.len() as u64);
        assert_eq!(git_log_bytes([]), 0);
        // A commit with odd fields never panics, and still counts its header.
        let odd = git_log_bytes([LogCommit::default()]);
        assert!(odd >= 48, "{odd}");
    }

    #[test]
    fn views_are_recorded_and_totalled_apart_from_merges() {
        let dir = std::env::temp_dir().join(format!("yonk-stats-views-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = stats_path(&dir);
        append(
            &path,
            &Record::new(5, Some(Language::Go), MergeStrategy::Entity, 0, 2),
        )
        .unwrap();
        let v = ViewRecord::new(6, "diff", 120, 4_120);
        append_view(&path, &v).unwrap();
        append_view(&path, &ViewRecord::new(7, "diff:entity", 900, 500)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[1],
            r#"{"ts":6,"view":"diff","bytes":120,"git_bytes":4120}"#
        );
        let t = aggregate(&text);
        // Views are not merges, and merges are not views.
        assert_eq!((t.merges, t.conflicts_avoided, t.skipped_lines), (1, 2, 0));
        assert_eq!((t.views, t.view_bytes, t.view_git_bytes), (2, 1_020, 4_620));
        // Net over views: (4620 - 1020) / 4.
        assert_eq!(t.tokens_saved(), 900);
        // The week window drops old views like old merges.
        let t = aggregate_since(&text, Some(7));
        assert_eq!((t.merges, t.views, t.tokens_saved()), (0, 1, 0));
        // A view line missing a field is malformed, not a merge.
        let t = aggregate(r#"{"ts":1,"view":"diff","bytes":3}"#);
        assert_eq!((t.views, t.merges, t.skipped_lines), (0, 0, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enabled_by_default() {
        for (v, want) in [
            (None, true),
            (Some("1"), true),
            (Some(""), true),
            (Some("0"), false),
            (Some("OFF"), false),
            (Some("false"), false),
        ] {
            assert_eq!(enabled(v), want, "{v:?}");
        }
    }

    #[test]
    fn finds_common_dir_for_repo_and_worktree() {
        let root = std::env::temp_dir().join(format!("yonk-stats-gitdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let main_git = root.join("main/.git");
        let wt_git = main_git.join("worktrees/wt");
        std::fs::create_dir_all(&wt_git).unwrap();
        std::fs::create_dir_all(root.join("main/src/deep")).unwrap();
        std::fs::create_dir_all(root.join("wt/src")).unwrap();
        std::fs::write(
            root.join("wt/.git"),
            format!("gitdir: {}\n", wt_git.display()),
        )
        .unwrap();
        std::fs::write(wt_git.join("commondir"), "../..\n").unwrap();
        let canon = |p: PathBuf| p.canonicalize().unwrap();

        let found = find_git_common_dir(&root.join("main/src/deep"), None, None).unwrap();
        assert_eq!(canon(found), canon(main_git.clone()));
        let found = find_git_common_dir(&root.join("wt/src"), None, None).unwrap();
        assert_eq!(canon(found), canon(main_git.clone()));
        // $GIT_DIR of a worktree follows commondir; $GIT_COMMON_DIR wins.
        let found = find_git_common_dir(&root, None, Some(&wt_git)).unwrap();
        assert_eq!(canon(found), canon(main_git.clone()));
        let found = find_git_common_dir(&root, Some(&wt_git), Some(&main_git)).unwrap();
        assert_eq!(canon(found), canon(wt_git.clone()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn huge_counts_saturate() {
        let max = usize::MAX;
        let counts = EntityCounts {
            total: max,
            ours: max,
            theirs: max,
            both: max,
            conflicted: max,
        };
        let go = Some(Language::Go);
        let saved = Record::new(1, go, MergeStrategy::Entity, 0, max)
            .with_entities(Some(counts))
            .with_breaks(max);
        let left = Record::new(1, go, MergeStrategy::Entity, max, 0);
        let view = ViewRecord::new(1, "diff", u64::MAX, u64::MAX);
        let mut t = Totals::default();
        for _ in 0..2 {
            t.add(&saved);
            t.add(&left);
            t.add_view(&view);
        }
        let cap = u64::MAX;
        assert_eq!((t.merges, t.views), (4, 2));
        assert_eq!((t.conflicts_avoided, t.conflicts_left), (cap, cap));
        assert_eq!((t.entities, t.entities_changed_both), (cap, cap));
        assert_eq!((t.entities_conflicted, t.breaks_caught), (cap, cap));
        assert_eq!((t.view_bytes, t.view_git_bytes), (cap, cap));
        assert_eq!(t.by_language["go"].conflicts_avoided, cap);
        assert_eq!(t.by_strategy["entity"].conflicts_avoided, cap);
        assert_eq!(t.tokens_saved(), 0);
    }

    #[test]
    fn json_arrays_are_not_records() {
        // serde reads a struct from a sequence too; the format is objects.
        let t = aggregate("[1,\"clean\"]\n [1,\"diff\",3,4]\n {\"outcome\":\"clean\"}\n");
        assert_eq!((t.merges, t.views, t.skipped_lines), (1, 0, 2));
    }

    #[test]
    fn no_timestamp_is_outside_a_window_from_zero() {
        let text = "{\"outcome\":\"clean\"}\n{\"view\":\"diff\",\"bytes\":1,\"git_bytes\":9}\n\
                    {\"ts\":1,\"outcome\":\"clean\"}\n";
        let t = aggregate_since(text, Some(0));
        assert_eq!((t.merges, t.views, t.skipped_lines), (1, 0, 0));
        let t = aggregate(text);
        assert_eq!((t.merges, t.views), (2, 1));
    }
}
