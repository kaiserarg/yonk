//! Conflict hunks and conflicted lines for `yonk bench`: a file counts as
//! conflicted whether 1 block or 12 are left, so this counts the blocks and
//! the lines in them, in git's and in Yonk's result, to show progress where
//! Yonk shrinks a conflict without removing it (as weave and Mergiraf
//! report).
//!
//! Counted from the replay's worktree right after each merge (a
//! [`MergeView`]), so nothing is merged again. A hunk is a block from a
//! line of exactly N `<` (followed by a space or the line end) to a line of
//! N `>`, where N is the file's `conflict-marker-size` attribute (default
//! 7); its lines are ours' and theirs' lines, without the markers and
//! without a diff3 base section. A file conflicted without markers (delete
//! vs change, binary) counts as 0 hunks.
//!
//! Yonk's totals leave out the files git's run conflicted without markers
//! (bead yonk-ops0): a lockfile under the repo's own `-merge` attribute
//! (nest's `package-lock.json`) is a binary conflict for git, 0 lines, but
//! Yonk's driver, which `yonk setup` routes lockfiles to, merges it as text
//! and leaves its true conflicts marked (5,531 lines in nest
//! `5d1b19bca65c`, fewer than git's own text merge of it, 10,104). Counting
//! them made Yonk look 2.4x worse than git there. They are reported apart,
//! as `yonk_hunks_git_markerless` and `yonk_conflict_lines_git_markerless`.

use std::collections::{BTreeMap, HashMap};

use serde_json::{json, Value};

use super::replay::{MergeRecord, MergeView, Run};

/// Git's default conflict marker size.
pub const DEFAULT_MARKER_SIZE: usize = 7;

/// Conflict blocks and the lines inside them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HunkCount {
    pub hunks: usize,
    pub lines: usize,
}

impl std::ops::AddAssign for HunkCount {
    fn add_assign(&mut self, o: HunkCount) {
        self.hunks += o.hunks;
        self.lines += o.lines;
    }
}

/// Whether `line` (without its line end) is a marker: exactly `size` times
/// `c`, then a space or nothing.
fn is_marker(line: &[u8], c: u8, size: usize) -> bool {
    line.len() >= size
        && line[..size].iter().all(|&b| b == c)
        && matches!(line.get(size), None | Some(b' '))
}

/// Count the conflict blocks of `text` with markers of `size`. A block left
/// open at the end of the file is not counted.
pub fn count_hunks(text: &[u8], size: usize) -> HunkCount {
    let size = size.max(1);
    let mut count = HunkCount::default();
    // In a block: lines counted so far, and whether we are in the base part.
    let mut open: Option<(usize, bool)> = None;
    for raw in text.split_inclusive(|&b| b == b'\n') {
        let mut line = raw.strip_suffix(b"\n").unwrap_or(raw);
        line = line.strip_suffix(b"\r").unwrap_or(line);
        match open.as_mut() {
            None => {
                if is_marker(line, b'<', size) {
                    open = Some((0, false));
                }
            }
            Some((lines, in_base)) => {
                if is_marker(line, b'>', size) {
                    count.hunks += 1;
                    count.lines += *lines;
                    open = None;
                } else if is_marker(line, b'|', size) {
                    *in_base = true;
                } else if is_marker(line, b'=', size) {
                    *in_base = false;
                } else if !*in_base {
                    *lines += 1;
                }
            }
        }
    }
    count
}

/// One run's counts, per conflicted file.
type FileCounts = BTreeMap<String, HunkCount>;

/// Per-merge hunk counts, collected through [`Hunks::inspect`].
#[derive(Debug, Default)]
pub struct Hunks {
    /// Merge commit -> (git's, Yonk's) counts per conflicted file.
    by_merge: HashMap<String, (FileCounts, FileCounts)>,
}

/// Hunk totals: git's and Yonk's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HunkTotals {
    pub git: HunkCount,
    /// Yonk's, over the files git's run either merged or marked.
    pub yonk: HunkCount,
    /// Yonk's, over the files git's run conflicted without markers (binary,
    /// `-merge`, delete vs change): not in `yonk`, as git has no lines to
    /// compare them with.
    pub yonk_git_markerless: HunkCount,
}

