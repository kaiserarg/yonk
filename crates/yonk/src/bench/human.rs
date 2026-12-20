//! Score Yonk's clean merges against the human resolution in the merge
//! commit: the metric weave and Mergiraf publish.
//!
//! For every conflict Yonk removed (a file git conflicted on that Yonk
//! merged cleanly), Yonk's result (stage 0 of the replay's index, read right
//! after the Yonk merge through a [`MergeView`]) is compared with the file
//! the human committed, first exactly, then after whitespace normalisation.
//! A file that differs either way is a *false clean candidate*: Yonk
//! produced a clean result the human did not keep, so it may be a wrong
//! clean merge (or the human made an extra edit in the merge commit).
//!
//! The three counts are disjoint and count files: `matches_human`
//! (byte-identical), `matches_human_ws` (equal only once whitespace is
//! ignored) and `differs_from_human`. They sum to `files_compared`. (The
//! summary's older `matches_human` / `differs_from_human` count whole
//! merges, exactly; these live in their own `human` object.)
//!
//! Every file that is not byte-identical also gets one [`Class`]
//! (`differences` in the JSON, and `class` on each candidate), so a reader
//! can tell a formatting or ordering difference, or an edit only the human
//! made, from a content difference worth reviewing:
//!
//! - `whitespace_only`: equal once whitespace is ignored (the
//!   `matches_human_ws` files);
//! - `order_only`: the same non-blank lines (trimmed), in another order;
//! - `human_only_edit`: every differing line is the human's own: a line the
//!   human added that neither side had (beyond the copies Yonk kept), or a
//!   line the human removed that both sides had;
//! - `content`: anything else, such as a line only one side had that Yonk
//!   kept and the human dropped, or a deleted file on one side only.
//!
//! The comparison reads the merge commit's blob and stage 0 of the replay's
//! index, which is byte for byte what `yonk merge` writes for the file's
//! three versions (bead yonk-slg.65 re-merged all 17 differing code files of
//! the five token-benchmark repos and found no case where it is not).

use std::collections::HashMap;

use anyhow::{Context, Result};
use serde_json::{json, Value};

use super::replay::{MergeRecord, MergeView, Run};

/// At most this many false clean candidates are listed per repo.
pub const MAX_CANDIDATES: usize = 20;

/// How Yonk's clean result compares with the human resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Byte-identical (also: both deleted the file).
    Exact,
    /// Equal once all whitespace is ignored, not byte-identical.
    Whitespace,
    /// Different even ignoring whitespace, or only one side deleted the
    /// file; never [`Class::WhitespaceOnly`].
    Differs(Class),
}

impl Verdict {
    /// The difference class; `None` for [`Verdict::Exact`].
    pub fn class(self) -> Option<Class> {
        match self {
            Verdict::Exact => None,
            Verdict::Whitespace => Some(Class::WhitespaceOnly),
            Verdict::Differs(c) => Some(c),
        }
    }
}

/// Why a clean Yonk result is not byte-identical to the human's file (see
/// the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    WhitespaceOnly,
    OrderOnly,
    HumanOnlyEdit,
    Content,
}

impl Class {
    pub const ALL: [Class; 4] = [
        Class::WhitespaceOnly,
        Class::OrderOnly,
        Class::HumanOnlyEdit,
        Class::Content,
    ];

    /// The JSON name.
    pub fn as_str(self) -> &'static str {
        match self {
            Class::WhitespaceOnly => "whitespace_only",
            Class::OrderOnly => "order_only",
            Class::HumanOnlyEdit => "human_only_edit",
            Class::Content => "content",
        }
    }

    /// The text report's words.
    fn words(self) -> &'static str {
        match self {
            Class::WhitespaceOnly => "whitespace only",
            Class::OrderOnly => "order only",
            Class::HumanOnlyEdit => "human-only edit",
            Class::Content => "content",
        }
    }
}

