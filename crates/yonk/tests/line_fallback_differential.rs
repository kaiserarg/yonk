//! Differential test: Yonk's line fallback against git's own line merges.
//!
//! For a file Yonk does not parse (a `.txt` path), its merge must never be
//! worse than git's: the merged text, the conflict count and the exit status
//! must equal git's, in each of the merge, diff3 and zdiff3 conflict styles.
//!
//! Two references, both available in every git CI or a developer runs:
//!
//! - `git merge-file -p` (Myers diff, `XDL_MERGE_ZEALOUS_ALNUM`): compared
//!   byte for byte with Yonk's line merge in its default (merge-file) mode.
//! - `git merge-tree --write-tree` (git 2.40+ for `--stdin`): the content
//!   merge `git merge` itself runs (merge-ort: histogram diff,
//!   `XDL_MERGE_ZEALOUS`), which is what the `yonk merge` driver stands in
//!   for. Compared with Yonk's line merge in driver mode and with the real
//!   `yonk merge` binary. git names the conflict markers after the commits
//!   it merges, so marker labels are blanked on both sides before comparing;
//!   every other byte must match. This replaces `git merge-file
//!   --diff-algorithm=histogram`, which needs git 2.44+ and does not group
//!   conflicts the way `git merge` (and so the driver) does.
//!
//! Inputs are random 3-way texts over a small alphabet of lines, so the two
//! sides' edits overlap, repeat lines and touch the file's ends often. The
//! generator is a fixed-seed PRNG: every run checks the same cases, and
//! `YONK_DIFF_SEED=<n>` explores others. On a mismatch the case is shrunk
//! line by line and printed as a reproducer.
//!
//! Without git on PATH the tests print a note and pass; with a git too old
//! for `merge-tree --stdin` only the `git merge` comparisons are skipped,
//! with a printed note. `line_fallback_matches_git_merge` (full output
//! against `git merge`) also needs git 2.54+, whose histogram diff Yonk
//! follows: on older git it skips that comparison with a note, except under
//! `CI=true`, where it fails instead so CI never skips it silently. No
//! network: only local git.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use yonk_core::line::{self, ConflictStyle, DiffAlgorithm, MergeLevel};
use yonk_core::merge::merge_files_report;
use yonk_core::{MergeOptions, MergeOutcome};

/// Cases per style for the byte-for-byte tests (the acceptance criterion).
const CASES: usize = 2_000;
/// Cases per style for the exit-status test.
const EXIT_CASES: usize = 500;
/// Cases per style run through the `yonk merge` binary (one spawn each).
const DRIVER_CASES: usize = 150;
/// Worker threads; `git merge-file` spawns dominate the run time.
const THREADS: usize = 4;

const STYLES: [(&str, ConflictStyle); 3] = [
    ("merge", ConflictStyle::Merge),
    ("diff3", ConflictStyle::Diff3),
    ("zdiff3", ConflictStyle::Zdiff3),
];

// ---------------------------------------------------------------- inputs

/// SplitMix64: tiny, deterministic, no dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

/// One 3-way input.
#[derive(Clone, Debug)]
struct Case {
    base: Vec<String>,
    ours: Vec<String>,
    theirs: Vec<String>,
    /// Whether each version ends with a newline.
    eol: [bool; 3],
}

impl Case {
    fn texts(&self) -> [String; 3] {
        [
            join(&self.base, self.eol[0]),
            join(&self.ours, self.eol[1]),
            join(&self.theirs, self.eol[2]),
        ]
    }
}

fn join(lines: &[String], final_eol: bool) -> String {
    let mut s = lines.join("\n");
    if final_eol && !lines.is_empty() {
        s.push('\n');
    }
    s
}

/// A small alphabet, blank line included, so lines repeat and edits collide.
const ALPHABET: [&str; 6] = ["a", "b", "c", "d", "e", ""];

fn line_from(rng: &mut Rng, alphabet: usize) -> String {
    ALPHABET[rng.below(alphabet)].to_owned()
}

/// Derive a side from `base` with a few deletions, insertions and replacements.
fn mutate(rng: &mut Rng, base: &[String], alphabet: usize) -> Vec<String> {
    let mut v = base.to_vec();
    for _ in 0..rng.below(4) {
        match rng.below(3) {
            0 if !v.is_empty() => {
                let at = rng.below(v.len());
                let n = 1 + rng.below(2.min(v.len() - at));
                v.drain(at..at + n);
            }
            1 if !v.is_empty() => {
                let at = rng.below(v.len());
                v[at] = line_from(rng, alphabet);
            }
            _ => {
                let at = rng.below(v.len() + 1);
                for _ in 0..1 + rng.below(3) {
                    v.insert(at, line_from(rng, alphabet));
                }
            }
        }
    }
    v
}

