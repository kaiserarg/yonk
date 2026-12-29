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
//! 7), with a line of N `=` between them; its lines are ours' and theirs'
//! lines, without the markers and without a diff3 base section. A file
//! conflicted without markers (delete vs change, binary) counts as 0 hunks.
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
/// `c`, then nothing or (except `=`, which never has a label) a space.
fn is_marker(line: &[u8], c: u8, size: usize) -> bool {
    line.len() >= size
        && line[..size].iter().all(|&b| b == c)
        && match line.get(size) {
            None => true,
            Some(b' ') => c != b'=',
            Some(_) => false,
        }
}

/// Where in a conflict block a line is.
#[derive(Clone, Copy)]
enum At {
    Out,
    Ours,
    Base,
    Theirs,
}

/// Count the conflict blocks of `text` with markers of `size`. A marker
/// counts only where it can come next (as in `yonk conflicts`); elsewhere in
/// a block it is content, like a `=======` Markdown heading in theirs. A
/// block left open at the end of the file is not counted.
pub fn count_hunks(text: &[u8], size: usize) -> HunkCount {
    let size = size.max(1);
    let mut count = HunkCount::default();
    let mut at = At::Out;
    // Ours' and theirs' lines in the open block so far.
    let mut lines = 0;
    for raw in text.split_inclusive(|&b| b == b'\n') {
        let mut line = raw.strip_suffix(b"\n").unwrap_or(raw);
        line = line.strip_suffix(b"\r").unwrap_or(line);
        let is = |c| is_marker(line, c, size);
        match at {
            At::Out if is(b'<') => {
                at = At::Ours;
                lines = 0;
            }
            At::Ours if is(b'|') => at = At::Base,
            At::Ours | At::Base if is(b'=') => at = At::Theirs,
            At::Theirs if is(b'>') => {
                count.hunks += 1;
                count.lines += lines;
                at = At::Out;
            }
            At::Ours | At::Theirs => lines += 1,
            At::Out | At::Base => {}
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
            // A marker line where that marker can't come is content: a
            // `=======` heading in theirs, a `|||||||` in theirs, a
            // `>>>>>>>` in ours, and a `=======` with a label.
            (
                "<<<<<<< o\nTitle\n=======\nText\n=======\nb\n>>>>>>> t\n",
                7,
                1,
                4,
            ),
            (
                "<<<<<<< o\na\n=======\nb\n||||||| x\nc\n>>>>>>> t\n",
                7,
                1,
                4,
            ),
            (
                "<<<<<<< o\na\n>>>>>>> q\nb\n=======\nc\n>>>>>>> t\n",
                7,
                1,
                4,
            ),
            ("<<<<<<< o\n======= x\na\n=======\nb\n>>>>>>> t\n", 7, 1, 3),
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

/// Properties of the counter against a model: the generator writes down each
/// conflict's closing line and size as it renders, never by scanning the text.
#[cfg(test)]
mod properties {
    use super::*;
    use proptest::{
        prelude::*,
        strategy::ValueTree,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use yonk_core::line::{merge_lines_with_options, ConflictStyle, Labels, MergeOptions};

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

    fn style() -> impl Strategy<Value = ConflictStyle> {
        prop_oneof![
            Just(ConflictStyle::Merge),
            Just(ConflictStyle::Diff3),
            Just(ConflictStyle::Zdiff3),
        ]
    }

    /// What a content line is drawn from: a kind and a detail (which word,
    /// which character), turned into text by [`Case::content`].
    type Draw = (u8, u8);

    fn draws(max: usize) -> impl Strategy<Value = Vec<Draw>> {
        prop::collection::vec((0u8..10, any::<u8>()), 0..max)
    }

    /// One conflict: which markers have a label, then the lines before it,
    /// ours, base, theirs, and the lines zdiff3 moved out of either end.
    type Block = (u8, [Vec<Draw>; 4], [Vec<Draw>; 2]);

    fn block() -> impl Strategy<Value = Block> {
        (
            any::<u8>(),
            [draws(4), draws(5), draws(5), draws(5)],
            [draws(3), draws(3)],
        )
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Place {
        Outside,
        Ours,
        Base,
        Theirs,
        /// In a conflict that is never closed.
        Unfinished,
    }

    #[derive(Debug, Clone)]
    struct Case {
        lines: Vec<String>,
        size: usize,
        style: ConflictStyle,
        crlf: bool,
        final_newline: bool,
        /// Per conflict: the index of its closing line, its content lines.
        closes: Vec<(usize, usize)>,
        heading_inside: bool,
        heading_outside: bool,
        other_size: bool,
        unfinished: bool,
    }

    impl Case {
        /// The first `n` lines as a text.
        fn text(&self, n: usize) -> String {
            let eol = if self.crlf { "\r\n" } else { "\n" };
            let mut s = String::new();
            for (i, line) in self.lines[..n].iter().enumerate() {
                s += line;
                if self.final_newline || i + 1 < self.lines.len() {
                    s += eol;
                }
            }
            s
        }

        /// What the counter should say of the first `n` lines.
        fn expected(&self, n: usize) -> HunkCount {
            let mut count = HunkCount::default();
            for &(_, lines) in self.closes.iter().filter(|(at, _)| *at < n) {
                count += HunkCount { hunks: 1, lines };
            }
            count
        }

        /// Marker characters that are plain content at `place` even alone on
        /// a line at full size. The others are left out because such a text
        /// is ambiguous: without the three inputs nothing tells a `=======`
        /// heading in a diff3 ours or base from the separator, a `>>>>>>>`
        /// in theirs from the end, or a `<<<<<<<` outside from a start.
        fn safe_markers(&self, place: Place) -> &'static [char] {
            match place {
                Place::Outside => &['=', '|', '>'],
                Place::Ours if self.style == ConflictStyle::Merge => &['<', '='],
                Place::Ours => &['<'],
                Place::Base => &['|', '<', '>'],
                Place::Theirs => &['=', '|', '<'],
                Place::Unfinished => &[],
            }
        }

        fn content(&mut self, place: Place, draws: &[Draw]) {
            for &(kind, which) in draws {
                let w = usize::from(which);
                let c = ['<', '|', '=', '>'][w % 4];
                let n = self.size;
                let line = match kind {
                    0..=2 => ["a", "let x = 1;", "Title", "é"][w % 4].to_owned(),
                    3 => String::new(),
                    4 => format!(" {}", c.to_string().repeat(n)),
                    // A marker with text right behind it, or a labelled `=`.
                    5 if c == '=' => format!("{} x", "=".repeat(n)),
                    5 => format!("{}x", c.to_string().repeat(n)),
                    6 | 7 => {
                        self.other_size = true;
                        let other = [n - 1, n + 1, if n == 7 { 8 } else { 7 }][w / 4 % 3];
                        let label = if w / 12 % 2 == 0 { "" } else { " x" };
                        c.to_string().repeat(other) + label
                    }
                    _ => match self.safe_markers(place) {
                        [] => "b".to_owned(),
                        safe => {
                            let c = safe[w % safe.len()];
                            if c == '=' {
                                self.heading_outside |= place == Place::Outside;
                                self.heading_inside |= place != Place::Outside;
                            }
                            let label = if c == '=' || w / 4 % 2 == 0 { "" } else { " x" };
                            c.to_string().repeat(n) + label
                        }
                    },
                };
                self.lines.push(line);
            }
        }

        fn marker(&mut self, c: char, label: bool) {
            let label = if label { " some label" } else { "" };
            self.lines.push(c.to_string().repeat(self.size) + label);
        }

        fn conflict(&mut self, (labels, [before, ours, base, theirs], shared): &Block) {
            let zdiff3 = self.style == ConflictStyle::Zdiff3;
            self.content(Place::Outside, before);
            if zdiff3 {
                self.content(Place::Outside, &shared[0]);
            }
            self.marker('<', labels & 1 != 0);
            self.content(Place::Ours, ours);
            if self.style != ConflictStyle::Merge {
                self.marker('|', labels & 2 != 0);
                self.content(Place::Base, base);
            }
            self.marker('=', false);
            self.content(Place::Theirs, theirs);
            self.closes
                .push((self.lines.len(), ours.len() + theirs.len()));
            self.marker('>', labels & 4 != 0);
            if zdiff3 {
                self.content(Place::Outside, &shared[1]);
            }
        }

        /// A conflict cut off after `sections` of its markers.
        fn cut_off(&mut self, sections: &[char], (labels, parts, _): &Block) {
            self.unfinished = true;
            for (&c, part) in sections.iter().zip(parts) {
                self.marker(c, c != '=' && labels & 1 != 0);
                self.content(Place::Unfinished, part);
            }
        }
    }

    fn case() -> impl Strategy<Value = Case> {
        let cut_off = prop_oneof![
            Just(&['<'][..]),
            Just(&['<', '='][..]),
            Just(&['<', '|', '='][..]),
        ];
        (
            (5usize..=20, style(), any::<bool>(), any::<bool>()),
            prop::collection::vec(block(), 0..=6),
            draws(4),
            // Last only: an open block would swallow what follows it.
            prop::option::of((cut_off, block())),
        )
            .prop_map(|((size, style, crlf, final_newline), blocks, after, cut)| {
                let mut c = Case {
                    lines: Vec::new(),
                    size,
                    style,
                    crlf,
                    final_newline,
                    closes: Vec::new(),
                    heading_inside: false,
                    heading_outside: false,
                    other_size: false,
                    unfinished: false,
                };
                for b in &blocks {
                    c.conflict(b);
                }
                c.content(Place::Outside, &after);
                if let Some((sections, b)) = &cut {
                    c.cut_off(sections, b);
                }
                c
            })
    }

    fn garbage() -> impl Strategy<Value = Vec<u8>> {
        let run = prop_oneof![
            6 => (prop::sample::select(&b"<|=>"[..]), 1usize..22)
                .prop_map(|(c, n)| vec![c; n]),
            6 => prop::sample::select(&b" \r\n\n\n\0"[..]).prop_map(|c| vec![c]),
            1 => prop::collection::vec(any::<u8>(), 1..4),
        ];
        prop::collection::vec(run, 0..60).prop_map(|runs| runs.concat())
    }

    /// A small text of plain words, and edits of it: per line keep, drop,
    /// replace, or insert before it.
    fn versions() -> impl Strategy<Value = [Vec<u8>; 3]> {
        let row = (0u8..6, 0u8..8, 0u8..8);
        prop::collection::vec(row, 1..16).prop_map(|rows| {
            let mut out = [Vec::new(), Vec::new(), Vec::new()];
            for (word, ours, theirs) in rows {
                out[0].push(word);
                for (side, edit) in [(1, ours), (2, theirs)] {
                    match edit {
                        0..=3 => out[side].push(word),
                        4 => {}
                        5 | 6 => out[side].push(edit + 1),
                        _ => out[side].extend([8, word]),
                    }
                }
            }
            out
        })
    }

    fn check_attr_value() -> impl Strategy<Value = String> {
        prop_oneof![
            4 => (1usize..=1000).prop_map(|n| n.to_string()),
            1 => prop::sample::select(vec!["0", "-3", "unspecified", "set", "10x"])
                .prop_map(str::to_owned),
        ]
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn count_equals_model(c in case()) {
            let n = c.lines.len();
            prop_assert_eq!(count_hunks(c.text(n).as_bytes(), c.size), c.expected(n));
        }

        #[test]
        fn cut_at_a_line_equals_model(c in case(), cut in any::<prop::sample::Index>()) {
            let n = cut.index(c.lines.len() + 1);
            prop_assert_eq!(count_hunks(c.text(n).as_bytes(), c.size), c.expected(n));
        }

        /// Bytes cut anywhere, even in a character. Only bounds are checked:
        /// a cut can turn a longer decoy into a real marker.
        #[test]
        fn never_panics_on_garbage(
            c in case(),
            cut in any::<prop::sample::Index>(),
            noise in garbage(),
            size in prop_oneof![9 => 0usize..=25, 1 => Just(usize::MAX)],
        ) {
            let text = c.text(c.lines.len());
            let cut = &text.as_bytes()[..cut.index(text.len() + 1)];
            for (bytes, size) in [(cut, c.size), (cut, size), (&noise[..], size)] {
                let count = count_hunks(bytes, size);
                let lines = bytes.split_inclusive(|&b| b == b'\n').count();
                prop_assert!(3 * count.hunks + count.lines <= lines, "{:?}", count);
                prop_assert!(parse_check_attr(bytes).values().all(|n| *n > 0));
            }
        }

        /// An oracle that shares no code with the counter: the line merge
        /// says how many conflicts it wrote.
        #[test]
        fn equals_conflicts_yonk_writes(
            versions in versions(),
            style in style(),
            marker_size in 5usize..=20,
            crlf in any::<bool>(),
            final_newline in any::<bool>(),
        ) {
            let eol = if crlf { "\r\n" } else { "\n" };
            let [base, ours, theirs] = versions.map(|words| {
                let words: Vec<String> = words.iter().map(|w| format!("word{w}")).collect();
                let end = if final_newline && !words.is_empty() { eol } else { "" };
                words.join(eol) + end
            });
            let opts = MergeOptions { style, marker_size, ..Default::default() };
            let merge = merge_lines_with_options(&base, &ours, &theirs, &Labels::default(), &opts);
            prop_assert_eq!(
                count_hunks(merge.text.as_bytes(), marker_size).hunks,
                merge.conflicts,
                "{:?}", merge.text
            );
        }

        #[test]
        fn check_attr_round_trip(
            attrs in prop::collection::btree_map("[a-c é:\n/.]{1,8}", check_attr_value(), 0..8),
        ) {
            let out: String = attrs
                .iter()
                .map(|(path, value)| format!("{path}\0conflict-marker-size\0{value}\0"))
                .collect();
            let want: HashMap<String, usize> = attrs
                .into_iter()
                .filter_map(|(path, v)| Some((path, v.parse().ok().filter(|n| *n > 0)?)))
                .collect();
            prop_assert_eq!(parse_check_attr(out.as_bytes()), want);
        }
    }

    /// Not vacuous: every shape the properties are about turns up often.
    #[test]
    fn generator_reaches_the_counter() {
        let mut runner = TestRunner::new(config());
        let (cases, merges) = (case(), (versions(), style()));
        let mut seen = BTreeMap::<&str, usize>::new();
        let (mut hunks, mut written) = (0, 0);
        for _ in 0..256 {
            let c = cases.new_tree(&mut runner).expect("a case").current();
            for (what, hit) in [
                ("merge", c.style == ConflictStyle::Merge),
                ("diff3", c.style == ConflictStyle::Diff3),
                ("zdiff3", c.style == ConflictStyle::Zdiff3),
                ("crlf", c.crlf),
                ("no conflict", c.closes.is_empty()),
                ("2+ conflicts", c.closes.len() > 1),
                ("heading inside", c.heading_inside),
                ("heading outside", c.heading_outside),
                ("other size", c.other_size),
                ("unfinished", c.unfinished),
            ] {
                *seen.entry(what).or_default() += usize::from(hit);
            }
            hunks += count_hunks(c.text(c.lines.len()).as_bytes(), c.size).hunks;

            let (versions, style) = merges.new_tree(&mut runner).expect("a merge").current();
            let [b, o, t] =
                versions.map(|v| v.iter().map(|w| format!("word{w}\n")).collect::<String>());
            let opts = MergeOptions {
                style,
                ..Default::default()
            };
            written += merge_lines_with_options(&b, &o, &t, &Labels::default(), &opts).conflicts;
        }
        assert!(seen.values().all(|n| *n >= 20), "{seen:?}");
        assert!(hunks >= 100 && written >= 100, "{hunks} {written}");
    }
}
