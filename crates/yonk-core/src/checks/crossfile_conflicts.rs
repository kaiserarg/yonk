//! Cross-file conflict links (bead yonk-slg.60).
//!
//! git runs the merge driver once per file, so a file can merge cleanly
//! while code it adds calls an entity that conflicts in another file of the
//! same merge. prometheus f6beddd492fd: ours adds a test that calls
//! `setFeatureListOptions` and reads a field that case of it sets; theirs
//! turns that case into a no-op, so `main.go` conflicts inside
//! `setFeatureListOptions`. git conflicts the test file (both sides append a
//! test at the same spot), the entity merge combines both tests cleanly, and
//! the human dropped ours' test when resolving `main.go`: a clean test file
//! that no longer matches the code it tests.
//!
//! The rule: during one merge the driver records the entities each file
//! leaves in conflict ([`RunLog`]). A file whose entity merge is clean, where
//! a side's added lines use the name of an entity that is in conflict in
//! another file of the merge ([`RunLog::conflict_used_by`]), keeps git's conflict when
//! git's line merge conflicts it, and is reported (a finding on stderr)
//! when git's line merge is clean too: never worse than git, never a false
//! clean merge Yonk alone made. git merges files in reverse path order, so a
//! file merged *before* the conflicting one cannot be changed afterwards;
//! for those the log keeps the file's added names ([`RunLog::clean`]) and the
//! later conflict reports the link instead.
//!
//! Only code files take part ([`is_code_path`]): a changelog or doc such as
//! express's `History.md` names entities in prose (`mime`, `express`), which
//! would link it to unrelated conflicts and keep git's conflict for nothing
//! (bead yonk-d6fw).
//!
//! A second rule needs no conflict elsewhere (bead yonk-zerh0): when git's
//! line merge conflicts a file, and a side's new code there calls a method
//! the other side deleted in another file ([`calls_to_deleted_methods`]),
//! git's conflict stays. The driver reads the other files from the merge's
//! commits, so the order git merges files in doesn't matter. The method must
//! be gone from every changed file, and from every unchanged one the caller
//! could reach ([`defines_for`]).
//!
//! Everything here is pure text handling; the driver (`yonk merge`) owns the
//! file under `.git/yonk/` and the merge key.

use super::{
    check_merge, is_definition, mentions, simple_name, strip_dup_suffix, FileVersions, FindingKind,
    MergeSide, MAX_FILE_BYTES,
};
use crate::parse::parse_with_tree;
use crate::{EntityKind, Language};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

/// The record one merge keeps in `.git/yonk/merge-run`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunLog {
    /// Identifies the merge (HEAD plus the merged commits): a log with
    /// another key belongs to an earlier merge and is ignored.
    pub key: String,
    /// `(path, entity name)` of each entity left in conflict.
    pub conflicts: Vec<(String, String)>,
    /// `(path, names its sides added)` of each file Yonk merged cleanly
    /// where git's line merge conflicts: the merges a later conflict could
    /// make false.
    pub clean: Vec<(String, Vec<String>)>,
    /// Each file found linked to a conflict in another file, so
    /// `yonk conflicts` can list it next to that conflict (bead yonk-0hko).
    pub links: Vec<Link>,
    /// `(path, names)` of each JS or TS test file where tests both sides
    /// changed share names ([`shared_test_names`]): the files a later
    /// conflict could give a rival pair (bead yonk-s7emb).
    pub tests: Vec<(String, Vec<String>)>,
    /// `(test file, pair)` of each rival pair found, so `yonk conflicts`
    /// can list it next to the conflict both tests depend on.
    pub rivals: Vec<(String, RivalTests)>,
}

/// A file whose new code uses an entity another file of the merge left in
/// conflict: review it when resolving that conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The linked file, whose sides' new code uses `entity`.
    pub path: String,
    /// The file where `entity` conflicts.
    pub conflict: String,
    /// The conflicted entity's name.
    pub entity: String,
    /// Whether `path` kept git's conflict for it; otherwise it merged
    /// cleanly (with Yonk's entity merge, or as git's line merge does).
    pub kept_conflict: bool,
}

impl RunLog {
    /// Parse a log; `None` when it is not one (then it is replaced).
    /// Lines: `key\t<key>`, `conflict\t<path>\t<name>`,
    /// `clean\t<path>\t<name> <name> ...`,
    /// `link\t<path>\t<conflict path>\t<entity>\t<clean|kept>`,
    /// `tests\t<path>\t<name> <name> ...`,
    /// `rival\t<path>\t<conflict path>\t<entity>\t<block>\t<ours>\t<theirs>`,
    /// with the fields escaped as [`RunLog::render`] does.
    pub fn parse(text: &str) -> Option<RunLog> {
        let mut lines = text.lines();
        let key = lines.next()?.strip_prefix("key\t").map(unescape)?;
        let mut log = RunLog {
            key,
            ..RunLog::default()
        };
        for line in lines {
            let mut parts = line.splitn(3, '\t');
            let (Some(tag), Some(path), Some(rest)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            match tag {
                "conflict" => log.conflicts.push((unescape(path), unescape(rest))),
                "clean" => log.clean.push((
                    unescape(path),
                    rest.split_whitespace().map(str::to_owned).collect(),
                )),
                "link" => {
                    let mut f = rest.splitn(3, '\t');
                    if let (Some(conflict), Some(entity), Some(how)) =
                        (f.next(), f.next(), f.next())
                    {
                        log.links.push(Link {
                            path: unescape(path),
                            conflict: unescape(conflict),
                            entity: unescape(entity),
                            kept_conflict: how == "kept",
                        });
                    }
                }
                "tests" => log.tests.push((
                    unescape(path),
                    rest.split_whitespace().map(str::to_owned).collect(),
                )),
                "rival" => {
                    let mut f = rest.splitn(5, '\t').map(unescape);
                    if let (Some(conflict), Some(entity), Some(block), Some(ours), Some(theirs)) =
                        (f.next(), f.next(), f.next(), f.next(), f.next())
                    {
                        let pair = RivalTests {
                            block,
                            ours,
                            theirs,
                            conflict,
                            entity,
                        };
                        log.rivals.push((unescape(path), pair));
                    }
                }
                _ => {}
            }
        }
        Some(log)
    }

    /// The log as [`RunLog::parse`] reads it. Tabs, newlines and backslashes
    /// in the key, paths, entity names or test titles (git paths can hold
    /// them) are written as `\t`, `\n`, `\r` and `\\`, so a path reads back
    /// as itself and is never taken for another file.
    pub fn render(&self) -> String {
        let mut out = format!("key\t{}\n", escape(&self.key));
        for (path, name) in &self.conflicts {
            out.push_str(&format!("conflict\t{}\t{}\n", escape(path), escape(name)));
        }
        for (path, names) in &self.clean {
            out.push_str(&format!("clean\t{}\t{}\n", escape(path), names.join(" ")));
        }
        for l in &self.links {
            let how = if l.kept_conflict { "kept" } else { "clean" };
            out.push_str(&format!(
                "link\t{}\t{}\t{}\t{how}\n",
                escape(&l.path),
                escape(&l.conflict),
                escape(&l.entity)
            ));
        }
        for (path, names) in &self.tests {
            out.push_str(&format!("tests\t{}\t{}\n", escape(path), names.join(" ")));
        }
        for (path, r) in &self.rivals {
            out.push_str(&format!(
                "rival\t{}\t{}\t{}\t{}\t{}\t{}\n",
                escape(path),
                escape(&r.conflict),
                escape(&r.entity),
                escape(&r.block),
                escape(&r.ours),
                escape(&r.theirs)
            ));
        }
        out
    }

    /// Record `link` unless the log already links the same file to the
    /// same entity of the same conflict; `true` when it was added.
    pub fn add_link(&mut self, link: Link) -> bool {
        let known = self
            .links
            .iter()
            .any(|l| l.path == link.path && l.conflict == link.conflict && l.entity == link.entity);
        if !known {
            self.links.push(link);
        }
        !known
    }

    /// The files linked to a conflict in `conflict` (its path), in the
    /// order they were found.
    pub fn links_to(&self, conflict: &str) -> Vec<&Link> {
        self.links
            .iter()
            .filter(|l| l.conflict == conflict)
            .collect()
    }

    /// Record that the test file `path` holds the rival `pair`, unless the
    /// log already has it; `true` when it was added.
    pub fn add_rival(&mut self, path: &str, pair: RivalTests) -> bool {
        let known = self.rivals.iter().any(|(p, r)| p == path && *r == pair);
        if !known {
            self.rivals.push((path.to_owned(), pair));
        }
        !known
    }

    /// The rival pairs that depend on a conflict in `conflict` (its path),
    /// each with its test file, in the order they were found.
    pub fn rivals_to(&self, conflict: &str) -> Vec<(&str, &RivalTests)> {
        self.rivals
            .iter()
            .filter(|(_, r)| r.conflict == conflict)
            .map(|(p, r)| (p.as_str(), r))
            .collect()
    }

    /// The first entity in conflict in a file other than `path` whose name
    /// `used` holds: `(other path, entity name)`.
    pub fn conflict_used_by(&self, path: &str, used: &BTreeSet<String>) -> Option<(&str, &str)> {
        self.conflicts.iter().find_map(|(p, name)| {
            (p != path && short_name(name).is_some_and(|s| used.contains(s)))
                .then_some((p.as_str(), name.as_str()))
        })
    }

    /// Earlier clean files (other than `path`) whose added names include the
    /// short name of one of `names`: `(clean path, entity name)`.
    pub fn clean_users_of<'a>(
        &'a self,
        path: &str,
        names: &'a [String],
    ) -> Vec<(&'a str, &'a str)> {
        let mut out = Vec::new();
        for (p, added) in &self.clean {
            if p == path {
                continue;
            }
            for name in names {
                if short_name(name).is_some_and(|s| added.iter().any(|a| a == s)) {
                    out.push((p.as_str(), name.as_str()));
                }
            }
        }
        out
    }
}