fn gen_case(rng: &mut Rng) -> Case {
    let alphabet = 2 + rng.below(ALPHABET.len() - 1);
    let base: Vec<String> = (0..rng.below(9))
        .map(|_| line_from(rng, alphabet))
        .collect();
    let ours = mutate(rng, &base, alphabet);
    // Sometimes theirs starts from ours, so both sides share an edit.
    let theirs = if rng.chance(20) {
        mutate(rng, &ours, alphabet)
    } else {
        mutate(rng, &base, alphabet)
    };
    let mut eol = [true; 3];
    if rng.chance(15) {
        eol[rng.below(3)] = false;
    }
    Case {
        base,
        ours,
        theirs,
        eol,
    }
}

fn cases(n: usize, salt: u64) -> Vec<Case> {
    let seed = std::env::var("YONK_DIFF_SEED")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0x5EED_D1FF);
    let mut rng = Rng(seed ^ salt);
    (0..n).map(|_| gen_case(&mut rng)).collect()
}

// ---------------------------------------------------------------- git

/// A temp dir, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-diff-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn write(&self, case: &Case) {
        let [b, o, t] = case.texts();
        for (name, text) in [("base.txt", b), ("ours.txt", o), ("theirs.txt", t)] {
            std::fs::write(self.0.join(name), text).unwrap();
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Blind to the caller's repo and to user and system git config.
fn isolated(mut cmd: Command, dir: &Path) -> Command {
    cmd.current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("YONK_STATS")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join("no-such-gitconfig"))
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir));
    cmd
}

fn git_available() -> bool {
    let ok = Command::new("git")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        eprintln!("note: git is not on PATH; skipping the git differential test");
    }
    ok
}

/// `(major, minor)` of `git --version`, or `None` if it can't be read.
fn git_version() -> Option<(u32, u32)> {
    let out = Command::new("git").arg("--version").output().ok()?;
    parse_git_version(&String::from_utf8_lossy(&out.stdout))
}

