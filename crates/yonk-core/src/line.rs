//! Line-level 3-way merge (diff3), in pure Rust. Owned by `swarm/seed/010-line-merge.md`.
//!
//! This replaces shelling out to `git merge-file`. It is used for files Yonk
//! can't parse and, later, inside entities that both sides changed.
//!
//! The algorithm is a port of git's xdiff merge (`xdl_merge`, Myers diff,
//! no `XDF_NEED_MINIMAL`), so the output is byte-identical to
//! `git merge-file`, except when a decorator stack fails post-merge validation,
//! or when `zdiff3` moves an unterminated last line out of a conflict: git glues
//! the opening marker to that line, and here it starts its own.
//!
//! 1. Lines (including their terminator) are interned to integer ids, and
//!    base->ours and base->theirs are diffed like xdiff's `xdl_do_diff`: the
//!    common prefix and suffix are trimmed, lines with no match (and
//!    many-match lines among them) are discarded up front
//!    (`xdl_cleanup_records`), and the rest is diffed with Myers' O(ND)
//!    algorithm in linear space, split by split as `xdl_split` does. Each
//!    change group is then slid down as far as it can go, like xdiff's
//!    `xdl_change_compact` (git merge-file uses no indent heuristic).
//! 2. Hunks from the two diffs are paired as `xdl_do_merge` does: hunks
//!    whose base ranges overlap *or touch* conflict unless they are the very
//!    same change, which is skipped; one-sided hunks take that side; regions
//!    that touch in ours or theirs are joined.
//! 3. In the default `merge` style, each conflict is refined by diffing ours
//!    against theirs so lines both sides share are not shown as conflicting,
//!    and conflicts separated by at most three lines, or by lines with no
//!    letters or digits, are joined again (git's `XDL_MERGE_ZEALOUS_ALNUM`,
//!    which `git merge-file` uses). With [`MergeLevel::Zealous`], only
//!    conflicts at most three lines apart are joined, as `git merge` does
//!    (its `ll_merge` asks for `XDL_MERGE_ZEALOUS`).
//!    The `diff3` style skips this step, since it must show the base. The
//!    `zdiff3` style shows the base too, but first moves lines that ours and
//!    theirs share at the start or end of a conflict out of it (git's
//!    `xdl_refine_zdiff3_conflicts`).
//!
//! Like xdiff, the Myers search has a cost limit (`max(256, ~sqrt(N))` edit
//! steps per split) and, past 256 steps, a heuristic that takes a diagonal
//! ending in a long run of matching lines: then the split point is not the
//! optimal middle snake. Pathological inputs such as shuffled files then
//! diff in near-linear time. The result is still a valid (only possibly
//! longer) edit script, so it can only cause more conflicts, never a wrong
//! clean merge.
//!
//! With [`DiffAlgorithm::Histogram`], both diffs (and the refinement of
//! conflicts) use a port of xdiff's histogram diff (`xhistogram.c`) instead,
//! which is what `git merge` runs: merge-ort hardcodes histogram. Myers stays
//! the default so `merge_lines` keeps matching `git merge-file`; the merge
//! driver (`yonk merge`) asks for histogram, since it stands in for `git
//! merge`. The two can disagree on clean vs conflict when both sides made
//! the same edit but Myers lines it up with different base lines in each
//! diff.
//!
//! Lines are copied byte for byte, so LF / CRLF endings and a missing final
//! newline are preserved. Conflict markers use CRLF when the surrounding lines
//! do, as git does.

use std::collections::HashMap;

/// Smallest cost limit for one Myers split, as xdiff's `XDL_MAX_COST_MIN`.
const MAX_COST_MIN: usize = 256;

/// Length of git's default conflict markers (`<<<<<<<`).
pub const DEFAULT_MARKER_SIZE: usize = 7;

/// Names written after the conflict markers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Labels {
    /// Written after `<<<<<<<`.
    pub ours: String,
    /// Written after `|||||||` (diff3 and zdiff3 styles only).
    pub base: String,
    /// Written after `>>>>>>>`.
    pub theirs: String,
}

impl Default for Labels {
    fn default() -> Self {
        Self {
            ours: "ours".into(),
            base: "base".into(),
            theirs: "theirs".into(),
        }
    }
}

/// How conflicts are written, like git's `merge.conflictStyle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConflictStyle {
    /// `<<<<<<<` ours `=======` theirs `>>>>>>>` (git's default).
    #[default]
    Merge,
    /// Like `Merge`, plus a `|||||||` section with the base lines.
    Diff3,
    /// Like `Diff3`, but lines that ours and theirs share at the start or
    /// end of a conflict are moved out of it (git's `zdiff3`).
    Zdiff3,
}

/// Which line diff the merge runs, like git's `diff.algorithm`.
///
/// The two git commands that merge files line by line disagree here:
/// `git merge-file` uses Myers unless told otherwise, while `git merge` (the
/// `ort` strategy, git's default since 2.34) always uses histogram. On the
/// same three versions they can then differ on whether the file merges
/// cleanly: Myers may line up an edit that both sides made identically with
/// different base lines in each diff (for example, which blank line an
/// inserted paragraph goes before), so the identical change shows up as a
/// conflict whose two sides are the same text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffAlgorithm {
    /// xdiff's Myers diff without `XDF_NEED_MINIMAL`: what `git merge-file`
    /// runs by default.
    #[default]
    Myers,
    /// xdiff's histogram diff: what `git merge` runs (`merge-ort` hardcodes
    /// it), and `git merge-file --diff-algorithm=histogram` (git 2.44+).
    Histogram,
}

/// How eagerly neighbouring conflicts are joined in the `merge` style, like
/// xdiff's merge level. Both levels split conflicts on the lines ours and
/// theirs share and then join conflicts at most three lines apart; they
/// differ only on longer gaps made of lines with no letters or digits. The
/// level changes how conflict hunks are grouped, never whether the merge is
/// clean, and the `diff3` and `zdiff3` styles ignore it (as git does).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MergeLevel {
    /// xdiff's `XDL_MERGE_ZEALOUS_ALNUM`: also join conflicts separated only
    /// by lines with no ASCII letters or digits (blank lines, braces). This
    /// is what `git merge-file` uses.
    #[default]
    ZealousAlnum,
    /// xdiff's `XDL_MERGE_ZEALOUS`: what `git merge` uses (`ll_merge`, for
    /// merge-ort and the other strategies), so a merge driver standing in
    /// for it groups conflict hunks byte for byte like it.
    Zealous,
}

/// Largest conflict-marker size honoured; larger requests are capped.
pub const MAX_MARKER_SIZE: usize = 1024;

/// Options for [`merge_lines_with_options`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergeOptions {
    /// How conflicts are written (git's `merge.conflictStyle`).
    pub style: ConflictStyle,
    /// Length of each conflict marker (git's `conflict-marker-size`, `%L` in
    /// a merge driver). `0` means the default of 7; sizes above
    /// [`MAX_MARKER_SIZE`] are capped so a bad `%L` can't exhaust memory.
    pub marker_size: usize,
    /// The line diff used for base->ours, base->theirs and for refining
    /// conflicts. The default, Myers, matches `git merge-file`;
    /// [`DiffAlgorithm::Histogram`] matches `git merge`.
    pub diff_algorithm: DiffAlgorithm,
    /// How neighbouring conflicts are joined in the `merge` style. The
    /// default matches `git merge-file`; [`MergeLevel::Zealous`] matches
    /// `git merge`.
    pub level: MergeLevel,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            style: ConflictStyle::Merge,
            marker_size: DEFAULT_MARKER_SIZE,
            diff_algorithm: DiffAlgorithm::Myers,
            level: MergeLevel::ZealousAlnum,
        }
    }
}

/// Result of a line-level merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineMerge {
    /// The merged text, with conflict markers if `conflicts > 0`.
    pub text: String,
    /// Number of conflict blocks in `text`.
    pub conflicts: usize,
}

impl LineMerge {
    /// True when the merge produced no conflicts.
    pub fn is_clean(&self) -> bool {
        self.conflicts == 0
    }
}

/// Merge `ours` and `theirs` against their common ancestor `base`, line by
/// line, writing conflicts in git's default `merge` style.
pub fn merge_lines(base: &str, ours: &str, theirs: &str, labels: &Labels) -> LineMerge {
    merge_lines_with_style(base, ours, theirs, labels, ConflictStyle::Merge)
}

/// [`merge_lines`] with a choice of conflict style.
pub fn merge_lines_with_style(
    base: &str,
    ours: &str,
    theirs: &str,
    labels: &Labels,
    style: ConflictStyle,
) -> LineMerge {
    let opts = MergeOptions {
        style,
        ..MergeOptions::default()
    };
    merge_lines_with_options(base, ours, theirs, labels, &opts)
}

/// [`merge_lines`] with a choice of conflict style and marker size.
pub fn merge_lines_with_options(
    base: &str,
    ours: &str,
    theirs: &str,
    labels: &Labels,
    opts: &MergeOptions,
) -> LineMerge {
    merge_inner(base, ours, theirs, labels, opts, true)
}
fn merge_inner(
    base: &str,
    ours: &str,
    theirs: &str,
    labels: &Labels,
    opts: &MergeOptions,
    guard: bool,
) -> LineMerge {
    // Trivial cases, as git handles them: nothing to diff.
    if ours == theirs || theirs == base {
        return clean(ours);
    }
    if ours == base {
        return clean(theirs);
    }

    let b: Vec<&str> = base.split_inclusive('\n').collect();
    let o: Vec<&str> = ours.split_inclusive('\n').collect();
    let t: Vec<&str> = theirs.split_inclusive('\n').collect();

    let mut interner: HashMap<&str, u32> = HashMap::with_capacity(b.len() + o.len() / 4 + 8);
    let bi = intern(&mut interner, &b);
    let oi = intern(&mut interner, &o);
    let ti = intern(&mut interner, &t);

    let alg = opts.diff_algorithm;
    let (ho, ht) = (diff_alg(&bi, &oi, alg), diff_alg(&bi, &ti, alg));
    let Some(mut changes) = combine(&ho, &ht, bi.len(), &oi, &ti) else {
        // Not reachable with valid diffs; one conflict over everything is
        // coarse but can never be a wrong clean merge.
        let whole = Change {
            mode: Mode::Conflict,
            b: (0, b.len()),
            o: (0, o.len()),
            t: (0, t.len()),
        };
        return render(&b, &o, &t, &[whole], labels, opts);
    };
    match opts.style {
        ConflictStyle::Merge => {
            changes = refine_conflicts(changes, &oi, &ti, alg);
            changes = simplify_conflicts(changes, &o, opts.level);
        }
        ConflictStyle::Zdiff3 => trim_conflicts(&mut changes, &oi, &ti),
        ConflictStyle::Diff3 => {}
    }
    if guard
        && changes.iter().all(|c| c.mode != Mode::Conflict)
        && b.iter().any(|l| l.trim_start().starts_with('@'))
    {
        decorator_guard::guard(&b, &o, &t, &ho, &ht, &mut changes, opts);
    }
    render(&b, &o, &t, &changes, labels, opts)
}

// xdiff can discard a shared deletion and accept a moved copy, or take
// insertions at opposite ends of a stack independently.
mod decorator_guard {
    use super::*;