/// `s` as one field of the log: no tab or line break (see [`RunLog::render`]).
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

/// The text [`escape`] wrote. An escape it never writes (a torn or foreign
/// log) is kept as it is.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            other => {
                out.push('\\');
                out.extend(other);
            }
        }
    }
    out
}

/// Whether the file at `path` is code the cross-file rule links: a file of
/// a language Yonk parses at the entity level ([`crate::Language`]).
/// Changelogs, docs, config and lock files are not, so their prose or keys
/// never link them to a conflicting entity, and their sections never count
/// as conflicted entities another file could use.
pub fn is_code_path(path: &str) -> bool {
    crate::Language::from_path(std::path::Path::new(path)).is_some()
}

/// The name a use of entity `name` spells: its last segment
/// (`flagConfig.setFeatureListOptions` -> `setFeatureListOptions`), without
/// a duplicate's `#n` suffix. `None` for names no code spells (empty, or
/// shorter than three characters, which would match too much).
pub fn short_name(name: &str) -> Option<&str> {
    let name = name.split('#').next().unwrap_or(name);
    let last = name.rsplit(['.', ':', '/']).next().unwrap_or(name).trim();
    (last.chars().count() >= 3 && last.chars().all(is_ident_char)).then_some(last)
}

/// What the text of a file says about its comments and quotes. The callers
/// give no path, so [`Rules::infer`] reads it off the lines. Each rule errs
/// towards counting a name: that keeps git's conflict at worst, while a
/// missed name loses a link.
#[derive(Debug, Clone, Copy, Default)]
struct Rules {
    /// `//` starts a comment (in Python it divides).
    slash_comments: bool,
    /// `'` opens a char literal or a lifetime, not a string.
    rust: bool,
    /// Some backtick string spans lines, so a line may start inside one.
    multi_tick: bool,
    /// The same for `"""` and `'''` strings.
    multi_triple: bool,
}

impl Rules {
    /// One pass over the lines of both texts.
    fn infer(base: &str, side: &str) -> Rules {
        let mut rules = Rules::default();
        let (mut python, mut braces) = (false, false);
        for line in base.lines().chain(side.lines()).map(str::trim) {
            python = python || is_python_line(line);
            braces = braces || line.contains(['{', '}', ';']);
            rules.rust = rules.rust || is_rust_line(line);
            rules.multi_tick = rules.multi_tick || leaves_tick_open(line);
            rules.multi_triple = rules.multi_triple
                || line.matches("\"\"\"").count() % 2 == 1
                || line.matches("'''").count() % 2 == 1;
        }
        rules.slash_comments = braces && !python;
        rules
    }

    /// Whether skipping `text`, a string or a comment, could skip code: it
    /// has a `${`, or a quote that may end a string of an earlier line.
    fn doubtful(self, text: &str) -> bool {
        text.contains("${")
            || (self.multi_tick && text.contains('`'))
            || (self.multi_triple && (text.contains("\"\"\"") || text.contains("'''")))
    }
}

/// A line only Python has: an import without quotes or `;`, or the head of a
/// block that ends with `:`.
fn is_python_line(line: &str) -> bool {
    let code = line.split(" #").next().unwrap_or(line).trim_end();
    if let Some(from) = code.strip_prefix("from ") {
        return from.contains(" import ");
    }
    if let Some(names) = code.strip_prefix("import ") {
        return names
            .chars()
            .all(|c| is_ident_char(c) || matches!(c, '.' | ',' | ' '));
    }
    const HEADS: [&str; 11] = [
        "def ",
        "async def ",
        "class ",
        "if ",
        "elif ",
        "for ",
        "while ",
        "with ",
        "try",
        "except",
        "else",
    ];
    code.ends_with(':') && HEADS.iter().any(|h| code.starts_with(h))
}

/// A line only Rust has: a `fn` or `impl`, `let mut`, an attribute, or a type
/// with a lifetime.
fn is_rust_line(line: &str) -> bool {
    if line.starts_with("let mut ") || line.starts_with("#[") {
        return true;
    }
    let mut item = line;
    if let Some(rest) = item.strip_prefix("pub(") {
        item = rest
            .split_once(')')
            .map_or("", |(_, rest)| rest.trim_start());
    }
    while let Some(rest) = ["pub ", "async ", "const ", "unsafe "]
        .iter()
        .find_map(|p| item.strip_prefix(p))
    {
        item = rest.trim_start();
    }
    let starts = |heads: &[&str]| heads.iter().any(|h| item.starts_with(h));
    // Not `fn = path;`, which is JS.
    let is_fn = item.strip_prefix("fn ").is_some_and(|rest| {
        let after = rest.trim_start_matches(is_ident_char);
        after.len() < rest.len() && after.starts_with(['(', '<'])
    });
    is_fn
        || starts(&["impl ", "impl<"])
        || (starts(&["struct ", "enum ", "trait "]) && item.contains("<'"))
}

/// Whether a backtick string, or a `${` in one, may go on after `line`.
fn leaves_tick_open(line: &str) -> bool {
    if !line.contains('`') {
        return false;
    }
    let (mut odd, mut escaped) = (false, false);
    for b in line.bytes() {
        odd ^= b == b'`' && !escaped;
        escaped = b == b'\\' && !escaped;
    }
    odd || line
        .rsplit_once("${")
        .is_some_and(|(_, rest)| !rest.contains('}'))
}

/// Identifiers in the lines `side` has and `base` lacks (compared trimmed),
/// outside string literals and `//` comments. A rough "added code" that
/// needs no parse: enough to see that a side's new code names an entity.
/// What `//` and quotes mean is inferred from both texts; every
/// name counts on a line that can't be read for sure.
pub fn added_identifiers(base: &str, side: &str) -> BTreeSet<String> {
    let rules = Rules::infer(base, side);
    let old: std::collections::HashSet<&str> = base.lines().map(str::trim).collect();
    let mut out = BTreeSet::new();
    for line in side.lines().map(str::trim) {
        if line.is_empty() || old.contains(line) {
            continue;
        }
        identifiers(line, rules, &mut out);
    }
    out
}

/// The names both sides added ([`added_identifiers`] of each, joined).
pub fn added_by_either(base: &str, ours: &str, theirs: &str) -> BTreeSet<String> {
    let mut used = added_identifiers(base, ours);
    used.extend(added_identifiers(base, theirs));
    used
}

/// The names `side`'s added lines call as a method: `.name(`, `.name?.(`,
/// `.name<T>(` or `.name::<T>(`. A subset of [`added_identifiers`], so a name
/// only in a comment or a string does not count.
pub fn added_calls(base: &str, side: &str) -> BTreeSet<String> {
    let mut names = added_identifiers(base, side);
    if names.is_empty() {
        return names;
    }
    let old: std::collections::HashSet<&str> = base.lines().map(str::trim).collect();
    let mut called = BTreeSet::new();
    for line in side.lines().map(str::trim) {
        if old.contains(line) {
            continue;
        }
        for (dot, _) in line.match_indices('.') {
            let word = &line[dot + 1..];
            let end = word.find(|c| !is_ident_char(c)).unwrap_or(word.len());
            let (name, after) = word.split_at(end);
            if ["(", "?.(", "<", "::<"]
                .iter()
                .any(|p| after.starts_with(p))
            {
                called.insert(name);
            }
        }
    }
    names.retain(|n| called.contains(n.as_str()));
    names
}

/// The names of `names` that `side` spells fewer times than `base` does: a
/// cheap test, without a parse, for what a side may have deleted.
pub fn lost_names(base: &str, side: &str, names: &BTreeSet<String>) -> BTreeSet<String> {
    if base == side || names.is_empty() {
        return BTreeSet::new();
    }
    let (base, side) = without_common_ends(base, side);
    // Most words start like none of the names: no lookup for those.
    let mut starts = [false; 256];
    for first in names.iter().filter_map(|name| name.as_bytes().first()) {
        starts[usize::from(*first)] = true;
    }
    let count = |text: &str| {
        let mut counts = std::collections::HashMap::<String, usize>::new();
        for word in text.split(|c| !is_ident_char(c)) {
            let first = word.as_bytes().first();
            if first.is_some_and(|&b| starts[usize::from(b)]) && names.contains(word) {
                *counts.entry(word.to_owned()).or_default() += 1;
            }
        }
        counts
    };
    let (old, new) = (count(base), count(side));
    old.into_iter()
        .filter(|(name, n)| new.get(name).map_or(true, |m| m < n))
        .map(|(name, _)| name)
        .collect()
}

/// `a` and `b` without the whole lines they both start with, and both end
/// with. In a wide merge most of each file is the same on both sides.
/// Equal bytes can start or stop inside a character, so the texts are only cut
/// right after a line end, right before one, or not at all.
pub(super) fn without_common_ends<'a>(a: &'a str, b: &'a str) -> (&'a str, &'a str) {
    const CHUNK: usize = 64;
    let (x, y) = (a.as_bytes(), b.as_bytes());
    let same = |(x, y): &(&[u8], &[u8])| x == y;
    let chunks = x.chunks_exact(CHUNK).zip(y.chunks_exact(CHUNK));
    let mut at = chunks.take_while(same).count() * CHUNK;
    at += std::iter::zip(&x[at..], &y[at..])
        .take_while(|(x, y)| x == y)
        .count();
    let start = x[..at].iter().rposition(|&c| c == b'\n');
    let start = start.map_or(0, |at| at + 1);
    let (a, b) = (&a[start..], &b[start..]);
    let (x, y) = (a.as_bytes(), b.as_bytes());
    let chunks = x.rchunks_exact(CHUNK).zip(y.rchunks_exact(CHUNK));
    let mut len = chunks.take_while(same).count() * CHUNK;
    let (x, y) = (&x[..x.len() - len], &y[..y.len() - len]);
    len += std::iter::zip(x.iter().rev(), y.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    // The first of these lines may differ in its start.
    let tail = &a.as_bytes()[a.len() - len..];
    let len = tail
        .iter()
        .position(|&c| c == b'\n')
        .map_or(0, |at| len - at);
    (&a[..a.len() - len], &b[..b.len() - len])
}