/// A clean Yonk result that differs from what the human committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// The merge commit's full hash.
    pub commit: String,
    pub path: String,
    /// Never [`Class::WhitespaceOnly`].
    pub class: Class,
}

/// Human-resolution counts over a set of merges.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HumanScore {
    pub matches_human: usize,
    pub matches_human_ws: usize,
    pub differs_from_human: usize,
    /// Files per [`Class`], indexed like [`Class::ALL`]: `whitespace_only`
    /// equals `matches_human_ws`, the other three sum to
    /// `differs_from_human`.
    pub classes: [usize; 4],
    /// Up to [`MAX_CANDIDATES`] differing files, in replay order.
    pub false_clean_candidates: Vec<Candidate>,
}

impl HumanScore {
    /// Files Yonk resolved that were compared.
    pub fn compared(&self) -> usize {
        self.matches_human + self.matches_human_ws + self.differs_from_human
    }

    pub fn record(&mut self, commit: &str, path: &str, verdict: Verdict) {
        if let Some(class) = verdict.class() {
            self.classes[class as usize] += 1;
        }
        match verdict {
            Verdict::Exact => self.matches_human += 1,
            Verdict::Whitespace => self.matches_human_ws += 1,
            Verdict::Differs(class) => {
                self.differs_from_human += 1;
                if self.false_clean_candidates.len() < MAX_CANDIDATES {
                    self.false_clean_candidates.push(Candidate {
                        commit: commit.to_owned(),
                        path: path.to_owned(),
                        class,
                    });
                }
            }
        }
    }

    /// Files of `class`.
    pub fn count(&self, class: Class) -> usize {
        self.classes[class as usize]
    }

    /// The counts and candidates as JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "files_compared": self.compared(),
            "matches_human": self.matches_human,
            "matches_human_ws": self.matches_human_ws,
            "differs_from_human": self.differs_from_human,
            "differences": Class::ALL
                .iter()
                .map(|&c| (c.as_str().to_owned(), json!(self.count(c))))
                .collect::<serde_json::Map<_, _>>(),
            "false_clean_candidates": self
                .false_clean_candidates
                .iter()
                .map(|c| json!({ "commit": c.commit, "path": c.path, "class": c.class.as_str() }))
                .collect::<Vec<_>>(),
        })
    }
}

/// Per-merge verdicts, collected through [`Human::inspect`].
#[derive(Debug, Default)]
pub struct Human {
    by_merge: HashMap<String, Vec<(String, Verdict)>>,
    /// Merges whose comparison could not run, with the error (reported on
    /// stderr by the caller, never fatal; such a merge is left out).
    pub errors: Vec<(String, String)>,
}

impl Human {
    /// Compare the conflicts a Yonk run removed with the human resolution.
    pub fn inspect(&mut self, view: &MergeView<'_>) {
        if view.run != Run::Yonk {
            return;
        }
        let commit = &view.merge.commit;
        // A retried replay calls this again: keep the last view only.
        self.by_merge.remove(commit);
        self.errors.retain(|(c, _)| c != commit);
        let mut verdicts = Vec::new();
        for f in view
            .git_conflicted
            .iter()
            .filter(|f| !view.conflicted.contains(f))
        {
            match verdict(view, f) {
                Ok(v) => verdicts.push((f.clone(), v)),
                Err(e) => {
                    self.errors.push((commit.clone(), format!("{e:#}")));
                    return;
                }
            }
        }
        if !verdicts.is_empty() {
            self.by_merge.insert(commit.clone(), verdicts);
        }
    }

    /// The score over `records`, in their order (merges that failed to
    /// replay or to compare are left out).
    pub fn score(&self, records: &[MergeRecord]) -> HumanScore {
        let mut s = HumanScore::default();
        for r in records {
            for (path, v) in self.by_merge.get(&r.commit).map_or(&[][..], Vec::as_slice) {
                s.record(&r.commit, path, *v);
            }
        }
        s
    }