    #[derive(PartialEq)]
    struct Entry<'a> {
        name: &'a str,
        text: String,
    }
    struct Run<'a> {
        start: usize,
        end: usize,
        entries: Vec<Entry<'a>>,
    }

    fn call_end(lines: &[&str], start: usize) -> Option<usize> {
        let mut stack = Vec::new();
        let mut quote = None;
        let mut block = false;
        for (i, line) in lines.iter().enumerate().skip(start) {
            let mut s = line.as_bytes();
            while let Some((&c, rest)) = s.split_first() {
                if block {
                    if let Some(after) = s.strip_prefix(b"*/") {
                        block = false;
                        s = after;
                    } else {
                        s = rest;
                    }
                } else if let Some((q, n)) = quote {
                    if c == b'\\' {
                        s = rest.get(1..).unwrap_or_default();
                    } else if s.get(..n) == [q; 3].get(..n) {
                        quote = None;
                        s = s.get(n..)?;
                    } else {
                        s = rest;
                    }
                } else if c == b'#' || s.starts_with(b"//") {
                    break;
                } else if let Some(after) = s.strip_prefix(b"/*") {
                    block = true;
                    s = after;
                } else if matches!(c, b'\'' | b'"' | b'`') {
                    let n = if s.starts_with(&[c; 3]) { 3 } else { 1 };
                    quote = Some((c, n));
                    s = s.get(n..)?;
                } else {
                    match c {
                        b'(' => stack.push(b')'),
                        b'[' => stack.push(b']'),
                        b'{' => stack.push(b'}'),
                        b')' | b']' | b'}' => {
                            if stack.pop() != Some(c) {
                                return None;
                            }
                            if stack.is_empty() {
                                return Some(i + 1);
                            }
                        }
                        _ => {}
                    }
                    s = rest;
                }
            }
        }
        None
    }

    fn entry<'a>(lines: &[&'a str], i: usize) -> Option<(&'a str, usize)> {
        let s = lines.get(i)?.trim().strip_prefix('@')?;
        let end = s
            .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '$')))
            .unwrap_or(s.len());
        let (name, tail) = s.split_at(end);
        if name
            .split('.')
            .any(|p| p.chars().next().map_or(true, |c| c.is_numeric()))
        {
            return None;
        }
        if tail.starts_with('(') {
            return Some((name, call_end(lines, i)?));
        }
        let comment = tail.trim_start();
        (tail.is_empty()
            || (tail != comment && (comment.starts_with('#') || comment.starts_with("//"))))
        .then_some((name, i + 1))
    }

    fn runs<'a>(lines: &[&'a str]) -> HashMap<usize, Run<'a>> {
        let mut result = HashMap::new();
        let mut i = 0;
        while i < lines.len() {
            let start = i;
            let mut entries = Vec::new();
            while let Some((name, end)) = entry(lines, i) {
                entries.push(Entry {
                    name,
                    text: lines[i..end].concat(),
                });
                i = end;
            }
            if i > start {
                result.insert(
                    i,
                    Run {
                        start,
                        end: i,
                        entries,
                    },
                );
            }
            i += 1;
        }
        result
    }

    // Anchor on the following definition, including EOF for isolated headers.
    // Within a replacement, count back from its end and require a matching run.
    fn mapped<'a>(hunks: &[Hunk], i: usize, runs: &mut HashMap<usize, Run<'a>>) -> Option<Run<'a>> {
        let n = hunks.partition_point(|h| h.a0 <= i);
        let end = if let Some(h) = n.checked_sub(1).and_then(|j| hunks.get(j)) {
            if i < h.a1 {
                let guess = h.b1.checked_sub(h.a1 - i)?;
                if guess < h.b0 {
                    return None;
                }
                return runs.remove(&guess);
            }
            h.b1 + (i - h.a1)
        } else {
            i
        };
        Some(runs.remove(&end).unwrap_or(Run {
            start: end,
            end,
            entries: Vec::new(),
        }))
    }

    fn violates(lists: [&[Entry]; 4], opts: &MergeOptions) -> bool {
        let mut names: HashMap<_, [Vec<&str>; 4]> = HashMap::new();
        for (i, list) in lists.iter().enumerate() {
            for e in *list {
                names.entry(e.name).or_default()[i].push(&e.text);
            }
        }
        let mut repeated = std::collections::HashSet::new();
        for (name, [b, o, t, _]) in names {
            if b.is_empty() && !o.is_empty() && !t.is_empty() && o != t {
                return true;
            }
            // Variable multiplicity (e.g. click.option) makes occurrence numbers unstable.
            if b.len().max(o.len()).max(t.len()) > 1 && !(b.len() == o.len() && o.len() == t.len())
            {
                repeated.insert(name);
            }
        }
        let mut keys = std::collections::HashSet::new();
        let maps = lists.map(|list| {
            let mut counts = HashMap::new();
            let mut positions = HashMap::new();
            for (i, e) in list.iter().enumerate() {
                let id = if repeated.contains(e.name) {
                    e.text.as_str()
                } else {
                    e.name
                };
                let n = counts.entry(id).or_insert(0usize);
                let key = (id, *n);
                *n += 1;
                keys.insert(key);
                positions.insert(key, (i, e.text.as_str()));
            }
            positions
        });
        for k in &keys {
            let [b, o, t, out] = maps.each_ref().map(|m| m.get(k).map(|x| x.1));
            if o == t || t == b {
                if out != o {
                    return true;
                }
            } else if o == b {
                if out != t {
                    return true;
                }
            } else if let (Some(b), Some(o), Some(t), Some(out)) = (b, o, t, out) {
                // Allow independent edits within a multiline call, without re-entering this guard.
                let m = merge_inner(b, o, t, &Labels::default(), opts, false);
                if !m.is_clean() || m.text != out {
                    return true;
                }
            } else {
                return true;
            }
        }
        let [b, o, t] = [&maps[0], &maps[1], &maps[2]].map(|m| {
            let mut order: Vec<_> = keys
                .iter()
                .filter(|k| maps[..3].iter().all(|side| side.contains_key(*k)))
                .collect();
            order.sort_unstable_by_key(|k| m[k].0);
            order
        });
        if o != b && t != b && o != t {
            return true;
        }
        let mut order: Vec<_> = maps[3].keys().collect();
        order.sort_unstable_by_key(|k| maps[3][k].0);
        for (i, x) in order.iter().enumerate() {
            for y in order.iter().skip(i + 1) {
                let reversed = |m: &HashMap<_, (usize, &str)>| matches!((m.get(*x), m.get(*y)), (Some(a), Some(b)) if a.0 > b.0);
                if !reversed(&maps[0]) && (reversed(&maps[1]) || reversed(&maps[2])) {
                    return true;
                }
            }
        }
        false
    }

    fn conflict(changes: &mut Vec<Change>, b: &Run, o: &Run, t: &Run, lengths: [usize; 3]) {
        let touches = |c: &Change| {
            (c.o.0 <= o.end && c.o.1 >= o.start) || (c.t.0 <= t.end && c.t.1 >= t.start)
        };
        let [nb, no, nt] = lengths;
        let Some(i) = changes.iter().position(touches) else {
            *changes = vec![Change {
                mode: Mode::Conflict,
                b: (0, nb),
                o: (0, no),
                t: (0, nt),
            }];
            return;
        };
        let j = changes.iter().rposition(touches).unwrap_or(i);
        let first = changes[i];
        let last = changes[j];
        let (lo, lt) = i
            .checked_sub(1)
            .and_then(|k| changes.get(k))
            .map_or((0, 0), |c| (c.o.1, c.t.1));
        let (ro, rt) = changes.get(j + 1).map_or((no, nt), |c| (c.o.0, c.t.0));
        let left = first
            .o
            .0
            .saturating_sub(o.start)
            .max(first.t.0.saturating_sub(t.start))
            .min(first.o.0 - lo)
            .min(first.t.0 - lt);
        let right = o
            .end
            .saturating_sub(last.o.1)
            .max(t.end.saturating_sub(last.t.1))
            .min(ro - last.o.1)
            .min(rt - last.t.1);
        changes.splice(
            i..=j,
            [Change {
                mode: Mode::Conflict,
                b: (first.b.0.min(b.start), last.b.1.max(b.end)),
                o: (first.o.0 - left, last.o.1 + right),
                t: (first.t.0 - left, last.t.1 + right),
            }],
        );
    }

    pub(super) fn guard(
        b: &[&str],
        o: &[&str],
        t: &[&str],
        ho: &[Hunk],
        ht: &[Hunk],
        changes: &mut Vec<Change>,
        opts: &MergeOptions,
    ) {
        let mut base: Vec<_> = runs(b).into_values().collect();
        base.sort_by_key(|r| r.end);
        let mut ours = runs(o);
        let mut theirs = runs(t);
        // Record output positions for copied ours lines and replacements from theirs.
        let mut output = Vec::new();
        let mut om = vec![None; o.len() + 1];
        let mut tm = vec![None; t.len() + 1];
        let mut pos = 0;
        for c in changes.iter() {
            if c.mode == Mode::Theirs {
                for i in pos..c.o.0 {
                    om[i] = Some(output.len());
                    output.push(o[i]);
                }
                for i in c.t.0..c.t.1 {
                    tm[i] = Some(output.len());
                    output.push(t[i]);
                }
                pos = c.o.1;
            }
        }
        for i in pos..o.len() {
            om[i] = Some(output.len());
            output.push(o[i]);
        }
        om[o.len()] = Some(output.len());
        let merged = runs(&output);
        for br in base.iter().rev() {
            let (Some(or), Some(tr)) = (
                mapped(ho, br.end, &mut ours),
                mapped(ht, br.end, &mut theirs),
            ) else {
                continue;
            };
            if br.entries == or.entries || br.entries == tr.entries || or.entries == tr.entries {
                continue;
            }
            let out = om[or.end]
                .or(tm[tr.end])
                .and_then(|i| merged.get(&i))
                .map_or(&[][..], |r| &r.entries);
            if violates([&br.entries, &or.entries, &tr.entries, out], opts) {
                conflict(changes, br, &or, &tr, [b.len(), o.len(), t.len()]);
            }
        }
    }
}
/// The lines `b` inserted or rewrote relative to `a`, one range of `b`'s
/// line indices (`split_inclusive('\n')`) per hunk of git's (Myers) line
/// diff, in order; a pure deletion gives an empty range.
pub(crate) fn inserted_hunks(a: &str, b: &str) -> Vec<std::ops::Range<usize>> {
    let al: Vec<&str> = a.split_inclusive('\n').collect();
    let bl: Vec<&str> = b.split_inclusive('\n').collect();
    let mut interner: HashMap<&str, u32> = HashMap::with_capacity(al.len() + 8);
    let ai = intern(&mut interner, &al);
    let bi = intern(&mut interner, &bl);
    diff_alg(&ai, &bi, DiffAlgorithm::Myers)
        .iter()
        .map(|h| h.b0..h.b1)
        .collect()
}

/// The hunks of the line diff from `a` to `b` with `alg`: each pair is the
/// range of `a`'s lines (`split_inclusive('\n')` indices) that was replaced
/// by the range of `b`'s lines, in order. An empty first range is a pure
/// insertion, an empty second range a pure deletion.
pub(crate) fn diff_ranges(
    a: &str,
    b: &str,
    alg: DiffAlgorithm,
) -> Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    let al: Vec<&str> = a.split_inclusive('\n').collect();
    let bl: Vec<&str> = b.split_inclusive('\n').collect();
    let mut interner: HashMap<&str, u32> = HashMap::with_capacity(al.len() + 8);
    let ai = intern(&mut interner, &al);
    let bi = intern(&mut interner, &bl);
    diff_alg(&ai, &bi, alg)
        .iter()
        .map(|h| (h.a0..h.a1, h.b0..h.b1))
        .collect()
}

/// The hunks of the line diff from `a` to `b` with `alg`, in order: each
/// pair says `a`'s lines (`split_inclusive('\n')` indices) in the first
/// range became `b`'s lines in the second.
pub(crate) fn diff_hunks(
    a: &str,
    b: &str,
    alg: DiffAlgorithm,
) -> Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    let al: Vec<&str> = a.split_inclusive('\n').collect();
    let bl: Vec<&str> = b.split_inclusive('\n').collect();
    let mut interner: HashMap<&str, u32> = HashMap::with_capacity(al.len() + 8);
    let ai = intern(&mut interner, &al);
    let bi = intern(&mut interner, &bl);
    diff_alg(&ai, &bi, alg)
        .iter()
        .map(|h| (h.a0..h.a1, h.b0..h.b1))
        .collect()
}

/// The hunks from `a` to `b`, as [`diff_ranges`] gives them for lines, for
/// texts cut up in another way.
pub(crate) fn token_hunks(
    a: &[&str],
    b: &[&str],
) -> Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    let mut interner: HashMap<&str, u32> = HashMap::with_capacity(a.len() / 4);
    let ai = intern(&mut interner, a);
    let bi = intern(&mut interner, b);
    diff_alg(&ai, &bi, DiffAlgorithm::Myers)
        .iter()
        .map(|h| (h.a0..h.a1, h.b0..h.b1))
        .collect()
}

/// Map each line to an id shared across all three versions.
fn intern<'a>(table: &mut HashMap<&'a str, u32>, lines: &[&'a str]) -> Vec<u32> {
    lines
        .iter()
        .map(|l| {
            let next = table.len() as u32;
            *table.entry(l).or_insert(next)
        })
        .collect()
}

fn clean(text: &str) -> LineMerge {
    LineMerge {
        text: text.to_owned(),
        conflicts: 0,
    }
}

// ---------------------------------------------------------------------------
// Two-way diff
// ---------------------------------------------------------------------------

/// A changed region: `a[a0..a1]` was replaced by `b[b0..b1]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hunk {
    a0: usize,
    a1: usize,
    b0: usize,
    b1: usize,
}

/// Diff two id sequences into hunks, in order, with Myers.
#[cfg(test)]
fn diff(a: &[u32], b: &[u32]) -> Vec<Hunk> {
    diff_with_cost(a, b, None)
}

/// [`diff`] with an explicit cost limit per Myers split (see
/// [`myers_changes`]).
#[cfg(test)]
fn diff_with_cost(a: &[u32], b: &[u32], max_cost: Option<usize>) -> Vec<Hunk> {
    let (ca, cb) = myers_changes(a, b, max_cost);
    finish_diff(a, b, ca, cb)
}

/// Diff with the chosen algorithm (`xdl_do_diff`, then
/// `xdl_change_compact` on both files and `xdl_build_script`).
fn diff_alg(a: &[u32], b: &[u32], alg: DiffAlgorithm) -> Vec<Hunk> {
    let (mut ca, mut cb) = match alg {
        DiffAlgorithm::Myers => myers_changes(a, b, None),
        DiffAlgorithm::Histogram => histogram_changes(a, b),
    };
    let rediff = alg == DiffAlgorithm::Histogram;
    compact(a, &mut ca, b, &mut cb, rediff);
    compact(b, &mut cb, a, &mut ca, rediff);
    hunks(&ca, &cb)
}

/// Slide change groups to git's canonical position and turn the change
/// flags into hunks.
#[cfg(test)]
fn finish_diff(a: &[u32], b: &[u32], mut ca: Vec<bool>, mut cb: Vec<bool>) -> Vec<Hunk> {
    compact(a, &mut ca, b, &mut cb, false);
    compact(b, &mut cb, a, &mut ca, false);
    hunks(&ca, &cb)
}

/// Raw Myers diff: per-line change flags for `a` and `b`, not yet
/// compacted. `max_cost` is the cost limit per Myers split; `None` uses
/// xdiff's default, `max(256, bogosqrt(lines to diff))`.
///
/// This is a port of xdiff's `xdl_do_diff` for the Myers algorithm without
/// `XDF_NEED_MINIMAL`, which is what `git merge-file` runs: the common
/// prefix and suffix are trimmed (`xdl_trim_ends`), lines that can't or
/// likely won't match are discarded up front (`xdl_cleanup_records`), and
/// the rest is split with `xdl_split`, including its snake heuristic. Doing
/// it the same way matters when several diffs are equally short: git picks
/// one of them by these exact rules, and any other choice gives different
/// (equally valid) conflict hunks.
fn myers_changes(a: &[u32], b: &[u32], max_cost: Option<usize>) -> (Vec<bool>, Vec<bool>) {
    let mut ca = vec![false; a.len()];
    let mut cb = vec![false; b.len()];

    // `xdl_trim_ends`: lines outside [pre, len - suf) are unchanged.
    let lim = a.len().min(b.len());
    let pre = (0..lim).take_while(|&i| a[i] == b[i]).count();
    let suf = (0..lim - pre)
        .take_while(|&i| a[a.len() - 1 - i] == b[b.len() - 1 - i])
        .count();

    // How often each line occurs in each whole file (xdiff's `len1`/`len2`).
    let ids = a.iter().chain(b).max().map_or(0, |m| *m as usize + 1);
    let (mut na, mut nb) = (vec![0usize; ids], vec![0usize; ids]);
    a.iter().for_each(|&x| na[x as usize] += 1);
    b.iter().for_each(|&x| nb[x as usize] += 1);
    let (ka, ra) = cleanup_records(a, pre, a.len() - suf, &nb, &mut ca);
    let (kb, rb) = cleanup_records(b, pre, b.len() - suf, &na, &mut cb);

    let mut cra = vec![false; ra.len()];
    let mut crb = vec![false; rb.len()];
    let ndiags = ra.len() + rb.len() + 3;
    let mut sc = Scratch {
        kvdf: vec![-1isize; ndiags],
        kvdb: vec![-1isize; ndiags],
        koff: rb.len() as isize + 1,
        max_cost: max_cost
            .unwrap_or_else(|| MAX_COST_MIN.max(bogosqrt(ndiags)))
            .max(1),
    };
    recs_cmp(&ra, &rb, &mut cra, &mut crb, &mut sc);
    ka.iter().zip(&cra).for_each(|(&i, &c)| ca[i] = c);
    kb.iter().zip(&crb).for_each(|(&i, &c)| cb[i] = c);
    (ca, cb)
}

/// xdiff's `xdl_bogosqrt`: a power of two near `sqrt(n)`.
fn bogosqrt(mut n: usize) -> usize {
    let mut i = 1;
    while n > 0 {
        i <<= 1;
        n >>= 2;
    }
    i
}

/// Cap on xdiff's "too many matches" limit (`XDL_MAX_EQLIMIT`).
const MAX_EQLIMIT: usize = 1024;
/// How far `clean_mmatch` looks around a line (`XDL_SIMSCAN_WINDOW`).
const SIMSCAN_WINDOW: usize = 100;
/// Run weight in `clean_mmatch` (`XDL_KPDIS_RUN`).
const KPDIS_RUN: usize = 4;
/// Snake length the split heuristic looks for (`XDL_SNAKE_CNT`).
const SNAKE_CNT: isize = 20;
/// Edit cost past which the split heuristic kicks in (`XDL_HEUR_MIN_COST`).
const HEUR_MIN_COST: isize = 256;
/// Magic factor of the split heuristic (`XDL_K_HEUR`).
const K_HEUR: isize = 4;

/// Port of xdiff's `xdl_cleanup_records` for one file: lines in
/// `lines[start..end]` that never occur in the other file are marked changed;
/// lines that occur there very often are also marked changed when they sit
/// among such lines. Returns the indexes and ids of the lines left to diff.
fn cleanup_records(
    lines: &[u32],
    start: usize,
    end: usize,
    other_count: &[usize],
    changed: &mut [bool],
) -> (Vec<usize>, Vec<u32>) {
    let mlim = bogosqrt(lines.len()).min(MAX_EQLIMIT);
    // 0: no match in the other file, 1: some, 2: many.
    let dis: Vec<u8> = lines[start..end]
        .iter()
        .map(|&x| match other_count[x as usize] {
            0 => 0,
            n if n >= mlim => 2,
            _ => 1,
        })
        .collect();
    let mut idx = Vec::with_capacity(dis.len());
    let mut kept = Vec::with_capacity(dis.len());
    for (j, &d) in dis.iter().enumerate() {
        if d == 1 || (d == 2 && !clean_mmatch(&dis, j)) {
            idx.push(start + j);
            kept.push(lines[start + j]);
        } else {
            changed[start + j] = true;
        }
    }
    (idx, kept)
}

/// xdiff's `xdl_clean_mmatch`: whether the many-match line `i` sits in a run
/// made mostly of lines with no match, so it is better treated as changed.
fn clean_mmatch(dis: &[u8], i: usize) -> bool {
    let s = i.saturating_sub(SIMSCAN_WINDOW);
    let e = (i + SIMSCAN_WINDOW).min(dis.len() - 1);
    let (mut rdis0, mut rpdis0) = (0, 1);
    for &d in dis[s..i].iter().rev() {
        match d {
            0 => rdis0 += 1,
            2 => rpdis0 += 1,
            _ => break,
        }
    }
    if rdis0 == 0 {
        return false;
    }
    let (mut rdis1, mut rpdis1) = (0, 1);
    for &d in &dis[i + 1..=e] {
        match d {
            0 => rdis1 += 1,
            2 => rpdis1 += 1,
            _ => break,
        }
    }
    if rdis1 == 0 {
        return false;
    }
    let (rdis, rpdis) = (rdis0 + rdis1, rpdis0 + rpdis1);
    rpdis * KPDIS_RUN < rpdis + rdis
}

/// Working memory for the Myers search, shared by all splits of one diff.
struct Scratch {
    /// Furthest x on each forward diagonal (xdiff's `kvdf`).
    kvdf: Vec<isize>,
    /// Furthest x on each backward diagonal (xdiff's `kvdb`).
    kvdb: Vec<isize>,
    /// Index of diagonal 0 in `kvdf` and `kvdb`.
    koff: isize,
    /// Edit steps searched per split before settling for a heuristic split.
    max_cost: usize,
}

/// A split point chosen by [`split`], and whether each half must be diffed
/// minimally (xdiff's `xdpsplit_t`).
struct Split {
    i1: usize,
    i2: usize,
    min_lo: bool,
    min_hi: bool,
}