/// The names of `calls` (called by ours, by theirs) that the other side
/// removed as a method from one of the changed `files` (base, ours, theirs)
/// and defines in none of them: those [`calls_to_deleted_methods`] can
/// report. In a wide merge most names that one side spells less often are
/// methods of a library (`Assert.Equal`) or of several classes (`get`); they
/// end here, before the files that mention them are merged and compared,
/// which takes minutes for hundreds of files. Only versions that may define a
/// name are parsed, and once a file is found that still defines it, no more.
pub fn deleted_methods(
    files: &[(&str, [&str; 3])],
    calls: &[BTreeSet<String>; 2],
) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    // What ours calls theirs may have deleted, and the other way around.
    for (names, side) in calls.iter().zip([2, 1]) {
        // The names no file is known to define after the merge. One that is
        // defined is settled, so no other file is read for it: of thousands
        // of changed files that mention a common name, a few get parsed.
        let mut open: Vec<&String> = names.iter().collect();
        let mut deleted: Vec<&String> = Vec::new();
        let settle = |path: &str, versions: &[&str; 3], open: &mut Vec<&String>| {
            let after = versions[side];
            let kept = defined(path, after)?;
            // A file with a version that can't be read defines nothing for
            // the check.
            let known = |text: &&str| {
                text.len() <= MAX_FILE_BYTES && (*text == after || defined(path, text).is_some())
            };
            if open.iter().any(|name| kept.contains_key(*name)) && versions.iter().all(known) {
                open.retain(|name| !kept.contains_key(*name));
            }
            Some(kept)
        };
        let mut settled = vec![false; files.len()];
        // The files that look like they define a name come first, the short
        // ones before the long. This only sets the order: the answer does not
        // depend on it.
        let mut shortest: Vec<usize> = (0..files.len()).collect();
        shortest.sort_by_key(|&i| files[i].1[side].len());
        let mut tries = vec![0; names.len()];
        for i in shortest {
            let (path, versions) = &files[i];
            let mut parse = false;
            for (name, tries) in names.iter().zip(&mut tries) {
                if *tries < MAX_TRIES && open.contains(&name) && looks_defined(versions[side], name)
                {
                    *tries += 1;
                    parse = true;
                }
            }
            if parse {
                settle(path, versions, &mut open);
                settled[i] = true;
            }
        }
        for ((path, versions), settled) in files.iter().zip(&mut settled) {
            let (base, after) = (versions[0], versions[side]);
            if base == after {
                continue;
            }
            let mut names: Vec<&String> = open
                .iter()
                .copied()
                .filter(|name| !deleted.contains(name) && may_define(base, name))
                .collect();
            if names.is_empty() {
                continue;
            }
            let Some(before) = defined(path, base) else {
                continue;
            };
            names.retain(|name| before.get(*name) == Some(&true));
            if names.is_empty() {
                continue;
            }
            let after = if *settled {
                defined(path, after)
            } else {
                settle(path, versions, &mut open)
            };
            if let Some(after) = after {
                *settled = true;
                let gone = names
                    .into_iter()
                    .filter(|name| after.get(*name) != Some(&true));
                deleted.extend(gone);
            }
        }
        open.retain(|name| deleted.contains(name));
        for ((path, versions), settled) in files.iter().zip(settled) {
            if open.is_empty() {
                break;
            }
            if !settled && open.iter().any(|name| may_define(versions[side], name)) {
                settle(path, versions, &mut open);
            }
        }
        all.extend(open.into_iter().cloned());
    }
    all
}

/// In how many files that look like they define a name [`deleted_methods`]
/// looks for its definition first.
const MAX_TRIES: u8 = 4;

/// Whether `text` seems to define the method `name`: `void name(`, `def
/// name(`, `List<T> name<U>(`. A guess: it misses some and takes some calls
/// for a definition.
fn looks_defined(text: &str, name: &str) -> bool {
    places(text, name).any(|at| {
        let (before, after) = (&text[..at], &text[at + name.len()..]);
        let Some(before) = before.strip_suffix(' ') else {
            return false;
        };
        let word = before.rsplit(|c| !is_ident_char(c)).next().unwrap_or("");
        after.starts_with(['(', '<'])
            && before.ends_with(|c| is_ident_char(c) || matches!(c, '>' | ']' | '?' | ')'))
            && !before.ends_with("=>")
            && !["return", "new", "await", "else", "throw"].contains(&word)
            && !in_line_comment(before)
    })
}

/// The plain names `text` defines, and whether a method has the name; `None`
/// when it does not parse.
fn defined(path: &str, text: &str) -> Option<HashMap<String, bool>> {
    #[cfg(test)]
    wide_tests::PARSES.with(|n| n.set(n.get() + 1));
    let parsed = parse_with_tree(Language::from_path(Path::new(path))?, text).ok()?;
    let mut names = HashMap::new();
    for e in parsed.entities.iter().filter(|e| is_definition(e)) {
        if let Some(name) = simple_name(strip_dup_suffix(&e.name)) {
            *names.entry(name.to_owned()).or_default() |= e.kind == EntityKind::Method;
        }
    }
    Some(names)
}

/// Where `name` is in `text`: `match_indices`, many times as fast.
fn places<'a>(text: &'a str, name: &'a str) -> impl Iterator<Item = usize> + 'a {
    memchr::memmem::find_iter(text.as_bytes(), name)
}

/// Whether one of `names` is a word of `text`.
pub fn mentions_any(text: &str, names: &BTreeSet<String>) -> bool {
    names.iter().any(|name| mentions(text, name))
}

/// Whether `text` mentions `name` other than as the member of something
/// (`x.name(`) or as a type argument, so that it may define it: a test
/// without a parse, `true` when unsure.
fn may_define(text: &str, name: &str) -> bool {
    places(text, name).any(|at| {
        let (before, after) = (&text[..at], &text[at + name.len()..]);
        if before.ends_with(is_ident_char) || after.starts_with(is_ident_char) {
            return false; // Part of a longer name.
        }
        if before.ends_with('.') {
            // `X.prototype.name = ...`. An explicit C# implementation (`void
            // IShape.Area()`) is no method of the plain name ([`defined`]).
            return after.trim_start().starts_with(['=', '/']);
        }
        !after.starts_with(['.', '>']) && !in_line_comment(before)
    })
}

/// What ends a line in one of the languages: C# and JavaScript have more than
/// `\n` and `\r`. All of them are white space.
const LINE_ENDS: [char; 5] = ['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'];

/// Whether the end of `before` is surely in a comment: its last line starts
/// with `//`, and nothing on it can end a comment or a string that an earlier
/// line opened. Many mentions of a common word are in a file's licence and
/// docs.
fn in_line_comment(before: &str) -> bool {
    let line = &before[before.rfind(LINE_ENDS).unwrap_or(0)..];
    line.trim_start().starts_with("//") && !line.contains(['"', '\'', '`']) && !line.contains("*/")
}

/// The languages whose files can call each other's methods, as `lang` sees
/// it: TypeScript, TSX and JavaScript are one family.
pub fn family(lang: Language) -> Vec<Language> {
    let ecma = [Language::TypeScript, Language::Tsx, Language::JavaScript];
    if ecma.contains(&lang) {
        ecma.to_vec()
    } else {
        vec![lang]
    }
}

/// A call one side added to a method the other side deleted in another file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeletedCall {
    /// The method's plain name.
    pub name: String,
    /// The path of the file it was deleted from.
    pub file: String,
    /// The side that deleted it.
    pub side: MergeSide,
}

/// The calls in `caller`'s merged text that one side added, to a method the
/// other side deleted in one of `others`, where none of these files defines
/// the name after the merge.
pub fn calls_to_deleted_methods(
    caller: &FileVersions,
    others: &[FileVersions],
) -> Vec<DeletedCall> {
    let mut files = vec![*caller];
    files.extend_from_slice(others);
    let mut out = Vec::new();
    for finding in check_merge(&files) {
        let (FindingKind::BrokenReference, Some(side)) = (finding.kind, finding.side) else {
            continue;
        };
        if finding.path.as_deref() != Some(caller.path) {
            continue;
        }
        let added = match side {
            MergeSide::Ours => added_calls(caller.base, caller.theirs),
            MergeSide::Theirs => added_calls(caller.base, caller.ours),
        };
        if !added.contains(&finding.symbol) {
            continue;
        }
        let from = others.iter().find(|f| {
            let after = match side {
                MergeSide::Ours => f.ours,
                MergeSide::Theirs => f.theirs,
            };
            has_method(f.path, f.base, &finding.symbol) == Some(true)
                && has_method(f.path, after, &finding.symbol) == Some(false)
        });
        if let Some(f) = from {
            let call = DeletedCall {
                name: finding.symbol,
                file: f.path.to_owned(),
                side,
            };
            if !out.contains(&call) {
                out.push(call);
            }
        }
    }
    out
}