    /// The text line, and each false clean candidate. Empty when no
    /// conflict was removed.
    pub fn render_text(&self, records: &[MergeRecord]) -> String {
        let s = self.score(records);
        if s.compared() == 0 {
            return String::new();
        }
        let mut out = format!(
            "Human resolution: {} of {} conflicts Yonk removed match exactly, {} more ignoring whitespace, {} differ (false clean candidates)",
            s.matches_human,
            s.compared(),
            s.matches_human_ws,
            s.differs_from_human,
        );
        if s.differs_from_human > 0 {
            out.push_str(&format!(
                ": {} order only, {} human-only edits, {} content",
                s.count(Class::OrderOnly),
                s.count(Class::HumanOnlyEdit),
                s.count(Class::Content),
            ));
        }
        out.push_str(".\n");
        for c in &s.false_clean_candidates {
            out.push_str(&format!(
                "  {}  {}  ({})\n",
                c.commit.get(..12).unwrap_or(&c.commit),
                c.path,
                c.class.words(),
            ));
        }
        out
    }

    /// Add a top-level `human` object to a `--json` document (the repo
    /// replayed): `files_compared`, `matches_human`, `matches_human_ws`,
    /// `differs_from_human` (ints, files), `differences` (files per
    /// [`Class`]: `whitespace_only`, `order_only`, `human_only_edit`,
    /// `content`) and `false_clean_candidates` (up to [`MAX_CANDIDATES`]
    /// `{commit, path, class}`, in replay order).
    pub fn add_to_json(&self, doc: &mut Value, records: &[MergeRecord]) {
        if let Some(obj) = doc.as_object_mut() {
            obj.insert("human".into(), self.score(records).to_json());
        }
    }
}

/// Compare Yonk's stage-0 entry of `path` with the merge commit's, and
/// classify a difference against the two parents' versions.
fn verdict(view: &MergeView<'_>, path: &str) -> Result<Verdict> {
    let yonk = object_id(view, &format!(":0:{path}"))?;
    let human = object_id(view, &format!("{}:{path}", view.merge.commit))?;
    if yonk == human {
        return Ok(Verdict::Exact);
    }
    let read = |id: Option<String>| -> Result<Option<Vec<u8>>> {
        let Some(id) = id else { return Ok(None) };
        view.git_stdout(&["cat-file", "blob", &id], "reading a merge result")
            .with_context(|| format!("{path}: reading {id}"))
            .map(Some)
    };
    let (yonk, human) = (read(yonk)?, read(human)?);
    let (yonk, human) = (yonk.as_deref(), human.as_deref());
    let v = compare(yonk, human);
    if v != Verdict::Differs(Class::Content) || yonk.is_none() || human.is_none() {
        return Ok(v);
    }
    // Only a content difference needs the parents, to tell the human's own
    // edits from a difference that comes from one side.
    let ours = read(object_id(view, &format!("{}:{path}", view.merge.parent1))?)?;
    let theirs = read(object_id(view, &format!("{}:{path}", view.merge.parent2))?)?;
    Ok(classify(yonk, human, ours.as_deref(), theirs.as_deref()))
}

/// The object id `rev` names, or `None` when it names nothing (a deleted
/// file).
fn object_id(view: &MergeView<'_>, rev: &str) -> Result<Option<String>> {
    let out = view
        .git()
        .args(["rev-parse", "-q", "--verify", rev])
        .output()
        .context("running git rev-parse")?;
    if !out.status.success() {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&out.stdout).trim().to_owned()))
}

/// Compare file contents without the parents: a difference beyond
/// whitespace is [`Class::OrderOnly`] or [`Class::Content`]. `None` is a
/// deleted file.
pub fn compare(yonk: Option<&[u8]>, human: Option<&[u8]>) -> Verdict {
    match (yonk, human) {
        (None, None) => Verdict::Exact,
        (Some(a), Some(b)) if a == b => Verdict::Exact,
        (Some(a), Some(b)) if ws_equal(a, b) => Verdict::Whitespace,
        (Some(a), Some(b)) if line_counts(a) == line_counts(b) => {
            Verdict::Differs(Class::OrderOnly)
        }
        _ => Verdict::Differs(Class::Content),
    }
}