/// Mark changed lines of `a` (deleted) and `b` (inserted), a port of xdiff's
/// `xdl_recs_cmp`. It recurses with an explicit stack so deep inputs can't
/// overflow the call stack; the halves are disjoint, so the order in which
/// they are processed doesn't change the result.
fn recs_cmp(a: &[u32], b: &[u32], ca: &mut [bool], cb: &mut [bool], sc: &mut Scratch) {
    let mut stack = vec![(0, a.len(), 0, b.len(), false)];
    while let Some((mut off1, mut lim1, mut off2, mut lim2, need_min)) = stack.pop() {
        while off1 < lim1 && off2 < lim2 && a[off1] == b[off2] {
            off1 += 1;
            off2 += 1;
        }
        while off1 < lim1 && off2 < lim2 && a[lim1 - 1] == b[lim2 - 1] {
            lim1 -= 1;
            lim2 -= 1;
        }
        if off1 == lim1 {
            cb[off2..lim2].iter_mut().for_each(|c| *c = true);
        } else if off2 == lim2 {
            ca[off1..lim1].iter_mut().for_each(|c| *c = true);
        } else {
            let s = split(a, off1, lim1, b, off2, lim2, need_min, sc);
            // A split must make progress on both halves, or this would not
            // end; xdiff never returns such a split, but if it happened,
            // "all changed" is coarse yet always a valid diff.
            if (s.i1, s.i2) == (off1, off2)
                || (s.i1, s.i2) == (lim1, lim2)
                || !(off1..=lim1).contains(&s.i1)
                || !(off2..=lim2).contains(&s.i2)
            {
                ca[off1..lim1].iter_mut().for_each(|c| *c = true);
                cb[off2..lim2].iter_mut().for_each(|c| *c = true);
                continue;
            }
            stack.push((s.i1, lim1, s.i2, lim2, s.min_hi));
            stack.push((off1, s.i1, off2, s.i2, s.min_lo));
        }
    }
}

/// Find a split point of `a[off1..lim1]` vs `b[off2..lim2]`, a port of
/// xdiff's `xdl_split`: the middle snake of an optimal edit path (Myers
/// 1986, linear space), unless the search gets expensive. Then, when not
/// `need_min`, a diagonal that reached far along a long snake is taken
/// (xdiff's snake heuristic), and past `sc.max_cost` steps the furthest
/// reaching path is. Any point on a real path is a valid split, so the diff
/// stays correct; it is only no longer guaranteed minimal.
///
/// Both ranges are non-empty and have no common prefix or suffix.
#[allow(clippy::too_many_arguments)]
fn split(
    a: &[u32],
    off1: usize,
    lim1: usize,
    b: &[u32],
    off2: usize,
    lim2: usize,
    need_min: bool,
    sc: &mut Scratch,
) -> Split {
    let (off1, lim1, off2, lim2) = (off1 as isize, lim1 as isize, off2 as isize, lim2 as isize);
    let max_cost = isize::try_from(sc.max_cost).unwrap_or(isize::MAX);
    let ko = sc.koff;
    let (kvdf, kvdb) = (&mut sc.kvdf, &mut sc.kvdb);
    let ix = |d: isize| (d + ko) as usize;
    let ha1 = |i: isize| a[i as usize];
    let ha2 = |i: isize| b[i as usize];
    let at = |i1: isize, i2: isize, min_lo: bool, min_hi: bool| Split {
        i1: i1 as usize,
        i2: i2 as usize,
        min_lo,
        min_hi,
    };

    let (dmin, dmax) = (off1 - lim2, lim1 - off2);
    let (fmid, bmid) = (off1 - off2, lim1 - lim2);
    let odd = (fmid - bmid) & 1 != 0;
    let (mut fmin, mut fmax, mut bmin, mut bmax) = (fmid, fmid, bmid, bmid);
    kvdf[ix(fmid)] = off1;
    kvdb[ix(bmid)] = lim1;

    let mut ec: isize = 1;
    loop {
        let mut got_snake = false;

        if fmin > dmin {
            fmin -= 1;
            kvdf[ix(fmin - 1)] = -1;
        } else {
            fmin += 1;
        }
        if fmax < dmax {
            fmax += 1;
            kvdf[ix(fmax + 1)] = -1;
        } else {
            fmax -= 1;
        }
        let mut d = fmax;
        while d >= fmin {
            let mut i1 = if kvdf[ix(d - 1)] >= kvdf[ix(d + 1)] {
                kvdf[ix(d - 1)] + 1
            } else {
                kvdf[ix(d + 1)]
            };
            let prev1 = i1;
            let mut i2 = i1 - d;
            while i1 < lim1 && i2 < lim2 && ha1(i1) == ha2(i2) {
                i1 += 1;
                i2 += 1;
            }
            if i1 - prev1 > SNAKE_CNT {
                got_snake = true;
            }
            kvdf[ix(d)] = i1;
            if odd && bmin <= d && d <= bmax && kvdb[ix(d)] <= i1 {
                return at(i1, i2, true, true);
            }
            d -= 2;
        }

        if bmin > dmin {
            bmin -= 1;
            kvdb[ix(bmin - 1)] = isize::MAX;
        } else {
            bmin += 1;
        }
        if bmax < dmax {
            bmax += 1;
            kvdb[ix(bmax + 1)] = isize::MAX;
        } else {
            bmax -= 1;
        }
        let mut d = bmax;
        while d >= bmin {
            let mut i1 = if kvdb[ix(d - 1)] < kvdb[ix(d + 1)] {
                kvdb[ix(d - 1)]
            } else {
                kvdb[ix(d + 1)] - 1
            };
            let prev1 = i1;
            let mut i2 = i1 - d;
            while i1 > off1 && i2 > off2 && ha1(i1 - 1) == ha2(i2 - 1) {
                i1 -= 1;
                i2 -= 1;
            }
            if prev1 - i1 > SNAKE_CNT {
                got_snake = true;
            }
            kvdb[ix(d)] = i1;
            if !odd && fmin <= d && d <= fmax && i1 <= kvdf[ix(d)] {
                return at(i1, i2, true, true);
            }
            d -= 2;
        }

        if need_min {
            ec += 1;
            continue;
        }

        // Past the heuristic trigger, take a diagonal that got far (by
        // distance from the corner, minus distance from the middle
        // diagonal) and ends in a snake of `SNAKE_CNT` matching lines.
        if got_snake && ec > HEUR_MIN_COST {
            let (mut best, mut pick) = (0, (0, 0));
            let mut d = fmax;
            while d >= fmin {
                let dd = (d - fmid).abs();
                let i1 = kvdf[ix(d)];
                let i2 = i1 - d;
                let v = (i1 - off1) + (i2 - off2) - dd;
                if v > K_HEUR * ec
                    && v > best
                    && off1 + SNAKE_CNT <= i1
                    && i1 < lim1
                    && off2 + SNAKE_CNT <= i2
                    && i2 < lim2
                    && (1..=SNAKE_CNT).all(|k| ha1(i1 - k) == ha2(i2 - k))
                {
                    (best, pick) = (v, (i1, i2));
                }
                d -= 2;
            }
            if best > 0 {
                return at(pick.0, pick.1, true, false);
            }

            let mut d = bmax;
            while d >= bmin {
                let dd = (d - bmid).abs();
                let i1 = kvdb[ix(d)];
                let i2 = i1 - d;
                let v = (lim1 - i1) + (lim2 - i2) - dd;
                if v > K_HEUR * ec
                    && v > best
                    && off1 < i1
                    && i1 <= lim1 - SNAKE_CNT
                    && off2 < i2
                    && i2 <= lim2 - SNAKE_CNT
                    && (0..SNAKE_CNT).all(|k| ha1(i1 + k) == ha2(i2 + k))
                {
                    (best, pick) = (v, (i1, i2));
                }
                d -= 2;
            }
            if best > 0 {
                return at(pick.0, pick.1, false, true);
            }
        }

        // Enough is enough: take the furthest-reaching path by `i1 + i2`.
        if ec >= max_cost {
            let (mut fbest, mut fbest1) = (-1, -1);
            let mut d = fmax;
            while d >= fmin {
                let mut i1 = kvdf[ix(d)].min(lim1);
                let mut i2 = i1 - d;
                if lim2 < i2 {
                    i1 = lim2 + d;
                    i2 = lim2;
                }
                if fbest < i1 + i2 {
                    fbest = i1 + i2;
                    fbest1 = i1;
                }
                d -= 2;
            }
            let (mut bbest, mut bbest1) = (isize::MAX, isize::MAX);
            let mut d = bmax;
            while d >= bmin {
                let mut i1 = off1.max(kvdb[ix(d)]);
                let mut i2 = i1 - d;
                if i2 < off2 {
                    i1 = off2 + d;
                    i2 = off2;
                }
                if i1 + i2 < bbest {
                    bbest = i1 + i2;
                    bbest1 = i1;
                }
                d -= 2;
            }
            return if (lim1 + lim2) - bbest < fbest - (off1 + off2) {
                at(fbest1, fbest - fbest1, true, false)
            } else {
                at(bbest1, bbest - bbest1, false, true)
            };
        }
        ec += 1;
    }
}

/// A run of changed lines `[start, end)` in one file (possibly empty).
#[derive(Clone, Copy)]
struct Group {
    start: usize,
    end: usize,
}

impl Group {
    fn first(changed: &[bool]) -> Self {
        let mut g = Group { start: 0, end: 0 };
        while g.end < changed.len() && changed[g.end] {
            g.end += 1;
        }
        g
    }

    /// Move to the next group; false at the end of the file.
    fn next(&mut self, changed: &[bool]) -> bool {
        if self.end >= changed.len() {
            return false;
        }
        self.start = self.end + 1;
        self.end = self.start;
        while self.end < changed.len() && changed[self.end] {
            self.end += 1;
        }
        true
    }

    /// Move to the previous group; false at the start of the file.
    fn previous(&mut self, changed: &[bool]) -> bool {
        if self.start == 0 {
            return false;
        }
        self.end = self.start - 1;
        self.start = self.end;
        while self.start > 0 && changed[self.start - 1] {
            self.start -= 1;
        }
        true
    }

    /// Shift the group down by one line if the lines allow it, absorbing any
    /// group it runs into.
    fn slide_down(&mut self, lines: &[u32], changed: &mut [bool]) -> bool {
        if self.end < lines.len() && lines[self.start] == lines[self.end] {
            changed[self.start] = false;
            changed[self.end] = true;
            self.start += 1;
            self.end += 1;
            while self.end < changed.len() && changed[self.end] {
                self.end += 1;
            }
            true
        } else {
            false
        }
    }

    /// Shift the group up by one line if the lines allow it.
    fn slide_up(&mut self, lines: &[u32], changed: &mut [bool]) -> bool {
        if self.start > 0 && lines[self.start - 1] == lines[self.end - 1] {
            self.start -= 1;
            self.end -= 1;
            changed[self.start] = true;
            changed[self.end] = false;
            while self.start > 0 && changed[self.start - 1] {
                self.start -= 1;
            }
            true
        } else {
            false
        }
    }
}

/// Shift change groups in `lines` to a canonical position, a port of
/// xdiff's `xdl_change_compact` without the indent heuristic: each group
/// goes as far down as it can, unless it can line up with a change group in
/// the other file, in which case the lowest such position wins. Groups of the
/// two files are kept in step.
///
/// With `rediff` (histogram diffs), a group that moved or absorbed another
/// group while sliding, and that faces a non-empty group in the other file,
/// is diffed again with Myers, the two groups as the whole files, so lines
/// the merged group now shares with the other file are unchanged again. This
/// is git 2.54's fix to `xdl_change_compact` (commit "xdiff: re-diff shifted
/// change groups when using histogram algorithm"); older git keeps the
/// shifted group as it is. Only then is `other` (and `other_lines`) touched.
fn compact(
    lines: &[u32],
    changed: &mut [bool],
    other_lines: &[u32],
    other: &mut [bool],
    rediff: bool,
) {
    let mut g = Group::first(changed);
    let mut go = Group::first(other);
    loop {
        if g.end != g.start {
            let orig = g;
            let mut earliest_end;
            let mut end_matching_other;
            loop {
                let size = g.end - g.start;
                end_matching_other = None;
                while g.slide_up(lines, changed) {
                    go.previous(other);
                }
                earliest_end = g.end;
                if go.end > go.start {
                    end_matching_other = Some(g.end);
                }
                while g.slide_down(lines, changed) {
                    go.next(other);
                    if go.end > go.start {
                        end_matching_other = Some(g.end);
                    }
                }
                if size == g.end - g.start {
                    break;
                }
            }
            if g.end != earliest_end && end_matching_other.is_some() {
                while go.end == go.start {
                    if !g.slide_up(lines, changed) || !go.previous(other) {
                        break;
                    }
                }
            }
            if rediff && go.end != go.start && (g.start, g.end) != (orig.start, orig.end) {
                // `xdl_fall_back_diff` on the two groups. `g` and `go` keep
                // their bounds: like xdiff, the walk goes on past them, so
                // groups the re-diff split off are not slid again.
                let (ra, rb) = (g.start..g.end, go.start..go.end);
                let (sa, sb) = myers_changes(&lines[ra.clone()], &other_lines[rb.clone()], None);
                changed[ra].copy_from_slice(&sa);
                other[rb].copy_from_slice(&sb);
            }
        }
        if !g.next(changed) || !go.next(other) {
            break;
        }
    }
}