/// Whether `text` defines a method `name`; `None` when it does not parse.
fn has_method(path: &str, text: &str, name: &str) -> Option<bool> {
    let parsed = parse_with_tree(Language::from_path(Path::new(path))?, text).ok()?;
    Some(parsed.entities.iter().any(|e| {
        e.kind == EntityKind::Method && simple_name(strip_dup_suffix(&e.name)) == Some(name)
    }))
}

/// Whether the unchanged file at `path` may define the `name` a call in one
/// of `readers` means: it has a method of a class (or other owner) that a
/// reader names, or a plain definition in a module a reader names
/// (`util.name()`). Another class's method of the same name does not count.
/// `true` as well for a file that can't be read as code: unknown.
pub fn defines_for(name: &str, path: &str, text: &str, readers: &[&str]) -> bool {
    // A file that only calls it (`x.name()`) is not worth a parse.
    let bare = text.match_indices(name).any(|(i, _)| {
        let word = |c: Option<char>| c.is_some_and(is_ident_char);
        let before = text[..i].chars().next_back();
        !word(before) && before != Some('.') && !word(text[i + name.len()..].chars().next())
    });
    if !bare {
        return false;
    }
    let Some(lang) = Language::from_path(Path::new(path)) else {
        return true;
    };
    let Ok(parsed) = parse_with_tree(lang, text) else {
        return true;
    };
    let named = |owner: &str| {
        owner
            .split(|c| !is_ident_char(c))
            .filter(|w| !matches!(*w, "" | "impl" | "for" | "dyn"))
            .any(|w| readers.iter().any(|r| mentions(r, w)))
    };
    parsed
        .entities
        .iter()
        .filter(|e| is_definition(e))
        .any(|e| {
            let full = strip_dup_suffix(&e.name);
            if simple_name(full) != Some(name) {
                return false;
            }
            match full.rsplit_once('.') {
                Some((owner, _)) => named(owner.rsplit('.').next().unwrap_or(owner)),
                None => named(module_name(lang, path)),
            }
        })
}

/// The name code calls the module at `path` by: its directory in Go and for
/// an index file, else its file name without the extension.
fn module_name(lang: Language, path: &str) -> &str {
    let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = file.split('.').next().unwrap_or(file);
    if lang == Language::Go || matches!(stem, "index" | "__init__" | "mod") {
        dir.rsplit('/').next().unwrap_or(dir)
    } else {
        stem
    }
}

fn is_ident_char(c: char) -> bool {
    c == '_' || c == '$' || c.is_alphanumeric()
}

/// Push the identifiers of one line, skipping quoted strings and a `//`
/// comment, but not the code in a template literal's `${...}`. Identifiers
/// start with a letter, `_` or `$`. A quote the line never closes (an
/// apostrophe in JSX text, the end of a multi-line string) is punctuation:
/// skipping the rest of the line would miss the names after it. When the line
/// can't be read for sure, push every name on it.
fn identifiers(line: &str, rules: Rules, out: &mut BTreeSet<String>) {
    // `out` is a set, so the names a doubtful scan already found do no harm.
    if scan(line, rules, out).is_none() {
        all_names(line, out);
    }
}

/// Every name in `text`, quoted, commented out or not.
fn all_names(text: &str, out: &mut BTreeSet<String>) {
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        if let Some((end, is_name)) = word_end(text, at) {
            if is_name {
                out.insert(text[at..end].to_owned());
            }
            at = end;
        } else {
            at += c.len_utf8();
        }
    }
}

/// The end of the word that starts at `at`, and whether it is an identifier
/// or a number literal (`0x1f`, `1e9`). The `$` of a `${` is in no word.
fn word_end(line: &str, at: usize) -> Option<(usize, bool)> {
    let word = &line[at..];
    let len = word
        .char_indices()
        .find(|&(i, c)| !is_ident_char(c) || (c == '$' && word[i + 1..].starts_with('{')))
        .map_or(word.len(), |(i, _)| i);
    let first = word[..len].chars().next()?;
    let is_name = first == '_' || first == '$' || first.is_alphabetic();
    (is_name || first.is_ascii_digit()).then_some((at + len, is_name))
}

/// What the code before a `/` is, which tells a division from a regex.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Before {
    /// An operand: `/` divides it.
    Value,
    /// A `)` or `}`: it ends an operand, or `if (x)` or a block.
    Close,
    /// Anything else: `/` opens a regex.
    Operator,
}

/// Words a value follows, so a `/` after them opens a regex.
const VALUE_FOLLOWS: [&str; 13] = [
    "return", "typeof", "case", "in", "of", "do", "else", "void", "delete", "throw", "new",
    "await", "yield",
];

/// The kinds of quotes; a kind's index is its bit in the sets of [`scan`].
const QUOTES: [&str; 5] = ["\"\"\"", "'''", "\"", "'", "`"];

/// The work of [`identifiers`]; `None` when the line can't be read for sure.
/// Linear: text is scanned again only for a quote that never closes, once per
/// kind of quote.
fn scan(line: &str, rules: Rules, out: &mut BTreeSet<String>) -> Option<()> {
    let has_hole = line.contains("${");
    // Kinds of quotes that delimited a skipped string, or found to be unclosed.
    let (mut skipped, mut unclosed) = (0u8, 0u8);
    // The depth of braces in each `${` that is open.
    let mut holes: Vec<usize> = Vec::new();
    let mut before = Before::Operator;
    let mut at = 0;
    while let Some(c) = line[at..].chars().next() {
        let start = at;
        if let Some((end, is_name)) = word_end(line, start) {
            let word = &line[start..end];
            before = Before::Value;
            if is_name {
                out.insert(word.to_owned());
                if VALUE_FOLLOWS.contains(&word) {
                    before = Before::Operator;
                }
            }
            at = end;
            continue;
        }
        at += c.len_utf8();
        match c {
            // `${` outside a template: the line starts inside one.
            '$' => return None,
            '`' if has_hole => {
                if rules.multi_tick {
                    return None;
                }
                before = template_text(line, &mut at, &mut holes)?;
            }
            '}' if holes.last() == Some(&0) => {
                holes.pop();
                before = template_text(line, &mut at, &mut holes)?;
            }
            '{' | '}' => {
                if let Some(depth) = holes.last_mut() {
                    // Not 0 for a `}`: that ended the hole above.
                    *depth = if c == '{' { *depth + 1 } else { *depth - 1 };
                }
                before = if c == '{' {
                    Before::Operator
                } else {
                    Before::Close
                };
            }
            ')' => before = Before::Close,
            ']' => before = Before::Value,
            '\'' if rules.rust => {
                if let Some(end) = char_literal_end(line, at) {
                    at = end;
                    before = Before::Value;
                } else if line[at..]
                    .split_once('\'')
                    .is_some_and(|(text, _)| text.contains(['"', '`']))
                {
                    // A string after all, when the file is not Rust.
                    return None;
                }
            }
            '"' | '\'' | '`' => {
                let rest = &line[start..];
                let Some(kind) = QUOTES.iter().position(|q| rest.starts_with(q)) else {
                    continue;
                };
                let (quote, bit) = (QUOTES[kind], 1u8 << kind);
                at = start + quote.len();
                let end = if unclosed & bit == 0 {
                    closing(line, at, quote)
                } else {
                    None
                };
                if let Some(end) = end {
                    let own_doubt = match quote {
                        "`" => rules.multi_tick,
                        "\"" | "'" => false,
                        _ => rules.multi_triple,
                    };
                    if own_doubt || rules.doubtful(&line[at..end]) {
                        return None;
                    }
                    skipped |= bit;
                    at = end + quote.len();
                    before = Before::Value;
                } else {
                    // After a string with the same quote, that one may have
                    // been the code between two strings.
                    if skipped & bit != 0 || !holes.is_empty() {
                        return None;
                    }
                    unclosed |= bit;
                    before = Before::Operator;
                }
            }
            '/' if !holes.is_empty() => return None,
            '/' if line[at..].starts_with('/') => {
                if rules.slash_comments {
                    return (!rules.doubtful(&line[at..])).then_some(());
                }
                at += 1;
                before = Before::Operator;
            }
            '/' => {
                let next = line[at..].chars().next();
                // `/*`, `*/`, `</p>` and `<br/>` are no regex.
                let regex = !matches!(next, Some('*' | '>'))
                    && !line[..start].ends_with(['<', '*'])
                    && match before {
                        Before::Value => false,
                        Before::Close => !next.is_some_and(char::is_whitespace),
                        Before::Operator => true,
                    };
                before = Before::Operator;
                if regex {
                    if let Some(end) = regex_end(line, at) {
                        let body = &line[at..end];
                        if body.contains(['"', '\'', '`']) {
                            return None;
                        }
                        all_names(body, out);
                        at = end + 1;
                        before = Before::Value;
                    } else if line[at..].contains('/') {
                        return None;
                    }
                }
            }
            c if c.is_whitespace() => {}
            _ => before = Before::Operator,
        }
    }
    holes.is_empty().then_some(())
}

/// Move `at` past template text, to the code after its next `${` (a new hole)
/// or after its closing backtick; `None` when the line has neither.
fn template_text(line: &str, at: &mut usize, holes: &mut Vec<usize>) -> Option<Before> {
    let mut chars = line[*at..].char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '`' => {
                *at += i + 1;
                return Some(Before::Value);
            }
            '$' if chars.as_str().starts_with('{') => {
                *at += i + 2;
                holes.push(0);
                return Some(Before::Operator);
            }
            _ => {}
        }
    }
    None
}

/// Where the string that starts at `at` has its closing `quote`, honouring
/// backslash escapes.
fn closing(line: &str, at: usize, quote: &str) -> Option<usize> {
    let mut chars = line[at..].char_indices();
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if line[at + i..].starts_with(quote) {
            return Some(at + i);
        }
    }
    None
}