/// [`compare`], then tell a [`Class::HumanOnlyEdit`] from
/// [`Class::Content`] with the two sides' versions (`ours`, `theirs`; `None`
/// when a side has no such file). Line by line, with trimmed non-blank lines
/// counted as a multiset:
///
/// - a line the human has more copies of than Yonk is the human's own when
///   Yonk kept every copy either side had (`yonk >= max(ours, theirs)`);
/// - a line Yonk has more copies of than the human is the human's own
///   removal when both sides had at least Yonk's copies
///   (`yonk <= min(ours, theirs)`).
///
/// The file is a human-only edit when every differing line is; any other
/// difference, or a file deleted on one side only, is content.
pub fn classify(
    yonk: Option<&[u8]>,
    human: Option<&[u8]>,
    ours: Option<&[u8]>,
    theirs: Option<&[u8]>,
) -> Verdict {
    match (compare(yonk, human), yonk, human) {
        (Verdict::Differs(Class::Content), Some(y), Some(h)) => refine(y, h, ours, theirs),
        (v, _, _) => v,
    }
}

/// [`classify`] for two present files that [`compare`] found to differ in
/// content.
fn refine(y: &[u8], h: &[u8], ours: Option<&[u8]>, theirs: Option<&[u8]>) -> Verdict {
    let (y, h) = (line_counts(y), line_counts(h));
    let o = ours.map(line_counts).unwrap_or_default();
    let t = theirs.map(line_counts).unwrap_or_default();
    let n = |m: &HashMap<&[u8], usize>, l: &[u8]| m.get(l).copied().unwrap_or(0);
    let human_added = h.iter().filter(|(l, &c)| c > n(&y, l));
    let human_removed = y.iter().filter(|(l, &c)| c > n(&h, l));
    let own_add = |(l, _): (&&[u8], &usize)| n(&y, l) >= n(&o, l).max(n(&t, l));
    let own_remove = |(l, _): (&&[u8], &usize)| n(&y, l) <= n(&o, l).min(n(&t, l));
    if human_added.clone().all(own_add) && human_removed.clone().all(own_remove) {
        Verdict::Differs(Class::HumanOnlyEdit)
    } else {
        Verdict::Differs(Class::Content)
    }
}

/// Each non-blank line, trimmed of surrounding whitespace, with its count.
fn line_counts(s: &[u8]) -> HashMap<&[u8], usize> {
    let mut m = HashMap::new();
    for line in s.split(|&b| b == b'\n').map(<[u8]>::trim_ascii) {
        if !line.is_empty() {
            *m.entry(line).or_insert(0) += 1;
        }
    }
    m
}