/// Parses `git version 2.43.0` (and vendor suffixes like
/// `2.39.3 (Apple Git-146)`) into `(2, 43)`.
fn parse_git_version(text: &str) -> Option<(u32, u32)> {
    let v = text.trim().strip_prefix("git version ")?;
    let mut parts = v.split(|c: char| !c.is_ascii_digit());
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// git 2.54 re-diffs shifted histogram change groups (xdiff
/// `xdl_change_compact`, RelNotes 2.54 `yc/histogram-hunk-shift-fix`), and
/// Yonk's histogram diff follows it, so `git merge` output from older git
/// differs. Whether to compare against this git's `git merge`: yes on
/// 2.54+; on older git no, with a printed note, except under CI
/// (`CI=true`), where skipping would hide a regression, so it panics.
fn git_merge_comparable(version: Option<(u32, u32)>, ci: bool) -> bool {
    if version.is_some_and(|v| v >= (2, 54)) {
        return true;
    }
    let shown = version.map_or_else(|| "unknown".to_string(), |(a, b)| format!("{a}.{b}"));
    assert!(
        !ci,
        "CI must run the `git merge` comparison, but git {shown} < 2.54 \
         (its histogram diff predates the 2.54 re-diff); install git 2.54+"
    );
    eprintln!(
        "note: skipping git comparison: git {shown} < 2.54, whose histogram diff \
         predates the 2.54 re-diff"
    );
    false
}

fn on_ci() -> bool {
    std::env::var("CI").is_ok_and(|v| v.eq_ignore_ascii_case("true"))
}

/// What a merge produced: text, conflict count, exit status.
#[derive(Debug, PartialEq, Eq)]
struct Result3 {
    text: String,
    conflicts: usize,
    exit: i32,
}

/// `git merge-file -p` on the files in `dir`. Its exit status is the number
/// of conflicts (capped at 127).
fn git_merge_file(dir: &Dir, style: &str) -> Result3 {
    let mut cmd = isolated(Command::new("git"), &dir.0);
    cmd.stdin(Stdio::null()).args(["merge-file", "-p"]);
    if style != "merge" {
        cmd.arg(format!("--{style}"));
    }
    let out = cmd
        .args(["-L", "ours", "-L", "base", "-L", "theirs"])
        .args(["ours.txt", "base.txt", "theirs.txt"])
        .output()
        .expect("run git merge-file");
    let exit = out.status.code().expect("git merge-file exited");
    assert!(
        (0..128).contains(&exit),
        "git merge-file failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).expect("utf-8 output");
    Result3 {
        conflicts: count_conflicts(&text),
        text,
        exit,
    }
}

/// A scratch repository in which `git merge-tree` merges cases the way
/// `git merge` would merge one file changed on two branches.
struct Repo(Dir);

impl Repo {
    /// `None`, with a printed note, when this git cannot run
    /// `merge-tree --write-tree --stdin` (git < 2.40).
    fn new(name: &str) -> Option<Self> {
        let repo = Repo(Dir::new(name));
        let init = isolated(Command::new("git"), &repo.0 .0)
            .args(["init", "-q", "."])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let probe = Case {
            base: vec!["a".into()],
            ours: vec!["b".into()],
            theirs: vec!["c".into()],
            eol: [true; 3],
        };
        match init.then(|| repo.merge(&[probe], "merge")) {
            Some(Ok(r)) if r.len() == 1 && r[0].exit == 1 => Some(repo),
            other => {
                let why = match other {
                    Some(Err(e)) => e,
                    _ => "unexpected result".into(),
                };
                eprintln!(
                    "note: this git cannot run `git merge-tree --write-tree --stdin` \
                     (needs git 2.40+): {why}; skipping the `git merge` comparison"
                );
                None
            }
        }
    }

    fn git(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>, String> {
        let mut child = isolated(Command::new("git"), &self.0 .0)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        // Feed stdin from another thread so a full stdout pipe can't deadlock.
        let out = std::thread::scope(|s| {
            s.spawn(move || stdin.write_all(input));
            child.wait_with_output()
        })
        .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
        match out.status.code() {
            Some(0) => Ok(out.stdout),
            code => Err(format!(
                "git {} exited {code:?}: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            )),
        }
    }

    /// Merge each case as `git merge` would: base, ours and theirs are three
    /// commits of `notes.txt`, ours and theirs children of base. Exit status
    /// is git merge's: 0 clean, 1 conflicted.
    fn merge(&self, cases: &[Case], style: &str) -> Result<Vec<Result3>, String> {
        let mut stream = Vec::new();
        for (i, case) in cases.iter().enumerate() {
            for (side, text) in ["b", "o", "t"].into_iter().zip(case.texts()) {
                stream.extend_from_slice(
                    format!(
                        "commit refs/c/{i}{side}\ncommitter y <y@y> 0 +0000\ndata 0\n{}\
                         M 100644 inline notes.txt\ndata {}\n",
                        if side == "b" {
                            String::new()
                        } else {
                            format!("from refs/c/{i}b\n")
                        },
                        text.len()
                    )
                    .as_bytes(),
                );
                stream.extend_from_slice(text.as_bytes());
                stream.extend_from_slice(b"\n\n");
            }
        }
        self.git(&["fast-import", "--quiet", "--force"], &stream)?;

        let input: String = (0..cases.len())
            .map(|i| format!("refs/c/{i}o refs/c/{i}t\n"))
            .collect();
        let style_cfg = format!("merge.conflictStyle={style}");
        let out = self.git(
            &[
                "-c",
                &style_cfg,
                "merge-tree",
                "--write-tree",
                "--stdin",
                "--no-messages",
                "--name-only",
            ],
            input.as_bytes(),
        )?;
        // Per merge: `<1 clean | 0 conflicted> NUL <tree> NUL
        // [<conflicted path> NUL]... NUL`.
        let out = String::from_utf8(out).map_err(|e| e.to_string())?;
        let mut tokens = out.split('\0');
        let mut merges = Vec::with_capacity(cases.len());
        for _ in 0..cases.len() {
            let status = tokens.next().ok_or("merge-tree output ended early")?;
            let tree = tokens.next().ok_or("merge-tree output ended early")?;
            let clean = match status {
                "1" => true,
                "0" => false,
                s => return Err(format!("merge-tree status {s:?}")),
            };
            for path in tokens.by_ref() {
                if path.is_empty() {
                    break;
                }
            }
            merges.push((clean, tree.to_owned()));
        }

        let input: String = merges
            .iter()
            .map(|(_, tree)| format!("{tree}:notes.txt\n"))
            .collect();
        let out = self.git(&["cat-file", "--batch"], input.as_bytes())?;
        let mut rest = &out[..];
        let mut results = Vec::with_capacity(cases.len());
        for (clean, _) in merges {
            // `<oid> blob <size> LF <content> LF`
            let nl = rest
                .iter()
                .position(|&b| b == b'\n')
                .ok_or("cat-file output ended early")?;
            let header = String::from_utf8_lossy(&rest[..nl]).into_owned();
            let size: usize = header
                .split(' ')
                .nth(2)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| format!("cat-file header {header:?}"))?;
            let body = rest
                .get(nl + 1..nl + 1 + size)
                .ok_or("cat-file output ended early")?;
            let text = String::from_utf8(body.to_vec()).map_err(|e| e.to_string())?;
            rest = rest.get(nl + 2 + size..).unwrap_or_default();
            results.push(Result3 {
                conflicts: count_conflicts(&text),
                text: blank_labels(&text),
                exit: i32::from(!clean),
            });
        }
        Ok(results)
    }
}

/// Conflict blocks in `text`, counted by their opening markers.
fn count_conflicts(text: &str) -> usize {
    text.split_inclusive('\n')
        .filter(|l| l.starts_with("<<<<<<<"))
        .count()
}

/// `text` with the labels after `<<<<<<<`, `|||||||` and `>>>>>>>` markers
/// removed (git labels them with commit names, Yonk with its own). Safe here:
/// no input line contains a marker character.
fn blank_labels(text: &str) -> String {
    text.split_inclusive('\n')
        .map(|l| {
            let body = l.trim_end_matches('\n');
            let marker = ["<<<<<<<", "|||||||", ">>>>>>>"]
                .into_iter()
                .find(|m| body == *m || body.starts_with(&format!("{m} ")));
            match marker {
                Some(m) => format!("{m}{}", &l[body.len()..]),
                None => l.to_owned(),
            }
        })
        .collect()
}

/// Yonk's whole-file merge of a `.txt` path (which always falls back to the
/// line merge), with git merge-file's exit-status convention applied to its
/// count.
fn yonk_merge(case: &Case, line: line::MergeOptions) -> Result3 {
    let [b, o, t] = case.texts();
    let opts = MergeOptions {
        line,
        ..MergeOptions::default()
    };
    let report = merge_files_report(Path::new("notes.txt"), &b, &o, &t, &opts)
        .expect("a .txt merge never fails");
    let (text, conflicts) = match report.outcome {
        MergeOutcome::Clean(text) => (text, 0),
        MergeOutcome::Conflict { merged, conflicts } => (merged, conflicts),
    };
    Result3 {
        exit: conflicts.min(127) as i32,
        text,
        conflicts,
    }
}

/// Line options matching `git merge-file` (Myers, zealous-alnum).
fn merge_file_mode(style: ConflictStyle) -> line::MergeOptions {
    line::MergeOptions {
        style,
        ..line::MergeOptions::default()
    }
}

/// Line options matching `git merge` and the `yonk merge` driver
/// (histogram, zealous).
fn git_merge_mode(style: ConflictStyle) -> line::MergeOptions {
    line::MergeOptions {
        style,
        diff_algorithm: DiffAlgorithm::Histogram,
        level: MergeLevel::Zealous,
        ..line::MergeOptions::default()
    }
}

/// Yonk in `git merge` mode, in `git merge`'s terms: labels blanked, exit 0
/// clean or 1 conflicted.
fn yonk_as_git_merge(case: &Case, style: ConflictStyle) -> Result3 {
    let y = yonk_merge(case, git_merge_mode(style));
    Result3 {
        exit: i32::from(y.conflicts > 0),
        text: blank_labels(&y.text),
        conflicts: y.conflicts,
    }
}

// ---------------------------------------------------------------- shrinking

/// Remove lines from `case` while `fails` still holds; returns a local minimum.
fn shrink(mut case: Case, fails: impl Fn(&Case) -> bool) -> Case {
    loop {
        let mut smaller = None;
        'search: for which in 0..3 {
            let len = [&case.base, &case.ours, &case.theirs][which].len();
            for i in 0..len {
                let mut c = case.clone();
                [&mut c.base, &mut c.ours, &mut c.theirs][which].remove(i);
                if fails(&c) {
                    smaller = Some(c);
                    break 'search;
                }
            }
            if !case.eol[which] {
                let mut c = case.clone();
                c.eol[which] = true;
                if fails(&c) {
                    smaller = Some(c);
                    break 'search;
                }
            }
        }
        match smaller {
            Some(c) => case = c,
            None => return case,
        }
    }
}

fn reproducer(case: &Case, what: &str, yonk: &Result3, git: &Result3) -> String {
    let [b, o, t] = case.texts();
    format!(
        "line merge differs from {what}\n\
         base:   {b:?}\nours:   {o:?}\ntheirs: {t:?}\n\
         yonk ({} conflicts, exit {}):\n{}\n\
         git  ({} conflicts, exit {}):\n{}",
        yonk.conflicts, yonk.exit, yonk.text, git.conflicts, git.exit, git.text
    )
}

/// Check `cases` against `git merge-file` in every style on `THREADS`
/// threads; panic with a shrunk reproducer on the first mismatch `differs`
/// reports.
fn check_merge_file(name: &str, cases: &[Case], differs: fn(&Result3, &Result3) -> bool) {
    let chunk = cases.len().div_ceil(THREADS);
    let failures: Vec<String> = std::thread::scope(|s| {
        let handles: Vec<_> = cases
            .chunks(chunk.max(1))
            .enumerate()
            .map(|(n, part)| {
                s.spawn(move || {
                    let dir = Dir::new(&format!("{name}-{n}"));
                    for case in part {
                        dir.write(case);
                        for (style, cs) in STYLES {
                            let git = git_merge_file(&dir, style);
                            let yonk = yonk_merge(case, merge_file_mode(cs));
                            if differs(&yonk, &git) {
                                let small = shrink(case.clone(), |c| {
                                    dir.write(c);
                                    differs(
                                        &yonk_merge(c, merge_file_mode(cs)),
                                        &git_merge_file(&dir, style),
                                    )
                                });
                                dir.write(&small);
                                let git = git_merge_file(&dir, style);
                                let yonk = yonk_merge(&small, merge_file_mode(cs));
                                let what = format!("`git merge-file -p` (style {style})");
                                return Some(reproducer(&small, &what, &yonk, &git));
                            }
                        }
                    }
                    None
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().expect("worker thread"))
            .collect()
    });
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Check `cases` against `git merge` (via `merge-tree`) in every style;
/// panic with a shrunk reproducer on the first mismatch.
fn check_git_merge(repo: &Repo, cases: &[Case], differs: fn(&Result3, &Result3) -> bool) {
    for (style, cs) in STYLES {
        let gits = repo.merge(cases, style).expect("git merge-tree");
        for (case, git) in cases.iter().zip(&gits) {
            if differs(&yonk_as_git_merge(case, cs), git) {
                let git_of = |c: &Case| {
                    let mut r = repo
                        .merge(std::slice::from_ref(c), style)
                        .expect("merge-tree");
                    r.pop().expect("one merge")
                };
                let small = shrink(case.clone(), |c| {
                    differs(&yonk_as_git_merge(c, cs), &git_of(c))
                });
                let what = format!("`git merge` (merge-tree, style {style}, labels blanked)");
                panic!(
                    "{}",
                    reproducer(
                        &small,
                        &what,
                        &yonk_as_git_merge(&small, cs),
                        &git_of(&small)
                    )
                );
            }
        }
    }
}

// ---------------------------------------------------------------- tests

#[test]
fn line_fallback_matches_git_merge_file() {
    if !git_available() {
        return;
    }
    let start = Instant::now();
    let cases = cases(CASES, 1);
    // The inputs must exercise both outcomes, or matching git proves little.
    for (style, cs) in STYLES {
        let conflicted = cases
            .iter()
            .filter(|c| yonk_merge(c, merge_file_mode(cs)).conflicts > 0)
            .count();
        assert!(
            (CASES / 5..CASES * 4 / 5).contains(&conflicted),
            "{style}: {conflicted} of {CASES} cases conflict"
        );
    }
    check_merge_file("bytes", &cases, |y, g| y != g);
    eprintln!(
        "git merge-file: {CASES} cases x {} styles in {:.1?}",
        STYLES.len(),
        start.elapsed()
    );
}

/// The `yonk merge` driver's mode (histogram, zealous) against the content
/// merge `git merge` runs, on the same 2,000 cases per style. Needs git
/// 2.54+ (see [`git_merge_comparable`]).
#[test]
fn line_fallback_matches_git_merge() {
    if !git_available() {
        return;
    }
    if !git_merge_comparable(git_version(), on_ci()) {
        return;
    }
    let Some(repo) = Repo::new("git-merge") else {
        return;
    };
    let start = Instant::now();
    check_git_merge(&repo, &cases(CASES, 1), |y, g| y != g);
    eprintln!(
        "git merge: {CASES} cases x {} styles in {:.1?}",
        STYLES.len(),
        start.elapsed()
    );
}

#[test]
fn line_fallback_conflict_count_matches_git() {
    if !git_available() {
        return;
    }
    let cases = cases(EXIT_CASES, 2);
    // The count Yonk reports maps to git merge-file's exit status, and is
    // the number of conflict blocks actually written.
    check_merge_file("exit", &cases, |y, g| {
        y.exit != g.exit || y.conflicts != g.conflicts || y.conflicts != count_conflicts(&y.text)
    });

    let Some(repo) = Repo::new("exit-merge") else {
        return;
    };
    // In driver mode, clean vs conflicted must be `git merge`'s.
    check_git_merge(&repo, &cases, |y, g| {
        y.exit != g.exit || y.conflicts != g.conflicts
    });

    // The real `yonk merge` driver binary: its exit status (0 clean, 1
    // conflicted) and output must be what `git merge` gives.
    let dir = Dir::new("exit-cli");
    let sample = &cases[..DRIVER_CASES];
    for (style, _) in STYLES {
        let gits = repo.merge(sample, style).expect("git merge-tree");
        for (case, git) in sample.iter().zip(&gits) {
            dir.write(case);
            let st = isolated(Command::new(env!("CARGO_BIN_EXE_yonk")), &dir.0)
                .stdin(Stdio::null())
                .args(["merge", "--conflict-style", style])
                .args(["base.txt", "ours.txt", "theirs.txt", "notes.txt"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("run yonk merge");
            let merged = std::fs::read_to_string(dir.0.join("ours.txt")).unwrap();
            assert_eq!(
                (st.code(), blank_labels(&merged)),
                (Some(git.exit), git.text.clone()),
                "yonk merge --conflict-style {style} differs from git merge:\n{case:?}"
            );
        }
    }
}

#[test]
fn git_version_gate() {
    assert_eq!(parse_git_version("git version 2.43.0\n"), Some((2, 43)));
    assert_eq!(parse_git_version("git version 2.54.0"), Some((2, 54)));
    assert_eq!(
        parse_git_version("git version 2.39.3 (Apple Git-146)"),
        Some((2, 39))
    );
    assert_eq!(
        parse_git_version("git version 2.45.windows.1"),
        Some((2, 45))
    );
    assert_eq!(parse_git_version("nonsense"), None);
    assert!(git_merge_comparable(Some((2, 54)), true));
    assert!(git_merge_comparable(Some((3, 0)), false));
    assert!(!git_merge_comparable(Some((2, 43)), false));
    assert!(!git_merge_comparable(None, false));
    for old in [Some((2, 53)), None] {
        let ci = std::panic::catch_unwind(|| git_merge_comparable(old, true));
        assert!(ci.is_err(), "CI must not skip on git {old:?}");
    }
}

#[test]
fn shrink_finds_a_local_minimum() {
    let case = Case {
        base: vec!["a".into(), "b".into(), "c".into()],
        ours: vec!["x".into(), "b".into()],
        theirs: vec!["c".into()],
        eol: [true, false, true],
    };
    // "Fails" while ours still holds an "x".
    let small = shrink(case, |c| c.ours.iter().any(|l| l == "x"));
    assert_eq!(small.ours, vec!["x".to_owned()]);
    assert!(small.base.is_empty() && small.theirs.is_empty());
    assert_eq!(small.eol, [true; 3]);
}

#[test]
fn blank_labels_only_touches_labelled_markers() {
    let text = "a\n<<<<<<< refs/c/0o\nb\n||||||| 2583965\n\n=======\nc\n>>>>>>> refs/c/0t\n";
    assert_eq!(
        blank_labels(text),
        "a\n<<<<<<<\nb\n|||||||\n\n=======\nc\n>>>>>>>\n"
    );
    assert_eq!(blank_labels(">>>>>>> x"), ">>>>>>>");
}