/// The end of the Rust char literal whose quote opens before `at` (`'x'`,
/// `'\''`, `'\u{1F980}'`); `None` for a lifetime.
fn char_literal_end(line: &str, at: usize) -> Option<usize> {
    let mut chars = line[at..].char_indices();
    let (_, first) = chars.next()?;
    let more = if first == '\\' {
        chars.next()?;
        10
    } else {
        0
    };
    chars
        .take(more + 1)
        .find(|&(_, c)| c == '\'')
        .map(|(i, _)| at + i + 1)
}

/// Where the regex literal that starts at `at` has its closing `/`: not an
/// escaped one, nor one in a `[...]` class.
fn regex_end(line: &str, at: usize) -> Option<usize> {
    let mut in_class = false;
    let mut chars = line[at..].char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '[' => in_class = true,
            ']' => in_class = false,
            '/' if !in_class => return Some(at + i),
            _ => {}
        }
    }
    None
}

/// Two tests whose added lines use the same conflicted entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RivalTests {
    pub block: String,
    pub ours: String,
    pub theirs: String,
    pub conflict: String,
    pub entity: String,
}

impl RivalTests {
    /// Describe the pair for review alongside the implementation conflict.
    pub fn message(&self, path: &str) -> String {
        format!("{path}: ours adds test `{}` and theirs adds test `{}` in `{}`; both use `{}`, which conflicts in {}: review them together",
            self.ours, self.theirs, self.block, self.entity, self.conflict)
    }
}

impl RunLog {
    /// Find the first rival pair in source order, independent of how the test file merged.
    pub fn rival_tests(
        &self,
        path: &str,
        base: &str,
        ours: &str,
        theirs: &str,
    ) -> Option<RivalTests> {
        if self.conflicts.is_empty() {
            return None;
        }
        self.first_rival(path, &test_sides(path, base, ours, theirs)?)
    }

    /// [`RunLog::rival_tests`] on the tests of each side.
    fn first_rival(&self, path: &str, [ours, theirs]: &[Vec<SideTest>; 2]) -> Option<RivalTests> {
        for a in ours {
            for b in theirs {
                if a.block != b.block || (a.title == b.title && a.lines == b.lines) {
                    continue;
                }
                let used = a.ids.intersection(&b.ids).cloned().collect();
                if let Some((file, entity)) = self.conflict_used_by(path, &used) {
                    return Some(RivalTests {
                        block: a.block.into(),
                        ours: a.title.into(),
                        theirs: b.title.into(),
                        conflict: file.into(),
                        entity: entity.into(),
                    });
                }
            }
        }
        None
    }

    /// The first rival pair for each other file in conflict:
    /// [`RunLog::rival_tests`] returns one pair whatever the number of
    /// files, but each conflict wants its own listed next to it. A
    /// conflicted assignment counts by its target ([`RunLog::rival_view`]).
    pub fn rival_tests_by_conflict(
        &self,
        path: &str,
        base: &str,
        ours: &str,
        theirs: &str,
    ) -> Vec<RivalTests> {
        if self.conflicts.is_empty() {
            return Vec::new();
        }
        let Some(sides) = test_sides(path, base, ours, theirs) else {
            return Vec::new();
        };
        let files: BTreeSet<&str> = self
            .conflicts
            .iter()
            .map(|(p, _)| p.as_str())
            .filter(|p| *p != path)
            .collect();
        files
            .into_iter()
            .filter_map(|file| self.rival_view(file).first_rival(path, &sides))
            .collect()
    }

    /// A log that holds only the conflicts of the file at `path`, for
    /// [`RunLog::rival_tests`]. A JS or TS assignment statement goes by its
    /// target (`res.clearCookie = function ...` is the entity
    /// `res.clearCookie =`), or no test could name it. Only the rival report
    /// reads names so: [`short_name`] decides which files keep git's
    /// conflict, and still takes no assignment.
    pub fn rival_view(&self, path: &str) -> RunLog {
        RunLog {
            conflicts: self
                .conflicts
                .iter()
                .filter(|(p, _)| p == path)
                .map(|(p, name)| (p.clone(), assigned(name).to_owned()))
                .collect(),
            ..RunLog::default()
        }
    }
}

/// The target of an assignment statement's name (`exports.x =`, `n +=`);
/// any other name as it is.
fn assigned(name: &str) -> &str {
    match name.split('#').next().and_then(|n| n.rsplit_once(' ')) {
        Some((target, op)) if op.ends_with('=') && !target.contains('(') => target,
        _ => name,
    }
}

/// The names that tests changed by ours and tests changed by theirs both
/// use: a later conflict in one of them can make a rival pair of the test
/// file at `path`. Empty for a file that is not JS or TS.
pub fn shared_test_names(path: &str, base: &str, ours: &str, theirs: &str) -> Vec<String> {
    let Some(sides) = test_sides(path, base, ours, theirs) else {
        return Vec::new();
    };
    let [ours, theirs] = sides.map(|tests| {
        tests
            .into_iter()
            .flat_map(|t| t.ids)
            .collect::<BTreeSet<_>>()
    });
    ours.intersection(&theirs).cloned().collect()
}

/// The tests with added lines on each side of a JS or TS file; `None` for
/// another language, or when the sides are the same.
fn test_sides<'a>(
    path: &str,
    base: &str,
    ours: &'a str,
    theirs: &'a str,
) -> Option<[Vec<SideTest<'a>>; 2]> {
    use crate::Language;
    if ours == theirs
        || !matches!(
            Language::from_path(std::path::Path::new(path)),
            Some(Language::JavaScript | Language::TypeScript | Language::Tsx)
        )
    {
        return None;
    }
    let old = base.lines().map(str::trim).collect();
    // The path says JS or TS, whatever its strings hold.
    let rules = |side: &str| Rules {
        slash_comments: true,
        rust: false,
        ..Rules::infer(base, side)
    };
    Some([ours, theirs].map(|side| side_tests(&old, side, rules(side))))
}

struct SideTest<'a> {
    block: &'a str,
    title: &'a str,
    // Literal-only edits can have identical identifiers.
    lines: Vec<&'a str>,
    ids: BTreeSet<String>,
}

fn side_tests<'a>(
    old: &std::collections::HashSet<&str>,
    side: &'a str,
    rules: Rules,
) -> Vec<SideTest<'a>> {
    let mut tests = Vec::new();
    let mut block = None;
    let mut current: Option<&mut SideTest> = None;
    let mut test_indent = 0;
    for raw in side.lines() {
        let line = raw.trim();
        if let Some(call) = ["describe(", "context(", "suite("]
            .into_iter()
            .find_map(|p| line.strip_prefix(p))
        {
            block = call_title(call);
            current = None;
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        let declaration = line
            .strip_prefix("it(")
            .or_else(|| line.strip_prefix("test("));
        if let Some(call) = declaration {
            current = None;
            if let Some((block, title)) = block.zip(call_title(call)) {
                tests.push(SideTest {
                    block,
                    title,
                    lines: Vec::new(),
                    ids: BTreeSet::new(),
                });
                current = tests.last_mut();
                test_indent = indent;
            }
        }
        let Some(test) = current.as_mut() else {
            continue;
        };
        if !line.is_empty() && !old.contains(line) {
            test.lines.push(line);
            identifiers(line, rules, &mut test.ids);
        }
        // A deeper closing line can belong to a nested callback.
        let inline = declaration.is_some() && line.trim_end_matches(';').ends_with(')');
        if inline || (indent <= test_indent && line.starts_with("})")) {
            current = None;
        }
    }
    tests.retain(|test| !test.ids.is_empty());
    tests
}

fn call_title(args: &str) -> Option<&str> {
    let mut chars = args.trim_start().chars();
    let quote = chars.next()?;
    if !matches!(quote, '\'' | '"' | '`') {
        return None;
    }
    let title = chars.as_str();
    let mut chars = title.char_indices();
    while let Some((i, c)) = chars.next() {
        if c == quote {
            return title.get(..i);
        }
        if c == '\\' {
            chars.next();
        }
    }
    None
}