/// Equal after whitespace normalisation: the same sequence of
/// non-whitespace runs, so indentation, line endings, trailing spaces and
/// blank lines are all ignored.
pub fn ws_equal(a: &[u8], b: &[u8]) -> bool {
    fn words(s: &[u8]) -> impl Iterator<Item = &[u8]> {
        s.split(u8::is_ascii_whitespace).filter(|w| !w.is_empty())
    }
    words(a).eq(words(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORDER: Verdict = Verdict::Differs(Class::OrderOnly);
    const HUMAN: Verdict = Verdict::Differs(Class::HumanOnlyEdit);
    const CONTENT: Verdict = Verdict::Differs(Class::Content);

    #[test]
    fn verdicts() {
        let table: &[(Option<&str>, Option<&str>, Verdict)] = &[
            (Some("a\n"), Some("a\n"), Verdict::Exact),
            (None, None, Verdict::Exact),
            (Some("a\n"), None, CONTENT),
            (None, Some("a\n"), CONTENT),
            (
                Some("def f():\n    x\n"),
                Some("def f():\r\n  x  \r\n\r\n"),
                Verdict::Whitespace,
            ),
            (Some("a b\n"), Some("ab\n"), CONTENT),
            (Some("a\n"), Some("a\nb\n"), CONTENT),
            (Some(""), Some("  \n\n"), Verdict::Whitespace),
            // Same lines, another order (and indentation): order only.
            (Some("a\nb\nc\n"), Some("b\n  a\n\nc\n"), ORDER),
            // A duplicated line is not a reordering.
            (Some("a\nb\n"), Some("a\nb\nb\n"), CONTENT),
        ];
        for (yonk, human, want) in table {
            let got = compare(yonk.map(str::as_bytes), human.map(str::as_bytes));
            assert_eq!(got, *want, "{yonk:?} vs {human:?}");
        }
    }

    /// Bead yonk-slg.65: each kind of difference found in the public
    /// benchmark's differing code files gets its class.
    #[test]
    fn classes_against_the_sides() {
        // (yonk, human, ours, theirs, want)
        type Row<'a> = (
            Option<&'a str>,
            Option<&'a str>,
            Option<&'a str>,
            Option<&'a str>,
            Verdict,
        );
        let table: &[Row<'_>] = &[
            // express 62e12fe7105b lib/utils.js: an import moved.
            (
                Some("var a = require('a');\nvar mime = require('send').mime;\nvar b = 1;\n"),
                Some("var a = require('a');\nvar b = 1;\nvar mime = require('send').mime;\n"),
                Some("var a = require('a');\nvar b = 1;\n"),
                Some("var a = require('a');\nvar mime = require('send').mime;\n"),
                ORDER,
            ),
            // The human reflowed a statement neither side wrote that way
            // (express 27ff13459fa3 cookie.js): the human's lines are new,
            // the old ones both sides had.
            (
                Some("x = a ?\n  b : c;\n"),
                Some("x = a\n  ? b\n  : c\n"),
                Some("x = a ?\n  b : c;\n"),
                Some("x = a ?\n  b : c;\n"),
                HUMAN,
            ),
            // The human added a line neither side had.
            (
                Some("f()\ng()\n"),
                Some("f()\nfix()\ng()\n"),
                Some("f()\n"),
                Some("g()\n"),
                HUMAN,
            ),
            // express 531f024e486c test/app.use.js: Yonk kept an import
            // only theirs added and the human dropped: content.
            (
                Some("var assert = require('assert');\nt()\n"),
                Some("t()\n"),
                Some("t()\n"),
                Some("var assert = require('assert');\nt()\n"),
                CONTENT,
            ),
            // The human kept a line one side had and Yonk dropped: content.
            (
                Some("f()\n"),
                Some("f()\ng()\n"),
                Some("f()\ng()\n"),
                Some("f()\n"),
                CONTENT,
            ),
            // A side without the file has none of its lines.
            (
                Some("f()\ng()\n"),
                Some("f()\n"),
                Some("f()\ng()\n"),
                None,
                CONTENT,
            ),
            // One copy of a repeated line removed by the human, both sides
            // had two: the human's edit.
            (
                Some("}\n}\n"),
                Some("}\n"),
                Some("}\n}\n"),
                Some("}\n}\n"),
                HUMAN,
            ),
            // Classification never hides an exact, whitespace or
            // order-only result, nor a deletion on one side.
            (Some("a\n"), Some("a\n"), None, None, Verdict::Exact),
            (Some("a \n"), Some("a\n"), None, None, Verdict::Whitespace),
            (Some("a\nb\n"), Some("b\na\n"), None, None, ORDER),
            (Some("a\n"), None, Some("a\n"), Some("a\n"), CONTENT),
        ];
        for (yonk, human, ours, theirs, want) in table {
            let got = classify(
                yonk.map(str::as_bytes),
                human.map(str::as_bytes),
                ours.map(str::as_bytes),
                theirs.map(str::as_bytes),
            );
            assert_eq!(
                got, *want,
                "{yonk:?} vs {human:?} (ours {ours:?}, theirs {theirs:?})"
            );
        }
    }

    #[test]
    fn candidates_are_capped() {
        let mut s = HumanScore::default();
        for i in 0..25 {
            s.record("m", &format!("f{i}.py"), CONTENT);
        }
        s.record("m", "a.py", Verdict::Exact);
        s.record("m", "b.py", Verdict::Whitespace);
        assert_eq!(s.false_clean_candidates.len(), MAX_CANDIDATES);
        assert_eq!(s.compared(), 27);
        let v = s.to_json();
        assert_eq!(v["matches_human_ws"], 1);
        assert_eq!(v["differs_from_human"], 25);
        assert_eq!(
            v["false_clean_candidates"].as_array().map(Vec::len),
            Some(MAX_CANDIDATES)
        );
        assert_eq!(v["false_clean_candidates"][0]["path"], "f0.py");
        assert_eq!(v["false_clean_candidates"][0]["class"], "content");
    }

    /// Every file that is not byte-identical has exactly one class:
    /// `whitespace_only` is `matches_human_ws` and the other three sum to
    /// `differs_from_human`, also past the candidate cap.
    #[test]
    fn differences_are_counted_per_class() {
        let mut s = HumanScore::default();
        s.record("m", "a.js", Verdict::Exact);
        s.record("m", "b.js", Verdict::Whitespace);
        for i in 0..30 {
            s.record("m", &format!("o{i}.js"), ORDER);
        }
        s.record("n", "h.py", HUMAN);
        s.record("n", "c.go", CONTENT);
        let v = s.to_json();
        let d = &v["differences"];
        assert_eq!(d["whitespace_only"], 1);
        assert_eq!(d["order_only"], 30);
        assert_eq!(d["human_only_edit"], 1);
        assert_eq!(d["content"], 1);
        assert_eq!(v["differs_from_human"], 32);
        let mut keys: Vec<&str> = d
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, _)| k.as_str())
            .collect();
        keys.sort_unstable();
        let mut want = Class::ALL.map(Class::as_str);
        want.sort_unstable();
        assert_eq!(keys, want);
        assert_eq!(v["false_clean_candidates"][0]["class"], "order_only");
    }

    #[test]
    fn text_names_each_class() {
        let mut s = HumanScore::default();
        s.record("0123456789abcdef", "a.js", ORDER);
        s.record("0123456789abcdef", "b.js", CONTENT);
        let mut h = Human::default();
        h.by_merge.insert(
            "0123456789abcdef".into(),
            vec![("a.js".into(), ORDER), ("b.js".into(), CONTENT)],
        );
        let records = [MergeRecord {
            commit: "0123456789abcdef".into(),
            clean_diffs: Vec::new(),
            git_conflicted_files: vec!["a.js".into(), "b.js".into()],
            yonk_conflicted_files: Vec::new(),
            yonk_matches_human: Some(false),
            validation_rejections: Vec::new(),
            removed_vs_human: Vec::new(),
            caught_break_files: Vec::new(),
            refused_clean_files: Vec::new(),
        }];
        let text = h.render_text(&records);
        assert!(
            text.starts_with("Human resolution: 0 of 2 conflicts Yonk removed match exactly, 0 more ignoring whitespace, 2 differ (false clean candidates): 1 order only, 0 human-only edits, 1 content.\n"),
            "{text}"
        );
        assert!(
            text.contains("  0123456789ab  a.js  (order only)\n"),
            "{text}"
        );
        assert!(text.contains("  0123456789ab  b.js  (content)\n"), "{text}");
        assert_eq!(s.count(Class::OrderOnly), 1);
    }
}