impl std::ops::AddAssign for HunkTotals {
    fn add_assign(&mut self, o: HunkTotals) {
        self.git += o.git;
        self.yonk += o.yonk;
        self.yonk_git_markerless += o.yonk_git_markerless;
    }
}

impl Hunks {
    /// Count the hunks in the files this run left conflicted.
    pub fn inspect(&mut self, view: &MergeView<'_>) {
        let count = count_view(view);
        let entry = self.by_merge.entry(view.merge.commit.clone()).or_default();
        match view.run {
            Run::Git => entry.0 = count,
            Run::Yonk => entry.1 = count,
        }
    }

    /// The counts of one merge (zero if it has none).
    pub fn merge(&self, commit: &str) -> HunkTotals {
        let mut t = HunkTotals::default();
        let Some((git, yonk)) = self.by_merge.get(commit) else {
            return t;
        };
        for c in git.values() {
            t.git += *c;
        }
        for (path, c) in yonk {
            match git.get(path) {
                Some(g) if g.hunks == 0 => t.yonk_git_markerless += *c,
                _ => t.yonk += *c,
            }
        }
        t
    }

    /// Totals over `records` (merges that failed to replay are left out).
    pub fn totals(&self, records: &[MergeRecord]) -> HunkTotals {
        let mut t = HunkTotals::default();
        for r in records {
            t += self.merge(&r.commit);
        }
        t
    }

    /// One line for the text report, and one more when Yonk left markers in
    /// files git conflicted without any.
    pub fn render_text(&self, records: &[MergeRecord]) -> String {
        let t = self.totals(records);
        let mut out = format!(
            "Conflict hunks: {} with git, {} with Yonk; conflicted lines: {} with git, {} with Yonk.\n",
            t.git.hunks, t.yonk.hunks, t.git.lines, t.yonk.lines
        );
        let m = t.yonk_git_markerless;
        if m.hunks > 0 {
            out.push_str(&format!(
                "Not counted above: {} hunks ({} lines) Yonk left in files git conflicted \
                 without markers (binary or `-merge`, such as a lockfile).\n",
                m.hunks, m.lines
            ));
        }
        out
    }

    /// Add `git_hunks`, `yonk_hunks`, `git_conflict_lines`,
    /// `yonk_conflict_lines`, `yonk_hunks_git_markerless` and
    /// `yonk_conflict_lines_git_markerless` (ints) to the `--json` document's
    /// `summary` (the repo replayed) and to each `merges` entry.
    pub fn add_to_json(&self, doc: &mut Value, records: &[MergeRecord]) {
        let fields = |t: HunkTotals| {
            [
                ("git_hunks", json!(t.git.hunks)),
                ("yonk_hunks", json!(t.yonk.hunks)),
                ("git_conflict_lines", json!(t.git.lines)),
                ("yonk_conflict_lines", json!(t.yonk.lines)),
                (
                    "yonk_hunks_git_markerless",
                    json!(t.yonk_git_markerless.hunks),
                ),
                (
                    "yonk_conflict_lines_git_markerless",
                    json!(t.yonk_git_markerless.lines),
                ),
            ]
        };
        if let Some(summary) = doc.get_mut("summary").and_then(Value::as_object_mut) {
            for (k, v) in fields(self.totals(records)) {
                summary.insert(k.into(), v);
            }
        }
        if let Some(merges) = doc.get_mut("merges").and_then(Value::as_array_mut) {
            for (entry, r) in merges.iter_mut().zip(records) {
                if let Some(obj) = entry.as_object_mut() {
                    for (k, v) in fields(self.merge(&r.commit)) {
                        obj.insert(k.into(), v);
                    }
                }
            }
        }
    }
}

/// Hunks in each conflicted file of one run. Best effort: a file that can't
/// be read counts 0.
fn count_view(view: &MergeView<'_>) -> FileCounts {
    let mut out = FileCounts::new();
    if view.conflicted.is_empty() {
        return out;
    }
    let sizes = marker_sizes(view);
    for path in view.conflicted {
        let size = sizes.get(path).copied().unwrap_or(DEFAULT_MARKER_SIZE);
        let count = std::fs::read(view.worktree.join(path))
            .map(|text| count_hunks(&text, size))
            .unwrap_or_default();
        out.insert(path.clone(), count);
    }
    out
}