/// Turn per-line change flags into hunks by walking both sides in step.
fn hunks(ca: &[bool], cb: &[bool]) -> Vec<Hunk> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < ca.len() || j < cb.len() {
        if i < ca.len() && j < cb.len() && !ca[i] && !cb[j] {
            i += 1;
            j += 1;
            continue;
        }
        let (a0, b0) = (i, j);
        while i < ca.len() && ca[i] {
            i += 1;
        }
        while j < cb.len() && cb[j] {
            j += 1;
        }
        out.push(Hunk {
            a0,
            a1: i,
            b0,
            b1: j,
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Histogram diff
// ---------------------------------------------------------------------------

/// Lines occurring more often than this in the `a` range are never used to
/// anchor the diff (xdiff's `max_chain_length` in `xhistogram.c`).
const HIST_MAX_CHAIN: u32 = 64;

/// Raw histogram diff of `a` and `b` (xdiff's `xdl_do_histogram_diff`):
/// per-line change flags, not yet compacted.
///
/// Unlike Myers, xdiff's histogram diff neither trims the common prefix and
/// suffix nor discards lines up front: it runs on the whole files.
///
/// xdiff indexes lines in a hash table whose buckets hold one record per
/// distinct line, and gives up if a bucket would hold more than 64 records
/// (then `git merge` fails outright). Which bucket a line lands in never
/// changes the result otherwise, since only the record of the very same
/// line is ever looked at, so lines are indexed by their id here and no
/// bucket can overflow.
fn histogram_changes(a: &[u32], b: &[u32]) -> (Vec<bool>, Vec<bool>) {
    let ids = a.iter().chain(b).max().map_or(0, |m| *m as usize + 1);
    let mut h = Histogram {
        a,
        b,
        rec_of_id: vec![NO_RECORD; ids],
        recs: Vec::new(),
        line_map: Vec::new(),
        next_ptrs: Vec::new(),
    };
    let mut ca = vec![false; a.len()];
    let mut cb = vec![false; b.len()];
    h.diff(&mut ca, &mut cb);
    (ca, cb)
}

/// A common run `a[begin1..=end1] == b[begin2..=end2]` (1-based).
#[derive(Debug, Clone, Copy, Default)]
struct Region {
    begin1: usize,
    end1: usize,
    begin2: usize,
    end2: usize,
}

enum Lcs {
    /// Anchor the diff on this run.
    Found(Region),
    /// No line of the range occurs in both files.
    None,
    /// Every common line occurs too often in `a`: diff the range with Myers.
    Fallback,
}

/// One distinct line of the `a` range in the histogram index (xdiff's
/// `struct record`): its first occurrence in the range and how often it
/// occurs there.
struct HistRecord {
    ptr: usize,
    cnt: u32,
}

const NO_RECORD: u32 = u32::MAX;

/// State of one histogram diff, with the index buffers reused across the
/// ranges it splits into.
struct Histogram<'a> {
    a: &'a [u32],
    b: &'a [u32],
    /// Record of each line id in the current index; `NO_RECORD` outside a
    /// [`Histogram::find_lcs`] call.
    rec_of_id: Vec<u32>,
    recs: Vec<HistRecord>,
    /// Per line of the indexed `a` range (`ptr - l1`): its record, and the
    /// next occurrence of the same line (0: none).
    line_map: Vec<u32>,
    next_ptrs: Vec<usize>,
}

impl Histogram<'_> {
    /// The recursion of xdiff's `histogram_diff`, over 1-based line ranges
    /// as in the C code. Ranges are kept on an explicit stack instead of the
    /// call stack (the change flags don't depend on the order ranges are
    /// done in), so deep inputs can't overflow the stack.
    fn diff(&mut self, ca: &mut [bool], cb: &mut [bool]) {
        let mut stack = vec![(1usize, self.a.len(), 1usize, self.b.len())];
        while let Some((mut l1, mut c1, mut l2, mut c2)) = stack.pop() {
            loop {
                if c1 == 0 {
                    cb[l2 - 1..l2 - 1 + c2].fill(true);
                    break;
                }
                if c2 == 0 {
                    ca[l1 - 1..l1 - 1 + c1].fill(true);
                    break;
                }
                let (ra, rb) = (l1 - 1..l1 - 1 + c1, l2 - 1..l2 - 1 + c2);
                match self.find_lcs(l1, c1, l2, c2) {
                    Lcs::Fallback => {
                        // `xdl_fall_back_diff`: a plain Myers diff of the
                        // range, run as if the range were the whole files.
                        let (sa, sb) =
                            myers_changes(&self.a[ra.clone()], &self.b[rb.clone()], None);
                        ca[ra].copy_from_slice(&sa);
                        cb[rb].copy_from_slice(&sb);
                        break;
                    }
                    Lcs::None => {
                        ca[ra].fill(true);
                        cb[rb].fill(true);
                        break;
                    }
                    Lcs::Found(r) => {
                        stack.push((l1, r.begin1 - l1, l2, r.begin2 - l2));
                        let (e1, e2) = (l1 + c1 - 1, l2 + c2 - 1);
                        (l1, c1) = (r.end1 + 1, e1 - r.end1);
                        (l2, c2) = (r.end2 + 1, e2 - r.end2);
                    }
                }
            }
        }
    }

    /// xdiff's `find_lcs` (with `scanA` and `try_lcs`): index the lines of
    /// the `a` range, then walk the `b` range looking for the longest common
    /// run whose rarest line occurs the fewest times in `a`.
    fn find_lcs(&mut self, l1: usize, c1: usize, l2: usize, c2: usize) -> Lcs {
        let (a, b) = (self.a, self.b);
        let (e1, e2) = (l1 + c1 - 1, l2 + c2 - 1);
        self.recs.clear();
        self.line_map.clear();
        self.line_map.resize(c1, 0);
        self.next_ptrs.clear();
        self.next_ptrs.resize(c1, 0);

        // scanA: from the last line up, so each record's `ptr` ends up at
        // the first occurrence and `next_ptrs` chains the rest in order.
        for ptr in (l1..=e1).rev() {
            let id = a[ptr - 1] as usize;
            let r = self.rec_of_id[id];
            if r == NO_RECORD {
                self.rec_of_id[id] = self.recs.len() as u32;
                self.line_map[ptr - l1] = self.recs.len() as u32;
                self.recs.push(HistRecord { ptr, cnt: 1 });
            } else {
                let rec = &mut self.recs[r as usize];
                self.next_ptrs[ptr - l1] = rec.ptr;
                rec.ptr = ptr;
                rec.cnt = rec.cnt.saturating_add(1);
                self.line_map[ptr - l1] = r;
            }
        }
        let (recs, line_map, next_ptrs) = (&self.recs, &self.line_map, &self.next_ptrs);
        let cnt_at = |p: usize| recs[line_map[p - l1] as usize].cnt;

        let mut lcs = Region::default();
        let mut best_cnt = HIST_MAX_CHAIN + 1;
        let mut has_common = false;
        let mut b_ptr = l2;
        // try_lcs for each line of the `b` range, skipping lines already
        // covered by a common run found from an earlier line.
        while b_ptr <= e2 {
            let mut b_next = b_ptr + 1;
            let r = self.rec_of_id[b[b_ptr - 1] as usize];
            if r != NO_RECORD {
                let rec = &recs[r as usize];
                if rec.cnt > best_cnt {
                    has_common = true;
                } else {
                    has_common = true;
                    let mut as_ = rec.ptr;
                    loop {
                        let mut np = next_ptrs[as_ - l1];
                        let mut bs = b_ptr;
                        let mut ae = as_;
                        let mut be = bs;
                        let mut rc = rec.cnt;
                        while l1 < as_ && l2 < bs && a[as_ - 2] == b[bs - 2] {
                            as_ -= 1;
                            bs -= 1;
                            if 1 < rc {
                                rc = rc.min(cnt_at(as_));
                            }
                        }
                        while ae < e1 && be < e2 && a[ae] == b[be] {
                            ae += 1;
                            be += 1;
                            if 1 < rc {
                                rc = rc.min(cnt_at(ae));
                            }
                        }
                        if b_next <= be {
                            b_next = be + 1;
                        }
                        if lcs.end1 - lcs.begin1 < ae - as_ || rc < best_cnt {
                            lcs = Region {
                                begin1: as_,
                                end1: ae,
                                begin2: bs,
                                end2: be,
                            };
                            best_cnt = rc;
                        }
                        // The next occurrence of the line past this run.
                        while np != 0 && np <= ae {
                            np = next_ptrs[np - l1];
                        }
                        if np == 0 {
                            break;
                        }
                        as_ = np;
                    }
                }
            }
            b_ptr = b_next;
        }
        for &x in &a[l1 - 1..e1] {
            self.rec_of_id[x as usize] = NO_RECORD;
        }

        if has_common && HIST_MAX_CHAIN < best_cnt {
            Lcs::Fallback
        } else if lcs.begin1 == 0 && lcs.begin2 == 0 {
            Lcs::None
        } else {
            Lcs::Found(lcs)
        }
    }
}

// ---------------------------------------------------------------------------
// Three-way combination
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Only ours changed: take ours.
    Ours,
    /// Only theirs changed: take theirs.
    Theirs,
    /// Both changed identically: take either.
    Same,
    /// Both changed differently.
    Conflict,
}

/// One region of the merge. Ranges are half-open line ranges in base (`b`),
/// ours (`o`) and theirs (`t`). Lines between changes are common to all
/// sides and are copied from ours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Change {
    mode: Mode,
    b: (usize, usize),
    o: (usize, usize),
    t: (usize, usize),
}

/// Pair up base->ours and base->theirs hunks into merge regions, a port of
/// the main loop of xdiff's `xdl_do_merge`:
///
/// - a hunk that ends before the other side's next hunk starts (`i1 + chg1
///   < i2`, so touching hunks overlap) is a one-sided change;
/// - two overlapping hunks are a conflict, unless they cover the same base
///   lines and make the same change, in which case they are skipped (the
///   lines are then copied from ours like unchanged text);
/// - each new region is joined to the previous one when they overlap or
///   touch in ours or in theirs, and becomes a conflict if their modes differ
///   (`xdl_append_merge`).
///
/// Following git here, rather than grouping overlapping hunks by base range,
/// matters for the output: a change both sides made identically doesn't
/// separate two conflicts, so they can still be joined later.
///
/// Returns `None` if the regions come out inconsistent, which valid diffs
/// never produce; the caller then treats the whole file as one conflict.
fn combine(ho: &[Hunk], ht: &[Hunk], nb: usize, oi: &[u32], ti: &[u32]) -> Option<Vec<Change>> {
    // Regions as (mode, base start, base end, ours start, ours end, theirs
    // start, theirs end), signed like xdiff's `long`s until validated.
    type Region = (Mode, [isize; 6]);
    fn append(out: &mut Vec<Region>, mode: Mode, r: [isize; 6]) {
        if let Some((m_mode, m)) = out.last_mut() {
            if r[2] <= m[3] || r[4] <= m[5] {
                if mode != *m_mode {
                    *m_mode = Mode::Conflict;
                }
                (m[1], m[3], m[5]) = (r[1], r[3], r[5]);
                return;
            }
        }
        out.push((mode, r));
    }
    let s = |x: usize| x as isize;
    let (nb, no, nt) = (s(nb), s(oi.len()), s(ti.len()));

    let mut out: Vec<Region> = Vec::with_capacity(ho.len() + ht.len());
    let (mut i, mut j) = (0, 0);
    while let (Some(x), Some(y)) = (ho.get(i), ht.get(j)) {
        let (x1, x2, y1, y2) = (s(x.a0), s(x.b0), s(y.a0), s(y.b0));
        let (xc1, xc2, yc1, yc2) = (
            s(x.a1 - x.a0),
            s(x.b1 - x.b0),
            s(y.a1 - y.a0),
            s(y.b1 - y.b0),
        );
        if x1 + xc1 < y1 {
            let i2 = y2 - y1 + x1;
            append(
                &mut out,
                Mode::Ours,
                [x1, x1 + xc1, x2, x2 + xc2, i2, i2 + xc1],
            );
            i += 1;
            continue;
        }
        if y1 + yc1 < x1 {
            let i1 = x2 - x1 + y1;
            append(
                &mut out,
                Mode::Theirs,
                [y1, y1 + yc1, i1, i1 + yc1, y2, y2 + yc2],
            );
            j += 1;
            continue;
        }
        let identical = x1 == y1 && xc1 == yc1 && xc2 == yc2 && oi[x.b0..x.b1] == ti[y.b0..y.b1];
        if !identical {
            let off = x1 - y1;
            let ffo = off + xc1 - yc1;
            let (mut i0, mut i1, mut i2) = (x1, x2, y2);
            if off > 0 {
                i0 -= off;
                i1 -= off;
            } else {
                i2 += off;
            }
            let (mut c0, mut c1, mut c2) = (x1 + xc1 - i0, x2 + xc2 - i1, y2 + yc2 - i2);
            if ffo < 0 {
                c0 -= ffo;
                c1 -= ffo;
            } else {
                c2 += ffo;
            }
            append(
                &mut out,
                Mode::Conflict,
                [i0, i0 + c0, i1, i1 + c1, i2, i2 + c2],
            );
        }
        let (e1, e2) = (x1 + xc1, y1 + yc1);
        if e1 >= e2 {
            j += 1;
        }
        if e2 >= e1 {
            i += 1;
        }
    }
    for x in &ho[i..] {
        let (x1, xc1) = (s(x.a0), s(x.a1 - x.a0));
        let i2 = x1 + nt - nb;
        append(
            &mut out,
            Mode::Ours,
            [x1, x1 + xc1, s(x.b0), s(x.b1), i2, i2 + xc1],
        );
    }
    for y in &ht[j..] {
        let (y1, yc1) = (s(y.a0), s(y.a1 - y.a0));
        let i1 = y1 + no - nb;
        append(
            &mut out,
            Mode::Theirs,
            [y1, y1 + yc1, i1, i1 + yc1, s(y.b0), s(y.b1)],
        );
    }

    // Validate: ranges in bounds and in order, and ours and theirs equal
    // between regions (that text is copied from ours), so rendering can't
    // panic, drop lines or lose a change.
    let u = |x: isize| x as usize;
    let mut prev = [0isize; 3];
    let mut changes = Vec::with_capacity(out.len());
    for (mode, r) in out
        .iter()
        .copied()
        .chain([(Mode::Same, [nb, nb, no, no, nt, nt])])
    {
        for (k, len) in [nb, no, nt].into_iter().enumerate() {
            let (lo, hi) = (r[2 * k], r[2 * k + 1]);
            if lo < prev[k] || hi < lo || hi > len {
                return None;
            }
        }
        if oi[u(prev[1])..u(r[2])] != ti[u(prev[2])..u(r[4])] {
            return None;
        }
        prev = [r[1], r[3], r[5]];
        changes.push(Change {
            mode,
            b: (u(r[0]), u(r[1])),
            o: (u(r[2]), u(r[3])),
            t: (u(r[4]), u(r[5])),
        });
    }
    // Drop the end-of-file sentinel used for the last check.
    changes.pop();
    Some(changes)
}

/// Split each conflict where ours and theirs share lines (git's
/// `xdl_refine_conflicts`). Conflicts with one empty side are kept whole.
fn refine_conflicts(
    changes: Vec<Change>,
    oi: &[u32],
    ti: &[u32],
    alg: DiffAlgorithm,
) -> Vec<Change> {
    let mut out = Vec::with_capacity(changes.len());
    for c in changes {
        if c.mode != Mode::Conflict || c.o.0 == c.o.1 || c.t.0 == c.t.1 {
            out.push(c);
            continue;
        }
        let sub = diff_alg(&oi[c.o.0..c.o.1], &ti[c.t.0..c.t.1], alg);
        if sub.is_empty() {
            // The two sides are identical (git's mode 4): take either.
            out.push(Change {
                mode: Mode::Same,
                ..c
            });
            continue;
        }
        for h in sub {
            out.push(Change {
                mode: Mode::Conflict,
                b: c.b,
                o: (c.o.0 + h.a0, c.o.0 + h.a1),
                t: (c.t.0 + h.b0, c.t.0 + h.b1),
            });
        }
    }
    out
}

/// Move lines that ours and theirs share at the start or end of each conflict
/// out of it, keeping the base range whole (git's
/// `xdl_refine_zdiff3_conflicts`). The shared lines are then copied from ours
/// as common text, which is safe because theirs has the very same lines.
fn trim_conflicts(changes: &mut [Change], oi: &[u32], ti: &[u32]) {
    for c in changes.iter_mut().filter(|c| c.mode == Mode::Conflict) {
        while c.o.0 < c.o.1 && c.t.0 < c.t.1 && oi[c.o.0] == ti[c.t.0] {
            c.o.0 += 1;
            c.t.0 += 1;
        }
        while c.o.0 < c.o.1 && c.t.0 < c.t.1 && oi[c.o.1 - 1] == ti[c.t.1 - 1] {
            c.o.1 -= 1;
            c.t.1 -= 1;
        }
    }
}

/// Join neighbouring conflicts separated by at most three lines, or, at
/// [`MergeLevel::ZealousAlnum`], by lines with no ASCII letters or digits
/// (git's `xdl_simplify_non_conflicts`).
fn simplify_conflicts(changes: Vec<Change>, o: &[&str], level: MergeLevel) -> Vec<Change> {
    let alnum = level == MergeLevel::ZealousAlnum;
    let mut out: Vec<Change> = Vec::with_capacity(changes.len());
    for c in changes {
        if let Some(prev) = out.last_mut() {
            if prev.mode == Mode::Conflict && c.mode == Mode::Conflict {
                let gap = &o[prev.o.1..c.o.0];
                if gap.len() <= 3
                    || (alnum
                        && !gap
                            .iter()
                            .any(|l| l.bytes().any(|ch| ch.is_ascii_alphanumeric())))
                {
                    prev.b = (prev.b.0.min(c.b.0), prev.b.1.max(c.b.1));
                    prev.o.1 = c.o.1;
                    prev.t.1 = c.t.1;
                    continue;
                }
            }
        }
        out.push(c);
    }
    out
}

// ---------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------

fn render(
    b: &[&str],
    o: &[&str],
    t: &[&str],
    changes: &[Change],
    labels: &Labels,
    opts: &MergeOptions,
) -> LineMerge {
    let size = match opts.marker_size {
        0 => DEFAULT_MARKER_SIZE,
        n => n.min(MAX_MARKER_SIZE),
    };
    let cap = o.iter().map(|l| l.len()).sum::<usize>() + 64;
    let mut out = String::with_capacity(cap);
    let mut conflicts = 0;
    let mut pos = 0;
    for c in changes {
        o[pos..c.o.0].iter().for_each(|l| out.push_str(l));
        pos = c.o.1;
        match c.mode {
            Mode::Ours | Mode::Same => o[c.o.0..c.o.1].iter().for_each(|l| out.push_str(l)),
            Mode::Theirs => t[c.t.0..c.t.1].iter().for_each(|l| out.push_str(l)),
            Mode::Conflict => {
                conflicts += 1;
                let eol = if needs_crlf(b, o, t, c) { "\r\n" } else { "\n" };
                // zdiff3 can move an unterminated last line out of the conflict.
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push_str(eol);
                }
                marker(&mut out, '<', size, &labels.ours, eol);
                copy_lines(&mut out, &o[c.o.0..c.o.1], eol);
                if opts.style != ConflictStyle::Merge {
                    marker(&mut out, '|', size, &labels.base, eol);
                    copy_lines(&mut out, &b[c.b.0..c.b.1], eol);
                }
                marker(&mut out, '=', size, "", eol);
                copy_lines(&mut out, &t[c.t.0..c.t.1], eol);
                marker(&mut out, '>', size, &labels.theirs, eol);
            }
        }
    }
    o[pos..].iter().for_each(|l| out.push_str(l));
    LineMerge {
        text: out,
        conflicts,
    }
}