#[cfg(test)]
mod wide_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn added_calls_are_method_calls_in_added_code() {
        for (line, want) in [
            ("this.registry.unregister(id);", &["unregister"][..]),
            ("a?.drop?.(id);", &["drop"]),
            ("a.make<Foo>(id).then(b);", &["make", "then"]),
            ("a.collect::<Vec<_>>();", &["collect"]),
            ("é.größe(\"ü.nope(\");", &["größe"]),
            ("a.field = unregister(id);", &[]),
            ("log('a.unregister(id)'); // a.unregister(id)", &[]),
            ("kept.call();", &[]),
            ("a.", &[]),
        ] {
            let base = "function f() {\n  kept.call();\n}\n";
            let side = format!("{base}function g() {{\n  {line}\n}}\n");
            assert_eq!(added_calls(base, &side), set(want), "{line}");
        }
    }

    #[test]
    fn lost_names_are_spelled_less_often() {
        let names = set(&["drop", "keep", "more"]);
        let lost = lost_names("drop keep drop more", "drop keep more more dropped", &names);
        assert_eq!(lost, set(&["drop"]));
        assert_eq!(lost_names("drop", "", &names), set(&["drop"]));
        assert_eq!(lost_names("drop", "drop", &names), set(&[]));
    }

    #[test]
    fn only_methods_the_other_side_removed_are_deleted() {
        let reg = "class R {\n  drop(id) {}\n  keep() {}\n}\n";
        let without = "class R {\n  keep() {}\n}\n";
        let calls = "class R {\n  f() { this.x.drop(); }\n}\n";
        let fewer = "class R {\n  f() {}\n}\n";
        let broken = "class { drop( {{{\n";
        let shape = "class R {\n  public void drop(int id) { }\n  void keep() { }\n}\n";
        let shape_without = "class R {\n  void keep() { }\n}\n";
        for (path, base, side, want) in [
            ("r.ts", reg, without, true),
            ("r.ts", reg, "", true),
            // A library's method, called less often.
            ("r.ts", calls, fewer, false),
            ("r.ts", reg, reg, false),
            ("r.ts", without, reg, false),
            // Unknown: one version does not parse.
            ("r.ts", reg, broken, false),
            ("r.ts", broken, without, false),
            // A function is no method.
            ("r.ts", "function drop() {}\n", "", false),
            ("r.cs", shape, shape_without, true),
        ] {
            let none = set(&[]);
            let names = set(&["drop", "keep"]);
            let want = if want { set(&["drop"]) } else { set(&[]) };
            // `keep` goes with a whole file that is deleted.
            let found = |versions, calls: &[BTreeSet<String>; 2]| {
                let mut found = deleted_methods(&[(path, versions)], calls);
                if side.is_empty() {
                    found.remove("keep");
                }
                found
            };
            let (by_ours, by_theirs) = ([names.clone(), none.clone()], [none.clone(), names]);
            let case = format!("{path}: {base} -> {side}");
            assert_eq!(found([base, side, base], &by_theirs), want, "{case}");
            assert_eq!(found([base, base, side], &by_ours), want, "{case}");
            // The side that deleted it made the call: its own business.
            assert_eq!(found([base, side, base], &by_ours), none, "{case}");
        }
    }

    #[test]
    fn a_name_still_defined_in_a_changed_file_is_not_deleted() {
        let reg = "class R {\n  drop(id) {}\n}\n";
        let gone = ("r.ts", [reg, "", reg]);
        let calls = [set(&[]), set(&["drop"])];
        for (base, ours, theirs, want) in [
            ("", reg, "", false),
            ("", "export const drop = 1;\n", "", false),
            // Only the side that deleted it counts.
            ("", "", reg, true),
            ("", "f(this.r.drop());\n", "", true),
            // Unknown: one version does not parse.
            ("class { drop( {{{\n", reg, reg, true),
        ] {
            let found = deleted_methods(&[gone, ("q.ts", [base, ours, theirs])], &calls);
            assert_eq!(!found.is_empty(), want, "{base} -> {ours}, {theirs}");
        }
        assert!(mentions_any("a drop.", &calls[1]) && !mentions_any("a droplet", &calls[1]));
    }

    #[test]
    fn the_check_reports_only_deleted_methods() {
        // Every way two other files can define, call and lose `drop`.
        let texts = [
            "",
            "class R {\n  drop(id) {}\n}\n",
            "class R {\n  f() { this.x.drop(1); }\n}\n",
            "export function drop(id) {}\n",
        ];
        let base = "class S {\n  a() {}\n}\n";
        let calls = "class S {\n  a() {}\n  b() { this.r.drop(1); }\n}\n";
        let caller = FileVersions {
            path: "s.ts",
            base,
            ours: base,
            theirs: calls,
            merged: calls,
        };
        let pick = |n: usize| [n % 4, n / 4 % 4, n / 16].map(|i| texts[i]);
        let mut reported = 0;
        for (one, two) in (0..64).flat_map(|a| (0..64).map(move |b| (a, b))) {
            let files = [("p.ts", pick(one)), ("q.ts", pick(two))];
            let others = files.map(|(path, [base, ours, theirs])| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged: if ours == base { theirs } else { ours },
            });
            if calls_to_deleted_methods(&caller, &others).is_empty() {
                continue;
            }
            reported += 1;
            let deleted = deleted_methods(&files, &[set(&[]), set(&["drop"])]);
            assert_eq!(deleted, set(&["drop"]), "{files:?}");
        }
        assert!(reported > 100, "{reported}");
    }

    #[test]
    fn a_text_that_defines_a_method_may_define_it() {
        for (path, text) in [
            ("a.ts", "class A {\n  drop() {}\n}\n"),
            ("a.ts", "class A {\n  drop<T>(t: T) {}\n}\n"),
            ("a.ts", "class A {\n  'drop'() {}\n}\n"),
            ("a.py", "class A:\n    def drop(self): pass\n"),
            ("a.go", "package a\n\nfunc (a *A) drop() {}\n"),
            ("a.rs", "impl A {\n    fn drop(&self) {}\n}\n"),
            ("A.java", "class A {\n  void drop() {}\n}\n"),
            ("a.cs", "class A {\n  int drop => 1;\n}\n"),
        ] {
            assert_eq!(
                defined(path, text).unwrap().get("drop"),
                Some(&true),
                "{text}"
            );
            assert!(may_define(text, "drop"), "{text}");
        }
        for (text, want) in [
            ("A.prototype.drop = function () {};", true),
            ("if (a) b.c.drop<T>(x);", false),
            (
                "f(a.drop, a.dropped, backdrop, drop.x, new Map<A, drop>())",
                false,
            ),
            ("a\n  .drop();", false),
            ("", false),
        ] {
            assert_eq!(may_define(text, "drop"), want, "{text}");
        }
        // Nor does one that only implements an interface's.
        let explicit = "class A : I {\n  void I.drop() { }\n}\n";
        assert!(!defined("a.cs", explicit).unwrap().contains_key("drop"));
    }

    #[test]
    fn families_join_the_script_languages() {
        assert!(family(Language::Tsx).contains(&Language::JavaScript));
        assert_eq!(family(Language::Go), [Language::Go]);
    }

    #[test]
    fn a_call_to_a_method_deleted_elsewhere_is_found_in_both_directions() {
        const BASE: &str = "class S {\n  a() {}\n}\n";
        const CALLS: &str = "class S {\n  a() {}\n  b() { this.r.drop(1); }\n}\n";
        const REG: &str = "class R {\n  add() {}\n  drop(id) {}\n}\n";
        const REG_WITHOUT: &str = "class R {\n  add() {}\n}\n";
        const MOVED: &str = "class Q {\n  drop(id) {}\n}\n";
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            // `removed` is the deleting side's text, `other` the calling side's.
            let file = |path, base, removed, other, merged| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (removed, other),
                    MergeSide::Theirs => (other, removed),
                };
                FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                }
            };
            let caller = file("s.ts", BASE, BASE, CALLS, CALLS);
            let gone = file("r.js", REG, REG_WITHOUT, REG, REG_WITHOUT);
            let want = DeletedCall {
                name: "drop".into(),
                file: "r.js".into(),
                side,
            };
            assert_eq!(calls_to_deleted_methods(&caller, &[gone]), [want]);
            // Still defined in another changed file.
            let moved = file("q.ts", "", MOVED, "", MOVED);
            assert_eq!(calls_to_deleted_methods(&caller, &[gone, moved]), []);
            // The side that deleted it made the call: its own business.
            let own = file("s.ts", BASE, CALLS, BASE, CALLS);
            assert_eq!(calls_to_deleted_methods(&own, &[gone]), []);
            // A deleted function is not a method.
            let function = "export function drop(id) {}\n";
            let function = file("r.js", function, "", function, "");
            assert_eq!(calls_to_deleted_methods(&caller, &[function]), []);
        }
    }

    #[test]
    fn only_a_reachable_definition_counts_as_still_defined() {
        let caller = "import * as util from './util';\nclass S { r: Reg; }\n";
        for (path, text, want) in [
            ("a.ts", "class Reg {\n  drop() {}\n}\n", true),
            ("a.ts", "class Registry {\n  drop() {}\n}\n", false),
            ("a.ts", "class Reg {\n  f() { this.x.drop(); }\n}\n", false),
            ("a.ts", "class Reg {\n  dropped() {}\n}\n", false),
            ("util.ts", "export function drop() {}\n", true),
            ("util/index.ts", "export function drop() {}\n", true),
            ("other.ts", "export function drop() {}\n", false),
            // Unknown: it does not parse.
            ("a.ts", "class { drop( {{{\n", true),
            (
                "a.py",
                "class Reg:\n    def drop(self):\n        pass\n",
                true,
            ),
            ("a.go", "package a\n\nfunc (r *Reg) drop() {}\n", true),
            ("util/a.go", "package util\n\nfunc drop() {}\n", true),
        ] {
            assert_eq!(
                defines_for("drop", path, text, &[caller]),
                want,
                "{path}: {text}"
            );
        }
    }

    #[test]
    fn only_code_files_are_linked() {
        for (path, want) in [
            ("cmd/prometheus/features_test.go", true),
            ("lib/application.js", true),
            ("src/app.tsx", true),
            ("pkg/mod.py", true),
            ("History.md", false),
            ("CHANGELOG.md", false),
            ("docs/guide.rst", false),
            ("README", false),
            ("package.json", false),
            ("go.sum", false),
            ("config.yaml", false),
            ("", false),
        ] {
            assert_eq!(is_code_path(path), want, "{path:?}");
        }
    }

    #[test]
    fn short_names() {
        for (name, want) in [
            ("setFeatureListOptions", Some("setFeatureListOptions")),
            (
                "flagConfig.setFeatureListOptions",
                Some("setFeatureListOptions"),
            ),
            ("Server::handle", Some("handle")),
            ("helper#2", Some("helper")),
            ("go", None),
            ("", None),
            ("import os", None),
        ] {
            assert_eq!(short_name(name), want, "{name:?}");
        }
    }

    #[test]
    fn added_identifiers_skip_strings_comments_numbers_and_kept_lines() {
        let base = "func a() {\n\tb()\n}\n";
        let side = "func a() {\n\tb()\n\tc.callMe(\"notAName\", 0x1f) // commentName\n}\n";
        assert_eq!(added_identifiers(base, side), set(&["c", "callMe"]));
        // Indentation alone is not added code.
        assert!(added_identifiers(base, "func a() {\n  b()\n}\n").is_empty());
        // An escaped quote does not end a string.
        assert_eq!(
            added_identifiers("", r#"x := "a\"inString" + 'q' + yName"#),
            set(&["x", "yName"])
        );
    }

    #[test]
    fn added_identifiers_read_past_an_unclosed_quote() {
        for (line, want) in [
            // An apostrophe in JSX text.
            (
                "<p>Don't {callMe()}</p>",
                &["p", "Don", "t", "callMe"] as &[_],
            ),
            // The last line of a multi-line string.
            ("end` + callMe()", &["end", "callMe"]),
            // Later strings and comments still hide their names.
            (
                "Don't {callMe(\"inString\")} // inComment",
                &["Don", "t", "callMe"],
            ),
            // Every quote left is escaped, so none closes the first.
            (r"a' \' callMe \'", &["a", "callMe"]),
        ] {
            assert_eq!(added_identifiers("", line), set(want), "{line:?}");
        }
    }

    /// The names each line adds to a file that holds `file` already.
    fn check_lines(file: &str, cases: &[(&str, &[&str])]) {
        let failed: Vec<String> = cases
            .iter()
            .filter_map(|(line, want)| {
                let got = added_identifiers(file, &format!("{file}{line}\n"));
                (got != set(want)).then(|| format!("{line:?}: {got:?}, want {want:?}"))
            })
            .collect();
        assert!(failed.is_empty(), "in {file:?}:\n{}", failed.join("\n"));
    }

    const JS: &str = "const z = {};\n";
    const GO: &str = "package p\nvar z = T{}\n";
    const RUST: &str = "pub(crate) fn z() {}\n";

    #[test]
    fn python_floor_division_is_not_a_comment() {
        for file in [
            "import m\n",
            "import a.b, c as d  # why\nx = {}\n",
            "from m import (\nx = {}\n",
            "async def f(a):\n    d = {}\n",
            "try:\n    d = {}\n",
            // No sign of a language with `//` comments.
            "",
        ] {
            check_lines(
                file,
                &[
                    ("x = n // callMe(y)", &["x", "n", "callMe", "y"]),
                    // A continuation line.
                    ("// callMe(y)", &["callMe", "y"]),
                    ("x = n // callMe('hiddenA')", &["x", "n", "callMe"]),
                ],
            );
        }
    }

    #[test]
    fn rust_lifetimes_and_char_literals_are_not_strings() {
        for file in [
            RUST,
            "impl<'a> T<'a> {\n",
            "let mut x = 1;\n",
            "#[test]\n",
            "pub struct S<'a> {\n",
            // Python inside a Rust test.
            "fn z() {\nimport os\n",
        ] {
            check_lines(
                file,
                &[
                    ("fn f<'a>(p: Parser<'a>)", &["fn", "f", "a", "p", "Parser"]),
                    (r#"('"', callMe("hiddenA"))"#, &["callMe"]),
                    (r#"('\'', callMe("hiddenA"))"#, &["callMe"]),
                    (r#"('\u{1F980}', '🦀', callMe("hiddenA"))"#, &["callMe"]),
                ],
            );
        }
    }

    #[test]
    fn code_that_looks_like_rust_keeps_its_names() {
        let line = r#"'hiddenA "' + callMe(x) + '"'"#;
        check_lines("fn = path;\n", &[(line, &["callMe", "x"])]);
        // Rust in a JS string: read in doubt.
        check_lines(
            "const s = `\nfn z() {}\n`;\n",
            &[(line, &["hiddenA", "callMe", "x"])],
        );
    }

    #[test]
    fn regex_literals_do_not_open_strings_or_comments() {
        check_lines(
            JS,
            &[
                (r#"/"/.test(callMe("a"))"#, &["test", "callMe", "a"]),
                (
                    r#"return /"/.test(callMe("a"))"#,
                    &["return", "test", "callMe", "a"],
                ),
                (r#"f(/"/, callMe("a"))"#, &["f", "callMe", "a"]),
                (
                    r#"if (x) /"/.test(callMe("a"))"#,
                    &["if", "x", "test", "callMe", "a"],
                ),
                (r"/a\//.test(callMe())", &["a", "test", "callMe"]),
                (r"/[/]/.test(callMe())", &["test", "callMe"]),
                // Division, tags and block comments are no regex.
                (r#"a / callMe("hiddenA") / b"#, &["a", "callMe", "b"]),
                (r#"(a) / callMe("hiddenA") / b"#, &["a", "callMe", "b"]),
                (
                    r#"<b/><i x="hiddenA"></i>{callMe()}"#,
                    &["b", "i", "x", "callMe"],
                ),
                (
                    r#"/* b */ callMe("hiddenA") /* c */"#,
                    &["b", "callMe", "c"],
                ),
            ],
        );
    }

    #[test]
    fn template_literals_show_their_calls() {
        check_lines(
            JS,
            &[
                ("f(`${callMe()}`)", &["f", "callMe"]),
                ("`hiddenA ${x} hiddenA`", &["x"]),
                (
                    "`hiddenA ${a({b: `hiddenA ${callMe('hiddenA')}`})} hiddenA`",
                    &["a", "b", "callMe"],
                ),
                ("`http://hiddenA/${callMe()}`", &["callMe"]),
                // Read in doubt: every name counts.
                ("`t ${a / callMe()}`", &["t", "a", "callMe"]),
                // The middle of a multi-line template.
                ("http://x/${callMe()}", &["http", "x", "callMe"]),
                ("say \"${callMe()}\"", &["say", "callMe"]),
            ],
        );
        // A multi-line `${`.
        check_lines(JS, &[("`t ${callMe(", &["t", "callMe"])]);
    }

    #[test]
    fn the_end_of_a_multi_line_string_hides_no_code() {
        check_lines(JS, &[("end` + callMe(`x`)", &["end", "callMe", "x"])]);
        check_lines(
            "const z = {};\nconst s = `start\n",
            &[
                ("end` + callMe(`", &["end", "callMe"]),
                ("a \" b` + callMe(\"x\")", &["a", "b", "callMe", "x"]),
                ("http://a` + callMe()", &["http", "a", "callMe"]),
                // Other strings and comments still hide their names.
                ("callMe(\"hiddenA\") // hiddenA", &["callMe"]),
            ],
        );
        check_lines(
            "import m\ns = \"\"\"start\n",
            &[("end\"\"\" + callMe(\"\"\"", &["end", "callMe"])],
        );
    }

    #[test]
    fn names_only_in_comments_and_strings_stay_hidden() {
        for file in [JS, GO, RUST] {
            check_lines(
                file,
                &[
                    ("callMe() // hiddenA", &["callMe"]),
                    ("// hiddenA", &[]),
                    ("(a / b) // hiddenA", &["a", "b"]),
                    ("callMe(\"hiddenA\", `hiddenA`)", &["callMe"]),
                ],
            );
        }
        for file in [JS, GO, "import m\n"] {
            check_lines(file, &[("callMe('hiddenA')", &["callMe"])]);
        }
        check_lines(
            "import m\n",
            &[("callMe(\"\"\"hiddenA \" hiddenA\"\"\")", &["callMe"])],
        );
    }

    #[test]
    fn rival_tests_pair_on_a_call_in_a_template() {
        let log = RunLog {
            conflicts: vec![("lib.js".into(), "callMe".into())],
            ..RunLog::default()
        };
        let side = |title: &str, text: &str| {
            format!("describe('s', () => {{\n  it('{title}', () => {{\n    {text}\n  }})\n}})\n")
        };
        let pair = |a: &str, b: &str| {
            let (ours, theirs) = (side("a", a), side("b", b));
            log.rival_tests("x.test.js", "", &ours, &theirs)
                .map(|r| (r.ours, r.theirs))
        };
        assert_eq!(
            pair("f(`${callMe(1)}`)", "g(`x ${callMe(2)}`)"),
            Some(("a".into(), "b".into()))
        );
        assert_eq!(pair("f(`${callMe(1)}`)", "g(`callMe ${x}`)"), None);
        assert_eq!(pair("f(callMe(1))", "g() // callMe"), None);
    }

    #[test]
    fn long_and_odd_lines_are_read_in_one_pass() {
        for file in [JS, RUST, "import m\n"] {
            for piece in [
                "(/[", "`", "\"\"\"\\", "'", "'\\", "`${", "${", "}/é", "🦀'é'", "/", "//", "\\\"",
            ] {
                let line = piece.repeat(200_000 / piece.len());
                added_identifiers(file, &line);
                added_identifiers(file, &format!("{line}\nx{line}é"));
            }
        }
    }

    #[test]
    fn a_path_with_a_tab_is_never_taken_for_another_file() {
        let log = RunLog {
            key: "k\t\r\n".into(),
            conflicts: vec![("a\tb.go".into(), "setA".into())],
            ..RunLog::default()
        };
        let back = RunLog::parse(&log.render()).expect("parses");
        assert_eq!(back, log);
        let used = set(&["setA"]);
        // The file's own conflict does not link it; it links the others.
        assert_eq!(back.conflict_used_by("a\tb.go", &used), None);
        for other in ["a b.go", "a\\tb.go"] {
            assert_eq!(
                back.conflict_used_by(other, &used),
                Some(("a\tb.go", "setA")),
                "{other:?}"
            );
        }
        // An escape no log writes is kept.
        let foreign = RunLog::parse("key\ta\\qb\\").expect("parses");
        assert_eq!(foreign.key, "a\\qb\\");
        assert_eq!(RunLog::parse(&foreign.render()), Some(foreign));
    }

    #[test]
    fn run_log_round_trips_and_ignores_junk() {
        let log = RunLog {
            key: "abc GITHEAD_x".into(),
            conflicts: vec![(
                "cmd/main.go".into(),
                "flagConfig.setFeatureListOptions".into(),
            )],
            clean: vec![("cmd/a_test.go".into(), vec!["t".into(), "setX".into()])],
            links: vec![Link {
                path: "cmd/a_test.go".into(),
                conflict: "cmd/main.go".into(),
                entity: "flagConfig.setFeatureListOptions".into(),
                kept_conflict: true,
            }],
            ..RunLog::default()
        };
        assert_eq!(RunLog::parse(&log.render()), Some(log.clone()));
        assert_eq!(RunLog::parse("garbage\n"), None);
        assert_eq!(RunLog::parse(""), None);
        let junk = format!("{}bogus\nconflict\tonly-two\n", log.render());
        assert_eq!(RunLog::parse(&junk), Some(log));
    }

    #[test]
    fn conflict_used_by_needs_another_file_and_a_used_name() {
        let log = RunLog {
            key: "k".into(),
            conflicts: vec![
                ("main.go".into(), "flagConfig.setFeatureListOptions".into()),
                ("self.go".into(), "selfOnly".into()),
            ],
            clean: vec![],
            links: vec![],
            ..RunLog::default()
        };
        let used = set(&["c", "setFeatureListOptions", "selfOnly"]);
        assert_eq!(
            log.conflict_used_by("features_test.go", &used),
            Some(("main.go", "flagConfig.setFeatureListOptions"))
        );
        // A conflict in the same file is not a cross-file link.
        assert_eq!(
            log.conflict_used_by("main.go", &set(&["setFeatureListOptions"])),
            None
        );
        // New code that uses only non-conflicted names is not linked.
        assert_eq!(
            log.conflict_used_by("a.go", &set(&["otherFunc", "c"])),
            None
        );
    }

    #[test]
    fn clean_users_of_finds_earlier_clean_files() {
        let log = RunLog {
            key: "k".into(),
            conflicts: vec![],
            clean: vec![
                ("foo_test.go".into(), vec!["t".into(), "parseFoo".into()]),
                ("bar_test.go".into(), vec!["parseBar".into()]),
            ],
            links: vec![],
            ..RunLog::default()
        };
        let names = vec!["parseFoo".to_string()];
        assert_eq!(
            log.clean_users_of("foo.go", &names),
            vec![("foo_test.go", "parseFoo")]
        );
        assert!(log.clean_users_of("foo_test.go", &names).is_empty());
    }

    #[test]
    fn links_round_trip_dedupe_and_list_per_conflict() {
        let link = |path: &str, conflict: &str, entity: &str, kept_conflict| Link {
            path: path.into(),
            conflict: conflict.into(),
            entity: entity.into(),
            kept_conflict,
        };
        let mut log = RunLog {
            key: "k".into(),
            ..RunLog::default()
        };
        assert!(log.add_link(link("a_test.go", "main.go", "f.setX", false)));
        // The same file, conflict and entity is recorded once.
        assert!(!log.add_link(link("a_test.go", "main.go", "f.setX", true)));
        assert!(log.add_link(link("b_test.go", "main.go", "f.setX", true)));
        assert!(log.add_link(link("a_test.go", "util.go", "helper", false)));
        let parsed = RunLog::parse(&log.render()).expect("parses");
        assert_eq!(parsed, log);
        let to_main: Vec<_> = parsed
            .links_to("main.go")
            .iter()
            .map(|l| l.path.as_str())
            .collect();
        assert_eq!(to_main, ["a_test.go", "b_test.go"]);
        assert!(!parsed.links_to("main.go")[0].kept_conflict);
        assert!(parsed.links_to("b_test.go").is_empty());
        // A tab in a path neither shifts the fields nor changes the path; a
        // short link line is junk.
        let mut tabbed = RunLog::default();
        tabbed.add_link(link("a\tb.go", "main.go", "f", false));
        let back = RunLog::parse(&tabbed.render()).expect("parses");
        assert_eq!(back.links[0].path, "a\tb.go");
        assert_eq!(back.links[0].conflict, "main.go");
        let junk = format!("{}link\tx.go\tmain.go\n", log.render());
        assert_eq!(RunLog::parse(&junk), Some(log));
    }

    #[test]
    fn tests_and_rivals_round_trip_dedupe_and_list_per_conflict() {
        let pair = |conflict: &str, ours: &str| RivalTests {
            block: "a\tb \\t".into(),
            ours: ours.into(),
            theirs: "\\ 'é'\t".into(),
            conflict: conflict.into(),
            entity: "T.callMe".into(),
        };
        let mut log = RunLog {
            key: "k".into(),
            tests: vec![
                ("a\tb\\.test.js".into(), vec!["callMe".into(), "$x".into()]),
                ("none.test.js".into(), vec![]),
            ],
            ..RunLog::default()
        };
        assert!(log.add_rival("a\tb\\.test.js", pair("li\tb.js", "one\\n")));
        assert!(!log.add_rival("a\tb\\.test.js", pair("li\tb.js", "one\\n")));
        // Another file or another pair is a rival of its own.
        assert!(log.add_rival("c.test.js", pair("li\tb.js", "one\\n")));
        assert!(log.add_rival("c.test.js", pair("other.js", "")));
        let back = RunLog::parse(&log.render()).expect("parses");
        assert_eq!(back, log);
        let to: Vec<&str> = back.rivals_to("li\tb.js").iter().map(|r| r.0).collect();
        assert_eq!(to, ["a\tb\\.test.js", "c.test.js"]);
        assert!(back.rivals_to("c.test.js").is_empty());
        // Short lines are junk.
        for short in ["tests\tx.js", "rival\tx.js", "rival\tx.js\tc\te\tb\tours"] {
            let junk = format!("{}{short}\n", log.render());
            assert_eq!(RunLog::parse(&junk).as_ref(), Some(&log), "{short:?}");
        }
    }

    /// A test file with one suite that holds `(title, body)` cases.
    fn suite(tests: &[(&str, &str)]) -> String {
        let cases: String = tests
            .iter()
            .map(|(title, body)| format!("  it('{title}', () => {{\n    {body}\n  }})\n"))
            .collect();
        format!("describe('s', () => {{\n{cases}}})\n")
    }

    #[test]
    fn rival_tests_by_conflict_gives_one_pair_per_conflicting_file() {
        let conflict = |p: &str, e: &str| (p.to_owned(), e.to_owned());
        let log = RunLog {
            conflicts: vec![
                conflict("b.js", "second"),
                conflict("a.js", "T.first"),
                conflict("a.js", "second"),
                conflict("c.js", "unused"),
                conflict("x.test.js", "first"),
            ],
            ..RunLog::default()
        };
        let base = suite(&[]);
        let ours = suite(&[("o1", "first(1)"), ("o2", "second(1)")]);
        let theirs = suite(&[("t1", "first(2)"), ("t2", "second(2)")]);
        let got: Vec<_> = log
            .rival_tests_by_conflict("x.test.js", &base, &ours, &theirs)
            .into_iter()
            .map(|r| (r.conflict, r.entity, r.ours, r.theirs))
            .collect();
        let want = [
            ("a.js", "T.first", "o1", "t1"),
            ("b.js", "second", "o2", "t2"),
        ]
        .map(|(c, e, o, t)| (c.to_owned(), e.to_owned(), o.to_owned(), t.to_owned()));
        assert_eq!(got, want);
        assert!(RunLog::default()
            .rival_tests_by_conflict("x.test.js", &base, &ours, &theirs)
            .is_empty());
    }

    #[test]
    fn rival_view_names_an_assignment_by_its_target() {
        for (name, want) in [
            ("res.clearCookie =", "res.clearCookie"),
            ("module.exports.x +=", "module.exports.x"),
            ("res.send =#2", "res.send"),
            ("T.callMe", "T.callMe"),
            ("helper#2", "helper#2"),
            ("app.get('a/b =#2')", "app.get('a/b =#2')"),
            ("say hi", "say hi"),
            ("", ""),
        ] {
            let log = RunLog {
                conflicts: vec![
                    ("a.js".into(), name.into()),
                    ("b.js".into(), "other".into()),
                ],
                ..RunLog::default()
            };
            let view = log.rival_view("a.js");
            assert_eq!(view.conflicts, [("a.js".to_owned(), want.to_owned())]);
        }
        // The cross-file link rule still takes no assignment.
        assert_eq!(short_name("res.clearCookie ="), None);
    }

    #[test]
    fn shared_test_names_need_js_and_two_changed_sides() {
        let base = suite(&[("old", "callMe(0)")]);
        let ours = suite(&[("old", "callMe(0)"), ("a", "callMe(1, mine)")]);
        let theirs = suite(&[("old", "callMe(0)"), ("b", "callMe(2, yours)")]);
        for (what, path, o, t, want) in [
            ("both", "x.test.js", &ours, &theirs, &["callMe"][..]),
            ("tsx", "x.test.tsx", &ours, &theirs, &["callMe"]),
            ("go", "x_test.go", &ours, &theirs, &[]),
            ("ours only", "x.test.js", &ours, &base, &[]),
            ("theirs only", "x.test.js", &base, &theirs, &[]),
            ("identical", "x.test.js", &ours, &ours, &[]),
        ] {
            let got = shared_test_names(path, &base, o, t);
            // `it` is on the title line of each new test.
            let got: Vec<&str> = got.iter().map(|s| &**s).filter(|s| *s != "it").collect();
            assert_eq!(got, want, "{what}");
        }
    }
}