/// Each conflicted file's `conflict-marker-size`, in one `git check-attr`.
fn marker_sizes(view: &MergeView<'_>) -> HashMap<String, usize> {
    let mut cmd = view.git();
    cmd.args(["check-attr", "-z", "conflict-marker-size", "--"])
        .args(view.conflicted);
    let Ok(out) = cmd.output() else {
        return HashMap::new();
    };
    if !out.status.success() {
        return HashMap::new();
    }
    parse_check_attr(&out.stdout)
}

/// `git check-attr -z` output (`<path>\0<attr>\0<value>\0`...): path ->
/// marker size, for values that are positive numbers.
fn parse_check_attr(stdout: &[u8]) -> HashMap<String, usize> {
    let fields: Vec<&[u8]> = stdout.split(|&b| b == 0).collect();
    fields
        .chunks_exact(3)
        .filter_map(|f| {
            let size: usize = std::str::from_utf8(f[2]).ok()?.parse().ok()?;
            (size > 0).then(|| (String::from_utf8_lossy(f[0]).into_owned(), size))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_blocks_and_lines() {
        let cases: &[(&str, usize, usize, usize)] = &[
            ("plain\ntext\n", 7, 0, 0),
            (
                "a\n<<<<<<< ours\nb\n=======\nc\nd\n>>>>>>> theirs\ne\n",
                7,
                1,
                3,
            ),
            // diff3: the base section is not counted.
            (
                "<<<<<<< o\nx\n||||||| base\nold\n=======\ny\n>>>>>>> t\n",
                7,
                1,
                2,
            ),
            // Marker size 10: a 7-long marker inside is content.
            (
                "<<<<<<<<<< o\n<<<<<<< x\n==========\n>>>>>>> y\n>>>>>>>>>> t\n",
                10,
                1,
                2,
            ),
            // ...and 7-long markers alone are not a block at size 10.
            ("<<<<<<< o\na\n=======\nb\n>>>>>>> t\n", 10, 0, 0),
            // An unterminated block is not counted; CRLF works.
            (
                "<<<<<<< o\r\na\r\n=======\r\nb\r\n>>>>>>> t\r\n<<<<<<< o\nx\n",
                7,
                1,
                2,
            ),
        ];
        for &(text, size, hunks, lines) in cases {
            assert_eq!(
                count_hunks(text.as_bytes(), size),
                HunkCount { hunks, lines },
                "{text:?}"
            );
        }
    }

    #[test]
    fn check_attr_parsing() {
        let out = b"a.txt\0conflict-marker-size\x0010\0b.py\0conflict-marker-size\0unspecified\0";
        let m = parse_check_attr(out);
        assert_eq!(m.get("a.txt"), Some(&10));
        assert_eq!(m.get("b.py"), None);
    }

    /// Bead yonk-ops0: Yonk's hunks in a file git conflicted without
    /// markers (nest's `package-lock.json` under `-merge`) are reported
    /// apart, not added to Yonk's totals; a file only Yonk conflicted (a
    /// caught break) still counts.
    #[test]
    fn files_git_left_without_markers_are_counted_apart() {
        let c = |hunks, lines| HunkCount { hunks, lines };
        let files = |v: &[(&str, HunkCount)]| -> FileCounts {
            v.iter().map(|(p, n)| (p.to_string(), *n)).collect()
        };
        let mut h = Hunks::default();
        h.by_merge.insert(
            "m1".into(),
            (
                files(&[("package-lock.json", c(0, 0)), ("a.ts", c(1, 4))]),
                files(&[
                    ("package-lock.json", c(162, 5531)),
                    ("a.ts", c(1, 2)),
                    ("b.ts", c(1, 10)),
                ]),
            ),
        );
        let t = h.merge("m1");
        assert_eq!(t.git, c(1, 4));
        assert_eq!(t.yonk, c(2, 12));
        assert_eq!(t.yonk_git_markerless, c(162, 5531));
        assert_eq!(h.merge("other"), HunkTotals::default());
    }
}