fn marker(out: &mut String, ch: char, size: usize, label: &str, eol: &str) {
    (0..size).for_each(|_| out.push(ch));
    if !label.is_empty() {
        out.push(' ');
        out.push_str(label);
    }
    out.push_str(eol);
}

/// Copy lines into a conflict block, ending the last one with `eol` if the
/// file had no final newline (so the next marker starts on its own line).
fn copy_lines(out: &mut String, lines: &[&str], eol: &str) {
    lines.iter().for_each(|l| out.push_str(l));
    if lines.last().is_some_and(|l| !l.ends_with('\n')) {
        out.push_str(eol);
    }
}

/// Whether conflict markers need CRLF, decided like xdiff's `is_cr_needed`:
/// the lines before the conflict in ours and theirs, then base's first line.
fn needs_crlf(b: &[&str], o: &[&str], t: &[&str], c: &Change) -> bool {
    let mut cr = eol_crlf(o, c.o.0.saturating_sub(1));
    if cr != 0 {
        cr = eol_crlf(t, c.t.0.saturating_sub(1));
    }
    if cr != 0 {
        cr = eol_crlf(b, 0);
    }
    cr > 0
}

/// 1 if line `i` ends in CRLF, 0 if in LF, -1 if undecidable (xdiff's
/// `is_eol_crlf`).
fn eol_crlf(lines: &[&str], i: usize) -> i8 {
    let crlf = |l: &str| i8::from(l.ends_with("\r\n"));
    match lines.len() {
        0 => -1,
        n if i + 1 < n => crlf(lines[i]),
        n => {
            let i = i.min(n - 1);
            if lines[i].ends_with('\n') {
                crlf(lines[i])
            } else if i == 0 {
                -1
            } else {
                crlf(lines[i - 1])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn competing_decorator_changes_conflict() {
        for [base, ours, theirs] in [
            ["a b", "b a", "b"],
            ["a b c", "b a c", "b c a"],
            ["a", "d(v23) a", "a d(v34)"],
            ["a", "d a", "a d"],
        ] {
            for (suffix, def) in [("", "def f():\n"), ("()", "class F {}\n")] {
                let source = |s: &str| {
                    s.split_whitespace()
                        .map(|x| format!("@{x}{}\n", if x.contains('(') { "" } else { suffix }))
                        .collect::<String>()
                        + def
                };
                let [b, o, t] = [base, ours, theirs].map(source);
                for (x, y) in [(&o, &t), (&t, &o)] {
                    for diff_algorithm in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
                        for style in [
                            ConflictStyle::Merge,
                            ConflictStyle::Diff3,
                            ConflictStyle::Zdiff3,
                        ] {
                            let m = merge_lines_with_options(
                                &b,
                                x,
                                y,
                                &Labels::default(),
                                &MergeOptions {
                                    style,
                                    diff_algorithm,
                                    ..Default::default()
                                },
                            );
                            assert!(!m.is_clean(), "{b} {x} {y} {m:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn decorator_run_boundaries() {
        for a in ["@a\n", "@a(\n  ')', /* ) */\n)\n"] {
            for end in ["", "def f():\n"] {
                for eol in ["\n", "\r\n"] {
                    let [b, o, t] = [
                        format!("{a}@b\n{end}"),
                        format!("@b\n{a}{end}"),
                        format!("@b\n{end}"),
                    ]
                    .map(|s| s.replace('\n', eol));
                    assert!(!merge(&b, &o, &t).is_clean());
                }
            }
        }
        assert!(!merge(
            "@a\n@b\n@c\ndef f():\n",
            "@b\n@a\n@c\ndef f():\n",
            "@b\n@c\ndef g():\n"
        )
        .is_clean());
    }

    #[test]
    fn independent_decorator_edits() {
        for [b, o, t, out] in [
            [
                "@a\n@b\n@c",
                "@a(1)\n@b\n@c",
                "@a\n@b\n@c(2)",
                "@a(1)\n@b\n@c(2)",
            ],
            ["@a", "@b\n@a", "@a\n@c", "@b\n@a\n@c"],
            [
                "@click.option(1)",
                "@click.option(2)\n@click.option(1)",
                "@click.option(1)\n@click.option(3)",
                "@click.option(2)\n@click.option(1)\n@click.option(3)",
            ],
            [
                "@Component({\na,\nb,\nc\n})",
                "@Component({\nx,\nb,\nc\n})",
                "@Component({\na,\nb,\ny\n})",
                "@Component({\nx,\nb,\ny\n})",
            ],
            [
                "@a\ndef g():\n@b",
                "@x\ndef g():\n@b",
                "@a\ndef g():\n@y",
                "@x\ndef g():\n@y",
            ],
        ] {
            let [b, o, t, out] = [b, o, t, out].map(|s| format!("{s}\ndef f():\n"));
            assert_eq!(merge(&b, &o, &t), clean(&out));
        }
        for line in ["@media (x)", "@x = 1", "@a(", "@", "你好"] {
            let added = format!("{line}\n");
            assert_eq!(
                merge("@b\n", &format!("{added}@b\n"), &format!("@b\n{added}")),
                clean(&format!("{added}@b\n{added}"))
            );
        }
    }
    use super::*;

    fn merge(base: &str, ours: &str, theirs: &str) -> LineMerge {
        merge_lines(base, ours, theirs, &Labels::default())
    }

    fn diff3(base: &str, ours: &str, theirs: &str) -> LineMerge {
        merge_lines_with_style(base, ours, theirs, &Labels::default(), ConflictStyle::Diff3)
    }

    #[test]
    fn non_overlapping_edits_merge_cleanly() {
        let m = merge("a\nb\nc\nd\ne\n", "A\nb\nc\nd\ne\n", "a\nb\nc\nd\nE\n");
        assert!(m.is_clean());
        assert_eq!(m.text, "A\nb\nc\nd\nE\n");
    }

    #[test]
    fn overlapping_edits_conflict() {
        let m = merge("a\nb\nc\n", "a\nX\nc\n", "a\nY\nc\n");
        assert_eq!(m.conflicts, 1);
        assert_eq!(
            m.text,
            "a\n<<<<<<< ours\nX\n=======\nY\n>>>>>>> theirs\nc\n"
        );
    }

    #[test]
    fn same_edit_on_both_sides_merges_cleanly() {
        let m = merge("a\nb\nc\nd\n", "a\nX\nc\nD\n", "a\nX\nc\nd\n");
        assert!(m.is_clean());
        assert_eq!(m.text, "a\nX\nc\nD\n");
    }

    #[test]
    fn crlf_is_preserved() {
        let m = merge(
            "a\r\nb\r\nc\r\nd\r\n",
            "A\r\nb\r\nc\r\nd\r\n",
            "a\r\nb\r\nc\r\nD\r\n",
        );
        assert!(m.is_clean());
        assert_eq!(m.text, "A\r\nb\r\nc\r\nD\r\n");

        let m = merge("a\r\nb\r\nc\r\n", "a\r\nX\r\nc\r\n", "a\r\nY\r\nc\r\n");
        assert_eq!(
            m.text,
            "a\r\n<<<<<<< ours\r\nX\r\n=======\r\nY\r\n>>>>>>> theirs\r\nc\r\n"
        );
    }

    #[test]
    fn missing_trailing_newline_is_preserved() {
        let m = merge("a\nb\nc", "A\nb\nc", "a\nb\nC");
        assert_eq!(m.text, "A\nb\nC");
        let m = merge("a\nb", "a\nX", "a\nY");
        assert_eq!(m.text, "a\n<<<<<<< ours\nX\n=======\nY\n>>>>>>> theirs\n");
    }

    #[test]
    fn empty_base() {
        let m = merge("", "x\n", "x\n");
        assert_eq!(m.text, "x\n");
        let m = merge("", "x\ny\n", "x\nz\n");
        assert_eq!(m.text, "x\n<<<<<<< ours\ny\n=======\nz\n>>>>>>> theirs\n");
        assert_eq!(m.conflicts, 1);
    }

    #[test]
    fn diff3_style_shows_base() {
        let m = diff3("a\nb\nc\n", "a\nX\nc\n", "a\nY\nc\n");
        assert_eq!(
            m.text,
            "a\n<<<<<<< ours\nX\n||||||| base\nb\n=======\nY\n>>>>>>> theirs\nc\n"
        );
    }

    #[test]
    fn custom_labels() {
        let labels = Labels {
            ours: "HEAD".into(),
            base: "merged common ancestors".into(),
            theirs: "feature".into(),
        };
        let m = merge_lines("b\n", "X\n", "Y\n", &labels);
        assert_eq!(m.text, "<<<<<<< HEAD\nX\n=======\nY\n>>>>>>> feature\n");
    }

    /// Expected outputs were produced with `git merge-file -p -L ours -L base
    /// -L theirs` (git 2.43), with `--diff3` for the diff3 rows.
    #[test]
    fn matches_git_merge_file() {
        struct Case {
            name: &'static str,
            base: &'static str,
            ours: &'static str,
            theirs: &'static str,
            style: ConflictStyle,
            want: &'static str,
            conflicts: usize,
        }
        use ConflictStyle::{Diff3, Merge};
        let cases = [
            Case {
                name: "adjacent line edits conflict",
                base: "1\n2\n3\n4\n",
                ours: "1\nA\n3\n4\n",
                theirs: "1\n2\nB\n4\n",
                style: Merge,
                want: "1\n<<<<<<< ours\nA\n3\n=======\n2\nB\n>>>>>>> theirs\n4\n",
                conflicts: 1,
            },
            Case {
                name: "insertions at both ends",
                base: "a\nb\nc\n",
                ours: "top\na\nb\nc\n",
                theirs: "a\nb\nc\nbottom\n",
                style: Merge,
                want: "top\na\nb\nc\nbottom\n",
                conflicts: 0,
            },
            Case {
                name: "shared lines inside a conflict are refined out",
                base: "x\n",
                ours: "same1\nours\nsame2\nsame3\nsame4\nsame5\nmine\n",
                theirs: "same1\ntheirs\nsame2\nsame3\nsame4\nsame5\nyours\n",
                style: Merge,
                want: "same1\n<<<<<<< ours\nours\n=======\ntheirs\n>>>>>>> theirs\n\
                       same2\nsame3\nsame4\nsame5\n<<<<<<< ours\nmine\n=======\nyours\n\
                       >>>>>>> theirs\n",
                conflicts: 2,
            },
            Case {
                name: "conflicts close together are joined",
                base: "a\nb\nc\nd\ne\n",
                ours: "A\nb\nc\nD\ne\n",
                theirs: "a1\nb\nc\nd1\ne\n",
                style: Merge,
                want: "<<<<<<< ours\nA\nb\nc\nD\n=======\na1\nb\nc\nd1\n>>>>>>> theirs\ne\n",
                conflicts: 1,
            },
            Case {
                name: "diff3 style with delete vs edit",
                base: "keep\ndrop\nkeep2\n",
                ours: "keep\nkeep2\n",
                theirs: "keep\nedited\nkeep2\n",
                style: Diff3,
                want: "keep\n<<<<<<< ours\n||||||| base\ndrop\n=======\nedited\n\
                       >>>>>>> theirs\nkeep2\n",
                conflicts: 1,
            },
            Case {
                name: "crlf conflict without final newline",
                base: "a\r\nb",
                ours: "a\r\nX",
                theirs: "a\r\nY",
                style: Merge,
                want: "a\r\n<<<<<<< ours\r\nX\r\n=======\r\nY\r\n>>>>>>> theirs\r\n",
                conflicts: 1,
            },
            Case {
                name: "duplicate line insertion slides like git",
                base: "a\nb\nb\nc\n",
                ours: "a\nb\nb\nb\nc\n",
                theirs: "A\nb\nb\nc\n",
                style: Merge,
                want: "A\nb\nb\nb\nc\n",
                conflicts: 0,
            },
        ];
        for c in &cases {
            let m = merge_lines_with_style(c.base, c.ours, c.theirs, &Labels::default(), c.style);
            assert_eq!(m.text, c.want, "case: {}", c.name);
            assert_eq!(m.conflicts, c.conflicts, "case: {}", c.name);
        }
    }

    /// Expected outputs were produced with `git merge-file -p -L ours -L base
    /// -L theirs` (git 2.43) and the flags in each row's `flags` field.
    #[test]
    fn styles_and_marker_sizes_match_git_merge_file() {
        use ConflictStyle::{Diff3, Merge, Zdiff3};
        const B: &str = "1\n2\n3\n4\n5\n";
        const O: &str = "1\nX\nc\nY\n5\n";
        const T: &str = "1\nX\nd\nY\n5\n";
        // (flags, base, ours, theirs, style, marker size, want)
        let cases: [(&str, &str, &str, &str, ConflictStyle, usize, &str); 9] = [
            (
                "--diff3",
                B, O, T, Diff3, 7,
                "1\n<<<<<<< ours\nX\nc\nY\n||||||| base\n2\n3\n4\n=======\nX\nd\nY\n>>>>>>> theirs\n5\n",
            ),
            (
                "--diff3 --marker-size 10",
                B, O, T, Diff3, 10,
                "1\n<<<<<<<<<< ours\nX\nc\nY\n|||||||||| base\n2\n3\n4\n==========\nX\nd\nY\n>>>>>>>>>> theirs\n5\n",
            ),
            (
                "--zdiff3",
                B, O, T, Zdiff3, 7,
                "1\nX\n<<<<<<< ours\nc\n||||||| base\n2\n3\n4\n=======\nd\n>>>>>>> theirs\nY\n5\n",
            ),
            (
                "--zdiff3 --marker-size 10",
                B, O, T, Zdiff3, 10,
                "1\nX\n<<<<<<<<<< ours\nc\n|||||||||| base\n2\n3\n4\n==========\nd\n>>>>>>>>>> theirs\nY\n5\n",
            ),
            (
                "--marker-size 10",
                B, O, T, Merge, 10,
                "1\nX\n<<<<<<<<<< ours\nc\n==========\nd\n>>>>>>>>>> theirs\nY\n5\n",
            ),
            (
                "--zdiff3 (marker size 0 means the default)",
                B, O, T, Zdiff3, 0,
                "1\nX\n<<<<<<< ours\nc\n||||||| base\n2\n3\n4\n=======\nd\n>>>>>>> theirs\nY\n5\n",
            ),
            (
                "--zdiff3 --marker-size 10, crlf, no final newline",
                "a\r\nb\r\nc", "a\r\nS\r\nX", "a\r\nS\r\nY", Zdiff3, 10,
                "a\r\nS\r\n<<<<<<<<<< ours\r\nX\r\n|||||||||| base\r\nb\r\nc\r\n==========\r\nY\r\n>>>>>>>>>> theirs\r\n",
            ),
            (
                "--zdiff3, one side becomes empty",
                "a\nb\nc\n", "a\nP\nQ\nc\n", "a\nP\nc\n", Zdiff3, 7,
                "a\nP\n<<<<<<< ours\nQ\n||||||| base\nb\n=======\n>>>>>>> theirs\nc\n",
            ),
            (
                "--zdiff3, delete vs edit",
                "keep\ndrop\nkeep2\n", "keep\nkeep2\n", "keep\nedited\nkeep2\n", Zdiff3, 7,
                "keep\n<<<<<<< ours\n||||||| base\ndrop\n=======\nedited\n>>>>>>> theirs\nkeep2\n",
            ),
        ];
        for (flags, base, ours, theirs, style, marker_size, want) in cases {
            let opts = MergeOptions {
                style,
                marker_size,
                ..MergeOptions::default()
            };
            let m = merge_lines_with_options(base, ours, theirs, &Labels::default(), &opts);
            assert_eq!(m.text, want, "case: {flags}");
            assert_eq!(m.conflicts, 1, "case: {flags}");
        }
    }

    #[test]
    fn huge_marker_size_is_capped() {
        let opts = MergeOptions {
            style: ConflictStyle::Merge,
            marker_size: usize::MAX,
            ..MergeOptions::default()
        };
        let m = merge_lines_with_options("b\n", "X\n", "Y\n", &Labels::default(), &opts);
        let first = m.text.lines().next().unwrap();
        assert_eq!(first, format!("{} ours", "<".repeat(MAX_MARKER_SIZE)));
    }

    #[test]
    fn clean_merges_ignore_style_and_marker_size() {
        for style in [
            ConflictStyle::Merge,
            ConflictStyle::Diff3,
            ConflictStyle::Zdiff3,
        ] {
            let opts = MergeOptions {
                style,
                marker_size: 10,
                ..MergeOptions::default()
            };
            let m = merge_lines_with_options(
                "a\nb\nc\n",
                "A\nb\nc\n",
                "a\nb\nC\n",
                &Labels::default(),
                &opts,
            );
            assert_eq!(m.text, "A\nb\nC\n", "{style:?}");
            assert!(m.is_clean());
        }
    }

    /// Inputs where several diffs are equally short, or where xdiff's line
    /// cleanup changes which diff is found: output must be byte-identical to
    /// `git merge-file -p -L ours -L base -L theirs` (git 2.43, with
    /// `--diff3` / `--zdiff3` for those rows).
    #[test]
    fn diff_ties_match_git_merge_file() {
        use ConflictStyle::{Diff3, Merge, Zdiff3};
        // (name, base, ours, theirs, style, git's output, git's conflicts)
        let cases: [(&str, &str, &str, &str, ConflictStyle, &str, usize); 12] = [
            ("ties in a diff with repeated lines", "a\na\ny\n", "a\ny\n", "y\na\ny\na\n", Merge, "<<<<<<< ours\n=======\ny\n>>>>>>> theirs\na\ny\na\n", 1),
            ("ties in a diff with repeated lines", "a\na\ny\n", "a\ny\n", "y\na\ny\na\n", Diff3, "<<<<<<< ours\na\n||||||| base\na\na\n=======\ny\na\n>>>>>>> theirs\ny\na\n", 1),
            ("ties in a diff with repeated lines", "a\na\ny\n", "a\ny\n", "y\na\ny\na\n", Zdiff3, "<<<<<<< ours\n||||||| base\na\na\n=======\ny\n>>>>>>> theirs\na\ny\na\n", 1),
            ("many-match line among unmatched lines is discarded", "c\nc\na\nx\n", "c\nc\nc\nx\na\n", "c\na\nc\nx\nx\n", Merge, "c\n<<<<<<< ours\nc\nc\n=======\na\nc\nx\n>>>>>>> theirs\nx\na\n", 1),
            ("many-match line among unmatched lines is discarded", "c\nc\na\nx\n", "c\nc\nc\nx\na\n", "c\na\nc\nx\nx\n", Diff3, "c\n<<<<<<< ours\nc\nc\n||||||| base\nc\na\n=======\na\nc\nx\n>>>>>>> theirs\nx\na\n", 1),
            ("many-match line among unmatched lines is discarded", "c\nc\na\nx\n", "c\nc\nc\nx\na\n", "c\na\nc\nx\nx\n", Zdiff3, "c\n<<<<<<< ours\nc\nc\n||||||| base\nc\na\n=======\na\nc\nx\n>>>>>>> theirs\nx\na\n", 1),
            ("split point picked like xdl_split", "y\nx\n}\nc\ny\nx\n", "c\n}\n}\ny\nx\n", "y\nx\n}\nc\n}\n", Merge, "c\n}\n<<<<<<< ours\n}\ny\nx\n=======\n>>>>>>> theirs\n", 1),
            ("split point picked like xdl_split", "y\nx\n}\nc\ny\nx\n", "c\n}\n}\ny\nx\n", "y\nx\n}\nc\n}\n", Diff3, "c\n<<<<<<< ours\n}\n}\ny\nx\n||||||| base\ny\nx\n=======\n}\n>>>>>>> theirs\n", 1),
            ("split point picked like xdl_split", "y\nx\n}\nc\ny\nx\n", "c\n}\n}\ny\nx\n", "y\nx\n}\nc\n}\n", Zdiff3, "c\n}\n<<<<<<< ours\n}\ny\nx\n||||||| base\ny\nx\n=======\n>>>>>>> theirs\n", 1),
            ("identical deletion does not separate conflicts", "a\nb\nc\nd\ne\nf\ng\nh\n", "a\nX\nc\nf\nZ\nh\n", "a\nY\nc\nf\nW\nh\n", Merge, "a\n<<<<<<< ours\nX\nc\nf\nZ\n=======\nY\nc\nf\nW\n>>>>>>> theirs\nh\n", 1),
            ("identical deletion does not separate conflicts", "a\nb\nc\nd\ne\nf\ng\nh\n", "a\nX\nc\nf\nZ\nh\n", "a\nY\nc\nf\nW\nh\n", Diff3, "a\n<<<<<<< ours\nX\n||||||| base\nb\n=======\nY\n>>>>>>> theirs\nc\nf\n<<<<<<< ours\nZ\n||||||| base\ng\n=======\nW\n>>>>>>> theirs\nh\n", 2),
            ("identical deletion does not separate conflicts", "a\nb\nc\nd\ne\nf\ng\nh\n", "a\nX\nc\nf\nZ\nh\n", "a\nY\nc\nf\nW\nh\n", Zdiff3, "a\n<<<<<<< ours\nX\n||||||| base\nb\n=======\nY\n>>>>>>> theirs\nc\nf\n<<<<<<< ours\nZ\n||||||| base\ng\n=======\nW\n>>>>>>> theirs\nh\n", 2),
        ];
        for (name, base, ours, theirs, style, want, conflicts) in cases {
            let m = merge_lines_with_style(base, ours, theirs, &Labels::default(), style);
            assert_eq!(m.text, want, "case: {name} ({style:?})");
            assert_eq!(m.conflicts, conflicts, "case: {name} ({style:?})");
        }
    }

    /// FNV-1a, to compare a large output with git's without storing it.
    fn fnv1a(text: &str) -> u64 {
        text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// A large merge (~40k lines a side, thousands of edit steps) where the
    /// Myers search runs past 256 steps and xdiff's snake heuristic and
    /// cost limit pick the split points.
    fn large_merge_inputs() -> (String, String, String) {
        let mut seed: u64 = 0x5eed_d4ab_1e55_0001;
        let mut rnd = |n: u64| xorshift(&mut seed, n);
        let base: Vec<String> = (0..40_000)
            .map(|i| match rnd(20) {
                0 => ["}\n", "{\n", "\n", "return x;\n"][rnd(4) as usize].to_string(),
                _ => format!("line {i}\n"),
            })
            .collect();
        let mut mutate = |side: &str| {
            let (mut out, mut i, mut fresh) = (String::new(), 0, 0);
            while i < base.len() {
                match rnd(100) {
                    0..=2 => {
                        for _ in 0..1 + rnd(15) {
                            fresh += 1;
                            out.push_str(&format!("{side} {fresh}\n"));
                        }
                        i += rnd(16) as usize;
                    }
                    3 => {
                        let j = rnd(base.len() as u64) as usize;
                        let k = (j + 1 + rnd(40) as usize).min(base.len());
                        base[j..k].iter().for_each(|l| out.push_str(l));
                    }
                    _ => {
                        out.push_str(&base[i]);
                        i += 1;
                    }
                }
            }
            out
        };
        let (ours, theirs) = (mutate("ours"), mutate("theirs"));
        (base.concat(), ours, theirs)
    }

    #[test]
    fn large_merge_matches_git_merge_file() {
        let (base, ours, theirs) = large_merge_inputs();
        if let Ok(dir) = std::env::var("YONK_DUMP_LARGE_MERGE") {
            let dir = std::path::Path::new(&dir);
            for (name, text) in [("b", &base), ("o", &ours), ("t", &theirs)] {
                std::fs::write(dir.join(name), text).unwrap();
            }
        }
        let m = merge(&base, &ours, &theirs);
        // From `git merge-file -p -L ours -L base -L theirs o b t` on the
        // files this writes when `YONK_DUMP_LARGE_MERGE=<dir>` is set.
        assert_eq!(
            (fnv1a(&m.text), m.conflicts, m.text.len()),
            (0x58f7_8c61_77c2_376b, 430, 646_929)
        );
    }

    /// Small xorshift generator so tests are deterministic without a crate.
    fn xorshift(seed: &mut u64, n: u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed % n
    }

    pub(super) fn shuffled_for_hist(lines: &[String], seed: &mut u64) -> String {
        shuffled(lines, seed)
    }

    fn shuffled(lines: &[String], seed: &mut u64) -> String {
        let mut v: Vec<&str> = lines.iter().map(String::as_str).collect();
        for i in (1..v.len()).rev() {
            v.swap(i, xorshift(seed, i as u64 + 1) as usize);
        }
        v.concat()
    }

    /// Rebuild `b` from `a` and the hunks, checking that unchanged lines
    /// really are equal: the hunks must be a valid edit script.
    pub(super) fn apply_for_hist(a: &[u32], b: &[u32], hunks: &[Hunk]) -> Vec<u32> {
        apply(a, b, hunks)
    }

    fn apply(a: &[u32], b: &[u32], hunks: &[Hunk]) -> Vec<u32> {
        let (mut out, mut i, mut j) = (Vec::new(), 0, 0);
        for h in hunks {
            assert!(h.a0 >= i && h.b0 >= j && h.a1 >= h.a0 && h.b1 >= h.b0);
            assert_eq!(h.a0 - i, h.b0 - j, "unchanged runs differ in length");
            assert_eq!(a[i..h.a0], b[j..h.b0], "unchanged lines differ");
            out.extend_from_slice(&a[i..h.a0]);
            out.extend_from_slice(&b[h.b0..h.b1]);
            (i, j) = (h.a1, h.b1);
        }
        assert_eq!(a[i..], b[j..], "unchanged tail differs");
        out.extend_from_slice(&a[i..]);
        out
    }

    #[test]
    fn shuffled_20k_line_inputs_merge_fast() {
        let base: Vec<String> = (0..20_000).map(|i| format!("line {i}\n")).collect();
        let mut seed = 0x2545_f491_4f6c_dd1d;
        let ours = shuffled(&base, &mut seed);
        let theirs = shuffled(&base, &mut seed);
        let base = base.concat();

        let start = std::time::Instant::now();
        let m = merge(&base, &ours, &theirs);
        let elapsed = start.elapsed();
        // Two different shuffles of the same lines can't merge cleanly.
        assert!(m.conflicts > 0);
        assert!(m.text.contains("<<<<<<< ours") && m.text.contains(">>>>>>> theirs"));
        // The 1 s budget only means something in an optimized build; debug runs
        // check correctness only. CI's `shuffled-merge-release` job runs this
        // test with `cargo test --release` so the budget is enforced there.
        if !cfg!(debug_assertions) {
            assert!(
                elapsed.as_secs_f64() < 1.0,
                "shuffled merge took {elapsed:?}, budget is 1 s in release"
            );
        }
    }

    #[test]
    fn shuffled_one_side_still_merges_other_sides_edit() {
        // Theirs only changes the first line; ours shuffles everything else.
        // Whatever the diff, a clean result must contain theirs' edit.
        let lines: Vec<String> = (0..5_000).map(|i| format!("l{i}\n")).collect();
        let mut seed = 7;
        let base = lines.concat();
        let ours = format!("l0\n{}", shuffled(&lines[1..], &mut seed));
        let theirs = base.replacen("l0\n", "L0\n", 1);
        let m = merge(&base, &ours, &theirs);
        if m.is_clean() {
            assert!(m.text.starts_with("L0\n"), "theirs' edit was lost");
        }
        assert!(m.text.contains("L0\n"), "theirs' edit was lost");
    }

    #[test]
    fn cost_limited_diff_is_a_valid_edit_script() {
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        for round in 0..3000 {
            let (la, lb) = (xorshift(&mut seed, 60), xorshift(&mut seed, 60));
            let alpha = 2 + xorshift(&mut seed, 8);
            let a: Vec<u32> = (0..la).map(|_| xorshift(&mut seed, alpha) as u32).collect();
            let b: Vec<u32> = (0..lb).map(|_| xorshift(&mut seed, alpha) as u32).collect();
            let cost = [Some(1), Some(2), Some(3), Some(5), None][round % 5];
            let hunks = diff_with_cost(&a, &b, cost);
            assert_eq!(apply(&a, &b, &hunks), b, "a={a:?} b={b:?} cost={cost:?}");
        }
    }

    #[test]
    fn cost_limit_is_not_hit_on_ordinary_diffs() {
        // Small edits stay optimal: the limit only kicks in past 256 steps.
        let a: Vec<u32> = (0..1000).collect();
        let mut b = a.clone();
        b[10] = 5000;
        b.remove(500);
        b.insert(900, 6000);
        assert_eq!(diff(&a, &b), diff_with_cost(&a, &b, Some(usize::MAX / 4)));
        let changed: usize = diff(&a, &b)
            .iter()
            .map(|h| (h.a1 - h.a0) + (h.b1 - h.b0))
            .sum();
        assert_eq!(changed, 4);
    }

    /// Differential test against the real `git merge-file` on small random
    /// inputs, where ties between equally short diffs are everywhere.
    /// Run with `cargo test -p yonk-core -- --ignored line::tests::fuzz`.
    #[test]
    #[ignore = "needs git; slow"]
    fn fuzz_against_git_merge_file() {
        fuzz_against_git(
            0x9e37_79b9_7f4a_7c15,
            2000,
            10,
            4,
            &["a\n", "b\n", "c\n", "{\n", "}\n", "x\n", "y\n", "\n"],
        );
    }

    /// Like [`fuzz_against_git_merge_file`], on files of hundreds of lines
    /// with many edits, so xdiff's line cleanup and split heuristics kick in.
    #[test]
    #[ignore = "needs git; slow"]
    fn fuzz_against_git_merge_file_large() {
        let alphabet: Vec<String> = (0..40).map(|i| format!("l{i}\n")).collect();
        let alphabet: Vec<&str> = alphabet.iter().map(String::as_str).collect();
        fuzz_against_git(0x2545_f491_4f6c_dd1d, 150, 1500, 300, &alphabet);
    }

    fn fuzz_against_git<'a>(
        mut seed: u64,
        rounds: usize,
        max_len: u64,
        max_edits: u64,
        alphabet: &[&'a str],
    ) {
        use std::process::Command;
        let dir =
            std::env::temp_dir().join(format!("yonk-line-fuzz-{}-{seed:x}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut rnd = |n: u64| xorshift(&mut seed, n);
        let n = alphabet.len() as u64;
        let (mut mismatches, mut status_mismatches, mut runs) = (0, 0, 0);
        for _ in 0..rounds {
            let len = rnd(max_len) as usize;
            let base: Vec<&str> = (0..len).map(|_| alphabet[rnd(n) as usize]).collect();
            let mut mutate = |v: &Vec<&'a str>| {
                let mut v = v.clone();
                for _ in 0..rnd(max_edits) {
                    let at = rnd(v.len() as u64 + 1) as usize;
                    match rnd(3) {
                        0 => v.insert(at, alphabet[rnd(n) as usize]),
                        1 if at < v.len() => {
                            v.remove(at);
                        }
                        _ if at < v.len() => v[at] = alphabet[rnd(n) as usize],
                        _ => {}
                    }
                }
                v.concat()
            };
            let (b, o, t) = (base.concat(), mutate(&base), mutate(&base));
            for (style, flag, marker_size) in [
                (ConflictStyle::Merge, None, 7),
                (ConflictStyle::Diff3, Some("--diff3"), 7),
                (ConflictStyle::Zdiff3, Some("--zdiff3"), 10),
            ] {
                for (name, text) in [("b", &b), ("o", &o), ("t", &t)] {
                    std::fs::write(dir.join(name), text).unwrap();
                }
                let mut cmd = Command::new("git");
                cmd.current_dir(&dir).args([
                    "merge-file",
                    "-p",
                    "-L",
                    "ours",
                    "-L",
                    "base",
                    "-L",
                    "theirs",
                ]);
                if let Some(f) = flag {
                    cmd.arg(f);
                }
                cmd.arg(format!("--marker-size={marker_size}"));
                let out = cmd.args(["o", "b", "t"]).output().unwrap();
                let git = String::from_utf8(out.stdout).unwrap();
                let opts = MergeOptions {
                    style,
                    marker_size,
                    ..MergeOptions::default()
                };
                let ours = merge_lines_with_options(&b, &o, &t, &Labels::default(), &opts);
                runs += 1;
                if out.status.success() != ours.is_clean() {
                    status_mismatches += 1;
                }
                if git != ours.text {
                    mismatches += 1;
                    eprintln!("MISMATCH {style:?}\nbase={b:?}\nours={o:?}\ntheirs={t:?}\ngit ={git:?}\nyonk={:?}\n", ours.text);
                }
            }
        }
        std::fs::remove_dir_all(&dir).ok();
        eprintln!("{mismatches}/{runs} outputs differ from git; {status_mismatches} differ on clean vs conflict");
        // The diff is a port of xdiff's, ties included, so output must be
        // byte-identical to git's.
        assert_eq!(mismatches, 0, "outputs differ from git");
        assert_eq!(status_mismatches, 0, "clean vs conflict differs from git");
    }

    /// `zdiff3` can move every line of both sides out of a conflict at the
    /// end of the file. Without a final newline, git (2.43) then glues the
    /// opening marker to the last line (`}<<<<<<< ours`); it must start its
    /// own line, or nobody can find the conflict.
    #[test]
    fn zdiff3_marker_starts_its_own_line_after_an_unterminated_one() {
        let base = "c\n\nb\n\nb\nc\n}\n}\nc";
        let ours = "c\n\n\nb\n}\nc\n}";
        let theirs = "c\n\nb\n\nb\n}\nc\n}";
        let want =
            "c\n\n\nb\n}\nc\n}\n<<<<<<< ours\n||||||| base\nc\n}\n}\nc\n=======\n>>>>>>> theirs\n";
        for eol in ["\n", "\r\n"] {
            let [b, o, t, want] = [base, ours, theirs, want].map(|s| s.replace('\n', eol));
            let m = merge_lines_with_style(&b, &o, &t, &Labels::default(), ConflictStyle::Zdiff3);
            assert_eq!(m.text, want);
            assert_eq!(m.conflicts, 1);
        }
    }
}

#[cfg(test)]
mod histogram_tests {
    use super::*;
    use std::process::Command;

    /// Hunks of `git diff --no-index -U1 --no-indent-heuristic
    /// --diff-algorithm=<alg> a b`, in [`Hunk`] form. Not `-U0`: without
    /// context git trims a common tail off both files before diffing
    /// (`trim_common_tail`), which a merge doesn't do. The changed lines are
    /// read from the `-`/`+` lines of the patch.
    pub(super) fn git_diff_hunks(dir: &std::path::Path, alg: &str, a: &str, b: &str) -> Vec<Hunk> {
        std::fs::write(dir.join("a"), a).unwrap();
        std::fs::write(dir.join("b"), b).unwrap();
        let out = Command::new("git")
            .current_dir(dir)
            .args(["diff", "--no-index", "--no-ext-diff", "--no-color", "-U1"])
            .args(["--no-indent-heuristic", &format!("--diff-algorithm={alg}")])
            .args(["a", "b"])
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let mut ca = vec![false; a.split_inclusive('\n').count()];
        let mut cb = vec![false; b.split_inclusive('\n').count()];
        let start = |s: &str| {
            let (start, count) = match s.split_once(',') {
                Some((s, c)) => (s.parse::<usize>().unwrap(), c.parse::<usize>().unwrap()),
                None => (s.parse::<usize>().unwrap(), 1),
            };
            if count == 0 {
                start
            } else {
                start - 1
            }
        };
        let (mut i, mut j) = (0, 0);
        let mut in_hunk = false;
        for l in text.lines() {
            if let Some(h) = l.strip_prefix("@@ -") {
                let mut parts = h.split(' ');
                i = start(parts.next().unwrap());
                j = start(parts.next().unwrap().trim_start_matches('+'));
                in_hunk = true;
                continue;
            }
            if !in_hunk {
                continue;
            }
            match l.as_bytes().first() {
                Some(b' ') => (i, j) = (i + 1, j + 1),
                Some(b'-') => {
                    ca[i] = true;
                    i += 1;
                }
                Some(b'+') => {
                    cb[j] = true;
                    j += 1;
                }
                _ => {}
            }
        }
        hunks(&ca, &cb)
    }

    fn ids(a: &str, b: &str) -> (Vec<u32>, Vec<u32>) {
        let mut table = HashMap::new();
        let la: Vec<&str> = a.split_inclusive('\n').collect();
        let lb: Vec<&str> = b.split_inclusive('\n').collect();
        (intern(&mut table, &la), intern(&mut table, &lb))
    }

    #[test]
    #[ignore = "needs git and YONK_HIST_A / YONK_HIST_B"]
    fn histogram_diff_of_files_matches_git() {
        let (Ok(a), Ok(b)) = (std::env::var("YONK_HIST_A"), std::env::var("YONK_HIST_B")) else {
            eprintln!("set YONK_HIST_A and YONK_HIST_B to two files to diff");
            return;
        };
        let a = std::fs::read_to_string(a).unwrap();
        let b = std::fs::read_to_string(b).unwrap();
        let dir = std::env::temp_dir().join(format!("yonk-hist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (ia, ib) = ids(&a, &b);
        let got = diff_alg(&ia, &ib, DiffAlgorithm::Histogram);
        let want = git_diff_hunks(&dir, "histogram", &a, &b);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(got, want);
    }

    /// Differential test of the raw two-way histogram diff against `git
    /// diff --diff-algorithm=histogram` on small random inputs.
    #[test]
    #[ignore = "needs git; slow"]
    fn fuzz_histogram_diff_against_git_diff() {
        fuzz_diff(
            0x9e37_79b9_7f4a_7c15,
            3000,
            12,
            &["a\n", "b\n", "c\n", "\n", "}\n"],
        );
    }

    #[test]
    #[ignore = "needs git; slow"]
    fn fuzz_histogram_diff_against_git_diff_large() {
        let alphabet: Vec<String> = (0..30).map(|i| format!("l{i}\n")).collect();
        let alphabet: Vec<&str> = alphabet.iter().map(String::as_str).collect();
        fuzz_diff(0x2545_f491_4f6c_dd1d, 500, 80, &alphabet);
    }

    fn fuzz_diff(mut seed: u64, rounds: usize, max_len: u64, alphabet: &[&str]) {
        let dir =
            std::env::temp_dir().join(format!("yonk-hist-fuzz-{}-{seed:x}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut rnd = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let n = alphabet.len() as u64;
        let mut bad = 0;
        for _ in 0..rounds {
            let a: String = (0..rnd(max_len))
                .map(|_| alphabet[rnd(n) as usize])
                .collect();
            let b: String = (0..rnd(max_len))
                .map(|_| alphabet[rnd(n) as usize])
                .collect();
            let (ia, ib) = ids(&a, &b);
            let got = diff_alg(&ia, &ib, DiffAlgorithm::Histogram);
            let want = git_diff_hunks(&dir, "histogram", &a, &b);
            if got != want {
                bad += 1;
                if bad < 4 {
                    eprintln!("MISMATCH a={a:?} b={b:?}\n got={got:?}\nwant={want:?}");
                }
            }
        }
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(bad, 0, "{bad}/{rounds} diffs differ from git");
    }

    /// Fallback path: every common line occurs more than 64 times in `a`,
    /// so xdiff diffs the range with Myers instead.
    #[test]
    #[ignore = "needs git; slow"]
    fn fuzz_histogram_diff_against_git_diff_repetitive() {
        fuzz_diff(0x5eed_d4ab_1e55_0001, 300, 300, &["a\n", "b\n", "\n"]);
    }

    /// Whether this git's `merge-file` takes `--diff-algorithm` (git 2.44+).
    fn merge_file_has_diff_algorithm() -> bool {
        Command::new("git")
            .args(["merge-file", "-h"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("diff-algorithm"))
            .unwrap_or(false)
    }

    /// Set (to anything but empty or `0`) in CI, where git is 2.44 or newer:
    /// the merge fuzz then fails instead of quietly skipping the byte-exact
    /// `git merge-file --diff-algorithm=histogram` check.
    const REQUIRE_BYTE_EXACT_ENV: &str = "YONK_REQUIRE_BYTE_EXACT";

    /// Whether the merge fuzz runs its byte-exact check, given whether this
    /// git's `merge-file` has `--diff-algorithm` and the value of
    /// [`REQUIRE_BYTE_EXACT_ENV`]. An error when the check is required but
    /// git is too old, so a CI job can't pass without running it.
    fn byte_exact_check(git_has_it: bool, require: Option<&str>) -> Result<bool, String> {
        let required = require.is_some_and(|v| !v.is_empty() && v != "0");
        if required && !git_has_it {
            return Err(format!(
                "{REQUIRE_BYTE_EXACT_ENV} is set but this git's merge-file has no \
                 --diff-algorithm (needs git 2.44 or newer)"
            ));
        }
        Ok(git_has_it)
    }

    #[test]
    fn byte_exact_check_fails_when_required_and_git_is_too_old() {
        for (has, require, want) in [
            (true, None, Ok(true)),
            (false, None, Ok(false)),
            (false, Some(""), Ok(false)),
            (false, Some("0"), Ok(false)),
            (true, Some("1"), Ok(true)),
            (false, Some("1"), Err(())),
            (false, Some("yes"), Err(())),
        ] {
            let got = byte_exact_check(has, require).map_err(|_| ());
            assert_eq!(got, want, "has={has} require={require:?}");
        }
    }

    /// `git merge-tree --write-tree` of `ours` and `theirs` over `base`, all
    /// as file `f` in a scratch repo: `merge-ort`, which always diffs with
    /// histogram. Returns whether it is clean, the text `git merge` writes
    /// (with conflict markers if not), and the labels on its markers (the
    /// ours and theirs commit ids).
    pub(super) fn git_merge_ort_text(
        repo: &std::path::Path,
        b: &str,
        o: &str,
        t: &str,
    ) -> (bool, String, Labels) {
        let git = |args: &[&str], input: Option<&str>| {
            use std::io::Write;
            let mut child = Command::new("git")
                .current_dir(repo)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(input.unwrap_or("").as_bytes()).unwrap();
            drop(stdin);
            let out = child.wait_with_output().unwrap();
            (out.status.success(), String::from_utf8(out.stdout).unwrap())
        };
        let commit = |text: &str, parent: Option<&str>| {
            let blob = git(&["hash-object", "-w", "--stdin"], Some(text)).1;
            let tree = git(
                &["mktree"],
                Some(&format!("100644 blob {}\tf\n", blob.trim())),
            )
            .1;
            let mut args = vec!["commit-tree", tree.trim(), "-m", "x"];
            if let Some(p) = parent {
                args.extend(["-p", p]);
            }
            git(&args, None).1.trim().to_string()
        };
        let cb = commit(b, None);
        let (co, ct) = (commit(o, Some(&cb)), commit(t, Some(&cb)));
        let (clean, out) = git(&["merge-tree", "--write-tree", &co, &ct], None);
        let tree = out.lines().next().unwrap().to_string();
        let text = git(&["cat-file", "blob", &format!("{tree}:f")], None).1;
        let labels = Labels {
            ours: co,
            base: String::new(),
            theirs: ct,
        };
        (clean, text, labels)
    }

    /// Whether `git` runs here; tests against real git skip without it.
    fn have_git() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    /// `ours` and `theirs` each change the first and last line of `base`,
    /// differently, with `gap` (lines both keep) in between.
    fn two_conflicts(gap: &str) -> (String, String, String) {
        (
            format!("a\n{gap}b\n"),
            format!("a1\n{gap}b1\n"),
            format!("a2\n{gap}b2\n"),
        )
    }

    /// The merge level changes how conflicts are grouped in the `merge`
    /// style and nothing else: at `ZealousAlnum` (`git merge-file`) a gap of
    /// four or more lines with no letters or digits is folded into one
    /// conflict; at `Zealous` (`git merge`) only gaps of at most three lines
    /// are. Expected texts were read from `git merge-file -p` and
    /// `git merge-tree --write-tree` (git 2.43).
    #[test]
    fn merge_level_groups_conflicts_like_git() {
        use MergeLevel::{Zealous, ZealousAlnum};
        let split = "<<<<<<< ours\na1\n=======\na2\n>>>>>>> theirs\n}\n\n}\n\n\
                     <<<<<<< ours\nb1\n=======\nb2\n>>>>>>> theirs\n";
        let joined = "<<<<<<< ours\na1\n}\n\n}\n\nb1\n=======\na2\n}\n\n}\n\nb2\n>>>>>>> theirs\n";
        // (gap, level, conflicts, expected text or "" to skip the text check)
        let cases: [(&str, MergeLevel, usize, &str); 8] = [
            ("}\n\n}\n\n", ZealousAlnum, 1, joined),
            ("}\n\n}\n\n", Zealous, 2, split),
            ("x\ny\nz\n", ZealousAlnum, 1, ""),
            ("x\ny\nz\n", Zealous, 1, ""),
            ("}\n\n}\n", Zealous, 1, ""),
            ("w\nx\ny\nz\n", ZealousAlnum, 2, ""),
            ("w\nx\ny\nz\n", Zealous, 2, ""),
            ("}\n}\n}\n}\n}\n}\n", Zealous, 2, ""),
        ];
        for alg in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            for (gap, level, conflicts, want) in cases {
                let (b, o, t) = two_conflicts(gap);
                let opts = MergeOptions {
                    diff_algorithm: alg,
                    level,
                    ..MergeOptions::default()
                };
                let m = merge_lines_with_options(&b, &o, &t, &Labels::default(), &opts);
                assert_eq!(m.conflicts, conflicts, "{alg:?} {level:?} gap={gap:?}");
                if !want.is_empty() {
                    assert_eq!(m.text, want, "{alg:?} {level:?} gap={gap:?}");
                }
            }
        }
    }

    /// Clean vs conflict, and the `diff3` and `zdiff3` output, do not depend
    /// on the level (git forces diff3 down to `XDL_MERGE_EAGER` and refines
    /// zdiff3 on its own).
    #[test]
    fn merge_level_changes_only_merge_style_grouping() {
        let cases = [
            two_conflicts("}\n\n}\n\n"),
            two_conflicts("w\nx\ny\nz\n"),
            ("a\nb\n".into(), "a\nb\nc\n".into(), "z\na\nb\n".into()),
            ("a\n".into(), "b\n".into(), "b\n".into()),
        ];
        for (b, o, t) in &cases {
            for style in [
                ConflictStyle::Merge,
                ConflictStyle::Diff3,
                ConflictStyle::Zdiff3,
            ] {
                let at = |level| {
                    let opts = MergeOptions {
                        style,
                        level,
                        diff_algorithm: DiffAlgorithm::Histogram,
                        ..MergeOptions::default()
                    };
                    merge_lines_with_options(b, o, t, &Labels::default(), &opts)
                };
                let (alnum, zealous) = (at(MergeLevel::ZealousAlnum), at(MergeLevel::Zealous));
                assert_eq!(alnum.is_clean(), zealous.is_clean(), "{style:?} {b:?}");
                if style != ConflictStyle::Merge {
                    assert_eq!(alnum, zealous, "{style:?} {b:?}");
                }
            }
        }
    }

    /// Histogram diff at `Zealous` writes conflicts byte for byte as
    /// `git merge` (merge-ort, via `git merge-tree`) does, where
    /// `ZealousAlnum` would group them differently. Skips without git.
    #[test]
    fn zealous_histogram_matches_git_merge_conflicts() {
        if !have_git() {
            eprintln!("git not found; skipping");
            return;
        }
        let dir = std::env::temp_dir().join(format!("yonk-zealous-{}", std::process::id()));
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        assert!(Command::new("git")
            .args(["init", "-q"])
            .arg(&repo)
            .status()
            .unwrap()
            .success());
        let cases = [
            two_conflicts("}\n\n}\n\n"),
            two_conflicts("  }\n\n  // ---\n\n"),
            two_conflicts("w\nx\ny\nz\n"),
            two_conflicts("}\n\n}\n"),
            (
                "f(\n  1,\n);\n\n\n\ng(\n  2,\n);\n".into(),
                "f(\n  10,\n);\n\n\n\ng(\n  20,\n);\n".into(),
                "f(\n  11,\n);\n\n\n\ng(\n  21,\n);\n".into(),
            ),
        ];
        for (b, o, t) in &cases {
            let (clean, git_text, labels) = git_merge_ort_text(&repo, b, o, t);
            let opts = MergeOptions {
                diff_algorithm: DiffAlgorithm::Histogram,
                level: MergeLevel::Zealous,
                ..MergeOptions::default()
            };
            let m = merge_lines_with_options(b, o, t, &labels, &opts);
            assert_eq!(m.is_clean(), clean, "base={b:?}");
            assert_eq!(m.text, git_text, "base={b:?}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Differential test of the histogram merge against real git on small
    /// random inputs: against `git merge` (`merge-ort`, histogram) for clean
    /// vs conflict and the clean text, and, where git has it (2.44+),
    /// byte for byte against `git merge-file --diff-algorithm=histogram` in
    /// every conflict style. Run with
    /// `cargo test -p yonk-core -- --ignored histogram`. CI's
    /// `histogram-fuzz` job runs it on git 2.54+ with
    /// `YONK_REQUIRE_BYTE_EXACT=1`, so the byte-exact check can't be skipped.
    #[test]
    #[ignore = "needs git; slow"]
    fn fuzz_histogram_merge_against_git() {
        fuzz_merge(
            0x9e37_79b9_7f4a_7c15,
            1500,
            12,
            4,
            &["a\n", "b\n", "c\n", "{\n", "}\n", "\n"],
        );
    }

    /// Like [`fuzz_histogram_merge_against_git`], on files of hundreds of
    /// lines with many edits.
    #[test]
    #[ignore = "needs git; slow"]
    fn fuzz_histogram_merge_against_git_large() {
        let alphabet: Vec<String> = (0..40).map(|i| format!("l{i}\n")).collect();
        let alphabet: Vec<&str> = alphabet.iter().map(String::as_str).collect();
        fuzz_merge(0x2545_f491_4f6c_dd1d, 200, 400, 60, &alphabet);
    }

    fn fuzz_merge<'a>(
        mut seed: u64,
        rounds: usize,
        max_len: u64,
        max_edits: u64,
        alphabet: &[&'a str],
    ) {
        let dir =
            std::env::temp_dir().join(format!("yonk-hist-merge-{}-{seed:x}", std::process::id()));
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        assert!(Command::new("git")
            .args(["init", "-q"])
            .arg(&repo)
            .status()
            .unwrap()
            .success());
        let require = std::env::var(REQUIRE_BYTE_EXACT_ENV).ok();
        let byte_exact = byte_exact_check(merge_file_has_diff_algorithm(), require.as_deref())
            .unwrap_or_else(|e| panic!("{e}"));
        let mut rnd = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let n = alphabet.len() as u64;
        let (mut bad, mut runs) = (0, 0);
        for _ in 0..rounds {
            let base: Vec<&str> = (0..rnd(max_len))
                .map(|_| alphabet[rnd(n) as usize])
                .collect();
            let mut mutate = |v: &Vec<&'a str>| {
                let mut v = v.clone();
                for _ in 0..rnd(max_edits) {
                    let at = rnd(v.len() as u64 + 1) as usize;
                    match rnd(3) {
                        0 => v.insert(at, alphabet[rnd(n) as usize]),
                        1 if at < v.len() => {
                            v.remove(at);
                        }
                        _ if at < v.len() => v[at] = alphabet[rnd(n) as usize],
                        _ => {}
                    }
                }
                v.concat()
            };
            let (b, o, t) = (base.concat(), mutate(&base), mutate(&base));
            let hist = |style| MergeOptions {
                style,
                diff_algorithm: DiffAlgorithm::Histogram,
                ..MergeOptions::default()
            };
            let ours = merge_lines_with_options(
                &b,
                &o,
                &t,
                &Labels::default(),
                &hist(ConflictStyle::Merge),
            );
            runs += 1;
            let (clean, ort, labels) = git_merge_ort_text(&repo, &b, &o, &t);
            // `git merge` joins conflicts at `XDL_MERGE_ZEALOUS`.
            let zealous = MergeOptions {
                level: MergeLevel::Zealous,
                ..hist(ConflictStyle::Merge)
            };
            let mine = merge_lines_with_options(&b, &o, &t, &labels, &zealous);
            if clean != ours.is_clean() || clean != mine.is_clean() || ort != mine.text {
                bad += 1;
                eprintln!("MISMATCH vs merge-ort\nbase={b:?}\nours={o:?}\ntheirs={t:?}\ngit ={ort:?}\nyonk={:?}\n", mine.text);
            }
            if !byte_exact {
                continue;
            }
            for (style, flag) in [
                (ConflictStyle::Merge, None),
                (ConflictStyle::Diff3, Some("--diff3")),
                (ConflictStyle::Zdiff3, Some("--zdiff3")),
            ] {
                for (name, text) in [("b", &b), ("o", &o), ("t", &t)] {
                    std::fs::write(dir.join(name), text).unwrap();
                }
                let mut cmd = Command::new("git");
                cmd.current_dir(&dir)
                    .args(["merge-file", "-p", "--diff-algorithm=histogram"])
                    .args(["-L", "ours", "-L", "base", "-L", "theirs"]);
                if let Some(f) = flag {
                    cmd.arg(f);
                }
                let out = cmd.args(["o", "b", "t"]).output().unwrap();
                let git = String::from_utf8(out.stdout).unwrap();
                let m = merge_lines_with_options(&b, &o, &t, &Labels::default(), &hist(style));
                runs += 1;
                if git != m.text || out.status.success() != m.is_clean() {
                    bad += 1;
                    eprintln!("MISMATCH vs merge-file {style:?}\nbase={b:?}\nours={o:?}\ntheirs={t:?}\ngit ={git:?}\nyonk={:?}\n", m.text);
                }
            }
        }
        std::fs::remove_dir_all(&dir).ok();
        eprintln!("{bad}/{runs} differ from git (byte-exact merge-file check: {byte_exact})");
        assert_eq!(bad, 0, "histogram merges differ from git");
    }

    #[test]
    fn histogram_shuffled_20k_line_inputs_merge_fast() {
        let base: Vec<String> = (0..20_000).map(|i| format!("line {i}\n")).collect();
        let mut seed = 0x2545_f491_4f6c_dd1d;
        let ours = super::tests::shuffled_for_hist(&base, &mut seed);
        let theirs = super::tests::shuffled_for_hist(&base, &mut seed);
        let base = base.concat();
        let opts = MergeOptions {
            diff_algorithm: DiffAlgorithm::Histogram,
            ..MergeOptions::default()
        };
        let start = std::time::Instant::now();
        let m = merge_lines_with_options(&base, &ours, &theirs, &Labels::default(), &opts);
        let elapsed = start.elapsed();
        assert!(m.conflicts > 0);
        // Like `shuffled_20k_line_inputs_merge_fast`: the 1 s budget only
        // means something in an optimized build.
        if !cfg!(debug_assertions) {
            assert!(
                elapsed.as_secs_f64() < 1.0,
                "histogram shuffled merge took {elapsed:?}, budget is 1 s in release"
            );
        }
    }

    fn hist(a: &str, b: &str) -> Vec<(usize, usize, usize, usize)> {
        let (ia, ib) = ids(a, b);
        diff_alg(&ia, &ib, DiffAlgorithm::Histogram)
            .iter()
            .map(|h| (h.a0, h.a1, h.b0, h.b1))
            .collect()
    }

    /// Inputs where histogram and Myers pick different diffs, and inputs
    /// that take xdiff's fallback to Myers. Expected hunks were read from
    /// `git diff --no-index -U1 --no-indent-heuristic
    /// --diff-algorithm=histogram a b` (git 2.43, and git 2.56 for the cases
    /// git 2.54's re-diff of shifted groups changed); see
    /// `fuzz_histogram_diff_against_git_diff` for the same check at scale.
    #[test]
    fn histogram_diff_matches_git_diff() {
        type Hunks = &'static [(usize, usize, usize, usize)];
        let x65 = format!("{}z\n", "x\n".repeat(65));
        let mixed = format!(
            "q\n{}{}{}z\n",
            "x\n".repeat(40),
            "y\n".repeat(30),
            "x\n".repeat(30)
        );
        let mixed_b = format!("{}{}q\n", "y\n".repeat(5), "x\n".repeat(3));
        let w_x3 = format!("w\n{}", "x\n".repeat(3));
        let cases: Vec<(&str, &str, Hunks)> = vec![
            // git < 2.54 gives one hunk, [(0, 3, 0, 2)]: the group slid
            // over `c` and was kept whole instead of diffed again.
            ("c\n\nb\n}\n", "}\nc\n}\n", &[(0, 0, 0, 1), (1, 3, 2, 2)]),
            (
                "b\na\n}\n}\nb\nc\na\n}\n",
                "a\n}\na\n}\nb\n\n}\n\n",
                &[(0, 1, 0, 0), (3, 6, 2, 2), (8, 8, 4, 8)],
            ),
            (
                "\na\na\n}\n}\nc\n",
                "c\n}\n\n}\n\n",
                &[(0, 5, 0, 0), (6, 6, 1, 5)],
            ),
            (
                "a\nc\n\n",
                "a\na\nc\n}\n\nc\n\nc\n",
                &[(1, 1, 1, 2), (2, 2, 3, 4), (3, 3, 5, 8)],
            ),
            // git < 2.54: [(0, 4, 0, 4)].
            (
                "c\na\nb\n\n}\n",
                "}\n}\nc\nb\n}\n",
                &[(0, 0, 0, 2), (1, 2, 3, 3), (3, 4, 4, 4)],
            ),
            ("a\n\n}\n\n\n\n\n", "\n\na\n", &[(0, 0, 0, 2), (1, 7, 3, 3)]),
            // The only common line occurs 65 times: Myers fallback.
            (&x65, &w_x3, &[(0, 0, 0, 1), (3, 66, 4, 4)]),
            // `q` occurs once: histogram anchors on it, unlike Myers.
            (&mixed, &mixed_b, &[(0, 0, 0, 8), (1, 102, 9, 9)]),
            ("", "a\n", &[(0, 0, 0, 1)]),
            ("a\n", "", &[(0, 1, 0, 0)]),
            ("a\nb\n", "a\nb\n", &[]),
            ("a\nb", "a\nb\n", &[(1, 2, 1, 2)]),
        ];
        for (a, b, want) in cases {
            assert_eq!(hist(a, b), want, "a={a:?} b={b:?}");
        }
    }

    #[test]
    fn histogram_falls_back_to_myers_when_lines_are_too_common() {
        let a: Vec<u32> = std::iter::repeat_n(0, 65).chain([1]).collect();
        let b = [2, 0, 0, 0];
        let mut h = Histogram {
            a: &a,
            b: &b,
            rec_of_id: vec![NO_RECORD; 3],
            recs: Vec::new(),
            line_map: Vec::new(),
            next_ptrs: Vec::new(),
        };
        assert!(matches!(h.find_lcs(1, a.len(), 1, b.len()), Lcs::Fallback));
        // The index is left empty for the next range.
        assert!(h.rec_of_id.iter().all(|&r| r == NO_RECORD));
        // 64 occurrences are still used as an anchor.
        let a: Vec<u32> = std::iter::repeat_n(0, 64).chain([1]).collect();
        let mut h = Histogram { a: &a, ..h };
        assert!(matches!(h.find_lcs(1, a.len(), 1, b.len()), Lcs::Found(_)));
    }

    #[test]
    fn histogram_diff_is_a_valid_edit_script() {
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        for _ in 0..3000 {
            let (la, lb) = (xorshift(&mut seed, 120), xorshift(&mut seed, 120));
            let alpha = 1 + xorshift(&mut seed, 8);
            let a: Vec<u32> = (0..la).map(|_| xorshift(&mut seed, alpha) as u32).collect();
            let b: Vec<u32> = (0..lb).map(|_| xorshift(&mut seed, alpha) as u32).collect();
            let hunks = diff_alg(&a, &b, DiffAlgorithm::Histogram);
            assert_eq!(
                super::tests::apply_for_hist(&a, &b, &hunks),
                b,
                "a={a:?} b={b:?}"
            );
        }
    }

    fn xorshift(seed: &mut u64, n: u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed % n
    }

    /// Regressions from the benchmark (flask 3a9d54f `src/flask/ctx.py`,
    /// Chart.js 148c66f `src/core/core.controller.js`): `git merge` merged
    /// the file cleanly, `git merge-file` and Yonk's Myers line merge
    /// conflicted. Each row: base, ours, theirs, `git merge-file -p -L ours
    /// -L base -L theirs` (Myers), and the file `git merge` (merge-ort,
    /// histogram) wrote (git 2.43).
    #[test]
    fn histogram_merges_cleanly_where_git_merge_does() {
        // Shaped like flask's: both sides rewrite a docstring identically;
        // ours also adds a line far above. Myers lines the shared blank line
        // up differently in the two diffs, so the identical change becomes
        // a conflict whose two sides are the same text.
        let base =
            "a0\na1\n    \"\"\"Old one.\n    Old two.\n\n    Example::\n\n        code()\nz0\n";
        let theirs = "a0\na1\n    \"\"\"New one.\n\n    .. warning::\n\n        Careful.\n\n    \
                      In order.\n\n    .. code-block:: python\n\n        code()\nz0\n";
        let ours = format!("\n{theirs}");
        let flask_myers = "\na0\na1\n    \"\"\"New one.\n<<<<<<< ours\n\n    .. warning::\n\n        \
                           Careful.\n\n    In order.\n\n=======\n\n    .. warning::\n\n        \
                           Careful.\n\n    In order.\n\n>>>>>>> theirs\n    .. code-block:: python\n\n        \
                           code()\nz0\n";
        // Chart.js's case, reduced by delta debugging.
        let chart_base =
            "\t\t\tthis.ensureScalesHaveIDs();\n\t\t\tthis.buildOrUpdateControllers();\n\
            \t\t\tthis.buildScales();\n\t\t\tthis.updateLayout();\n\t\t\tthis.resetElements();\n\
            \t\t\tthis.initToolTip();\n\t\t\tthis.update();\n\n\n\
            \t\t\thelpers.each(this.data.datasets, function(dataset, datasetIndex) {\n\
            \t\t\t\tif (this.isDatasetVisible(datasetIndex)) {\n\
            \t\t\t\t\tvar meta = this.getDatasetMeta(datasetIndex);\n\t\t\t}, this);\n\
            \t\t\tvar canvas = this.chart.canvas;\n\t\t\tcanvas.width = this.chart.width;\n\
            \t\t\tcanvas.height = this.chart.height;\n\n";
        let chart_ours = "\n\t\t\t}\n\n\n";
        let chart_theirs = chart_base.replacen(
            "\t\t\tthis.update();\n\n\n",
            "\t\t\tthis.update();\n\n\t\t\tcanvas.width = chart.width = newWidth;\n\n",
            1,
        );
        let cases = [
            (base, ours.as_str(), theirs, flask_myers, ours.as_str()),
            (
                chart_base,
                chart_ours,
                chart_theirs.as_str(),
                "\n<<<<<<< ours\n\t\t\t}\n=======\n\t\t\tcanvas.width = chart.width = newWidth;\n>>>>>>> theirs\n\n\n",
                "\n\t\t\t}\n\n\t\t\tcanvas.width = chart.width = newWidth;\n\n",
            ),
        ];
        for (b, o, t, myers_want, ort_want) in cases {
            let myers = merge_lines(b, o, t, &Labels::default());
            assert_eq!(myers.text, myers_want);
            assert_eq!(myers.conflicts, 1);
            for style in [
                ConflictStyle::Merge,
                ConflictStyle::Diff3,
                ConflictStyle::Zdiff3,
            ] {
                let opts = MergeOptions {
                    style,
                    diff_algorithm: DiffAlgorithm::Histogram,
                    ..MergeOptions::default()
                };
                let m = merge_lines_with_options(b, o, t, &Labels::default(), &opts);
                assert_eq!(m.text, ort_want, "{style:?}");
                assert!(m.is_clean());
            }
        }
    }

    /// git 2.54 re-diffs a histogram change group that moved or grew while
    /// sliding (xdiff's "re-diff shifted change groups when using histogram
    /// algorithm"). Here the histogram diff of base and theirs ends up, after
    /// sliding, with one group replacing `e b b` by `b a e`; diffed again,
    /// `e` and a `b` match, so the conflict shrinks to the lines the two
    /// sides really disagree on. Hunks from `git diff --histogram` and text
    /// from `git merge` (merge-tree), both git 2.56.1; git 2.43 conflicted
    /// over the whole file. CI's `line_fallback_matches_git_merge` found it.
    #[test]
    fn histogram_rediffs_a_shifted_group_like_git_2_54() {
        let (base, ours, theirs) = ("e\nb\nb\na\n", "e\n", "b\na\ne\nb\na\n");
        assert_eq!(
            hist(base, theirs),
            [(0, 0, 0, 2), (1, 2, 3, 3)],
            "re-diffed: `e` and one `b` match again"
        );
        let opts = |style| MergeOptions {
            style,
            diff_algorithm: DiffAlgorithm::Histogram,
            level: MergeLevel::Zealous,
            ..MergeOptions::default()
        };
        let labels = Labels::default();
        let m = merge_lines_with_options(base, ours, theirs, &labels, &opts(ConflictStyle::Merge));
        assert_eq!(
            m.text,
            "b\na\ne\n<<<<<<< ours\n=======\nb\na\n>>>>>>> theirs\n"
        );
        assert_eq!(m.conflicts, 1);
        // Myers (`git merge-file`) has no re-diff and is unchanged.
        let myers = merge_lines(base, ours, theirs, &labels);
        assert_eq!(myers.conflicts, 1);
    }
}
