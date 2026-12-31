//! Random edits that are far apart must merge exactly as git merges them.
//!
//! Every file under `tests/fixtures/` in a language Yonk splits, and every
//! Markdown, YAML, TOML and JSON one, is used as a base. Each side makes one
//! or two edits (change a word, copy a line, delete a line, change a
//! comment), all more than [`APART`] lines from each other. A case is kept
//! when `git merge-file` merges it cleanly; Yonk's result must then be the
//! same text. A conflict instead is allowed only for a shape in [`REFUSED`].
//! A clean result with other text is never allowed, except the two tidy-ups
//! in [`tidied`]: save it as a fixture and report it.
//!
//! The seed of a case comes from its file's path and its number, so a new
//! fixture changes no other file's cases. `YONK_FAR_APART=50` runs 50 times
//! the cases.

#[path = "support/fixture_edits.rs"]
mod fixture_edits;
#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use fixture_edits::{edit, hash, is_comment, is_data, sources, Edit, Rng};
use yonk_core::merge::merge_files_report;
use yonk_core::{Language, MergeOptions, MergeOutcome};

/// Edits are more than this many lines apart.
const APART: usize = 5;

/// Cases tried per code file, per Python file (where indentation carries the
/// structure), and per Markdown, YAML, TOML or JSON file (there are far fewer
/// of those).
const CODE_CASES: u64 = 1;
const PYTHON_CASES: u64 = 2;
const DATA_CASES: u64 = 24;

/// A shape of difference Yonk is right to make: a conflict where git merges
/// cleanly. An entry that no case hits fails the test, so delete it when the
/// merge learns that shape.
struct Refused {
    shape: &'static str,
    why: &'static str,
    matches: fn(&Case) -> bool,
}

const REFUSED: &[Refused] = &[
    Refused {
        shape: "a deleted line in a Go file's opening comment, with the other side editing it too",
        why: "a merged comment passes only when both sides reworded lines in place: \
              anything else may have lost a paragraph",
        matches: |c| {
            c.ext() == "go"
                && c.edits.iter().any(|e| e.kind == "delete")
                && c.edits.iter().all(|e| c.in_opening_comment(e.line))
        },
    },
    Refused {
        shape: "a deleted `*/`",
        why: "the comment now runs on over code that the other side changed",
        matches: |c| {
            c.edits
                .iter()
                .any(|e| e.kind == "delete" && c.line(e.line).trim() == "*/")
        },
    },
    Refused {
        shape: "a renamed or removed YAML or JSON key above a line the other side changed",
        why: "the other side's change would land under another key, or under none",
        matches: |c| matches!(c.ext(), "yaml" | "json") && c.under_a_changed_line(),
    },
    Refused {
        shape: "a removed Python class line above a method the other side changed",
        why: "the other side's change would land outside its class",
        matches: |c| c.ext() == "py" && c.under_a_changed_line(),
    },
    Refused {
        shape: "both sides changed one `[[package]]` block, or the preamble, of a lockfile",
        why:
            "a lockfile merges block by block, and a repeated or removed line in one is no lockfile",
        matches: |c| {
            c.ext() == "lock" && {
                let blocks: Vec<usize> = c.edits.iter().map(|e| c.block(e.line)).collect();
                blocks.iter().collect::<BTreeSet<_>>().len() < blocks.len()
            }
        },
    },
    Refused {
        shape: "a renamed or removed line that names a lockfile's block",
        why: "the block is another package, or two blocks ran together",
        matches: |c| {
            c.ext() == "lock"
                && c.edits.iter().any(|e| {
                    let line = c.line(e.line);
                    ["[[package]]", "name =", "version =", "source ="]
                        .iter()
                        .any(|key| line.starts_with(key))
                })
        },
    },
];

struct Case {
    /// The fixture file, relative to `tests/fixtures/`.
    file: String,
    /// The path the merge sees: the fixture's `path` file, else its name.
    path: String,
    seed: u64,
    base: String,
    edits: Vec<Edit>,
}

impl Case {
    fn side(&self, ours: bool) -> String {
        let mut lines: Vec<&str> = self.base.split_inclusive('\n').collect();
        for e in self.edits.iter().filter(|e| e.ours == ours) {
            lines[e.line] = &e.new;
        }
        lines.concat()
    }

    fn ext(&self) -> &str {
        Path::new(&self.path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
    }

    fn line(&self, at: usize) -> &str {
        self.base.split_inclusive('\n').nth(at).unwrap_or("")
    }

    /// Whether line `at` is in the comment (and blank) lines the file starts with.
    fn in_opening_comment(&self, at: usize) -> bool {
        self.base
            .lines()
            .take(at + 1)
            .all(|l| l.trim().is_empty() || is_comment(l))
    }

    /// Whether one side renamed or removed a line that the other side's edit
    /// is indented under.
    fn under_a_changed_line(&self) -> bool {
        let lines: Vec<&str> = self.base.lines().collect();
        let indent = |l: &str| l.len() - l.trim_start().len();
        let under = |parent: usize, child: usize| {
            parent < child
                && lines[parent + 1..=child]
                    .iter()
                    .all(|l| l.trim().is_empty() || indent(l) > indent(lines[parent]))
        };
        self.edits.iter().any(|p| {
            matches!(p.kind, "word" | "delete")
                && self
                    .edits
                    .iter()
                    .any(|c| c.ours != p.ours && under(p.line, c.line))
        })
    }

    /// The number of the lockfile block that holds line `at`; 0 is the preamble.
    fn block(&self, at: usize) -> usize {
        self.base
            .lines()
            .take(at + 1)
            .filter(|l| *l == "[[package]]")
            .count()
    }

    fn with(&self, edits: Vec<Edit>) -> Case {
        Case {
            file: self.file.clone(),
            path: self.path.clone(),
            seed: self.seed,
            base: self.base.clone(),
            edits,
        }
    }

    fn describe(&self) -> String {
        let lines: Vec<&str> = self.base.split_inclusive('\n').collect();
        let mut out = format!("{} (as {}), seed {:#x}", self.file, self.path, self.seed);
        for e in &self.edits {
            out += &format!(
                "\n    {} {} at line {}: {:?} -> {:?}",
                if e.ours { "ours:  " } else { "theirs:" },
                e.kind,
                e.line + 1,
                lines[e.line],
                e.new
            );
        }
        out
    }
}

/// The edits of one case: two per side, or one per side in a file too short
/// for four that far apart.
fn edits(rng: &mut Rng, lines: &[&str]) -> Option<Vec<Edit>> {
    let count = match lines.len() {
        n if n > 3 * (APART + 1) => 4,
        n if n > APART + 1 => 2,
        _ => return None,
    };
    let comments: Vec<usize> = (0..lines.len()).filter(|&i| is_comment(lines[i])).collect();
    let mut out: Vec<Edit> = Vec::new();
    for _ in 0..200 {
        if out.len() == count {
            return Some(out);
        }
        let kind = rng.below(4);
        let line = if kind == 3 && !comments.is_empty() {
            comments[rng.below(comments.len())]
        } else {
            rng.below(lines.len())
        };
        if out.iter().any(|e| e.line.abs_diff(line) <= APART) {
            continue;
        }
        let ours = out.len() % 2 == 0;
        out.extend(edit(rng, ours, lines, line, kind));
    }
    None
}

/// The base, ours and theirs of `case` as `git merge-file` merges them, or
/// `None` when it conflicts.
fn git_merge(dir: &Path, base: &str, ours: &str, theirs: &str) -> Option<String> {
    for (name, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let out = Command::new("git")
        .args(["merge-file", "-p", "--quiet", "ours", "base", "theirs"])
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("git runs");
    match out.status.code() {
        Some(0) => Some(String::from_utf8(out.stdout).expect("UTF-8")),
        Some(1..=127) => None,
        _ => panic!(
            "git merge-file: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
    }
}

/// How Yonk differs from git on `case`.
#[derive(PartialEq)]
enum Verdict {
    /// Git conflicts: not a case.
    Skip,
    Same,
    Conflict,
    /// Other text than git's, one of the two ways [`tidied`] allows.
    Tidied,
    OtherText,
}

/// The only clean results that may differ from git's text:
/// - in code, Yonk's is git's with some blank lines gone, as when it drops
///   the blank lines around a deleted function;
/// - in JSON that git merges into invalid JSON, Yonk's is git's without a
///   comma left before a `}` or `]` (or more than one).
fn tidied(path: &str, git: &str, yonk: &str) -> bool {
    if Language::from_path(Path::new(path)).is_some() {
        let mut rest = yonk.split_inclusive('\n').peekable();
        let only_blanks_gone = git
            .split_inclusive('\n')
            .all(|line| rest.next_if_eq(&line).is_some() || line.trim().is_empty());
        return only_blanks_gone && rest.next().is_none();
    }
    if !path.ends_with(".json") || serde_json::from_str::<serde_json::Value>(git).is_ok() {
        return false;
    }
    let mut rest = yonk;
    let mut at = 0;
    for (i, _) in git.match_indices(',') {
        let after = git[i + 1..].trim_start();
        if !after.starts_with(['}', ']']) {
            continue;
        }
        match rest.strip_prefix(&git[at..i]) {
            Some(r) if !r.starts_with(',') => (rest, at) = (r, i + 1),
            _ => continue,
        }
    }
    at > 0 && rest == &git[at..]
}

fn judge(case: &Case, dir: &Path) -> Verdict {
    let (ours, theirs) = (case.side(true), case.side(false));
    let Some(git) = git_merge(dir, &case.base, &ours, &theirs) else {
        return Verdict::Skip;
    };
    let report = merge_files_report(
        Path::new(&case.path),
        &case.base,
        &ours,
        &theirs,
        &MergeOptions::default(),
    )
    .expect("a merge never fails");
    match report.outcome {
        MergeOutcome::Clean(text) if text == git => Verdict::Same,
        MergeOutcome::Clean(text) if tidied(&case.path, &git, &text) => Verdict::Tidied,
        MergeOutcome::Clean(_) => Verdict::OtherText,
        MergeOutcome::Conflict { .. } => Verdict::Conflict,
    }
}

/// `case` cut to the first pair of one edit per side that still differs the
/// same way, or `case` itself when no pair does.
fn smallest(case: Case, verdict: &Verdict, dir: &Path) -> Case {
    for a in case.edits.iter().filter(|e| e.ours) {
        for b in case.edits.iter().filter(|e| !e.ours) {
            let pair = case.with(vec![a.clone(), b.clone()]);
            if judge(&pair, dir) == *verdict {
                return pair;
            }
        }
    }
    case
}

#[test]
fn far_apart_edits_merge_as_git_merges_them() {
    let times: u64 = std::env::var("YONK_FAR_APART")
        .ok()
        .map(|v| v.parse().expect("YONK_FAR_APART is a number"))
        .unwrap_or(1);
    let sources = sources();
    let tmp = std::env::temp_dir().join(format!("yonk-far-apart-{}", std::process::id()));
    let next = AtomicUsize::new(0);
    let kept = AtomicUsize::new(0);
    let tidy = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let mut found: Vec<(Case, Verdict)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|t| {
                let dir = tmp.join(t.to_string());
                std::fs::create_dir_all(&dir).unwrap();
                let (sources, next, kept, tidy) = (&sources, &next, &kept, &tidy);
                scope.spawn(move || {
                    let mut found = Vec::new();
                    while let Some(source) = sources.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let lines: Vec<&str> = source.text.split_inclusive('\n').collect();
                        let per = if is_data(&source.path) {
                            DATA_CASES
                        } else if source.path.ends_with(".py") {
                            PYTHON_CASES
                        } else {
                            CODE_CASES
                        };
                        for k in 0..per * times {
                            let seed = hash(&source.file) ^ k.wrapping_mul(0xD6E8_FEB8_6659_FD93);
                            let Some(edits) = edits(&mut Rng(seed), &lines) else {
                                continue;
                            };
                            let case = Case {
                                file: source.file.clone(),
                                path: source.path.clone(),
                                seed,
                                base: source.text.clone(),
                                edits,
                            };
                            let verdict = judge(&case, &dir);
                            if verdict == Verdict::Skip {
                                continue;
                            }
                            kept.fetch_add(1, Ordering::Relaxed);
                            if verdict == Verdict::Tidied {
                                tidy.fetch_add(1, Ordering::Relaxed);
                            } else if verdict != Verdict::Same {
                                found.push((smallest(case, &verdict, &dir), verdict));
                            }
                        }
                    }
                    found
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().expect("worker"))
            .collect()
    });
    std::fs::remove_dir_all(&tmp).ok();
    found.sort_by(|a, b| (&a.0.file, a.0.seed).cmp(&(&b.0.file, b.0.seed)));

    let kept = kept.into_inner();
    let mut hits: BTreeMap<&str, usize> = BTreeMap::new();
    let mut unlisted = Vec::new();
    for (case, verdict) in &found {
        let entry = REFUSED.iter().find(|r| (r.matches)(case));
        match entry {
            Some(r) if *verdict == Verdict::Conflict => *hits.entry(r.shape).or_default() += 1,
            _ => {
                let what = if *verdict == Verdict::OtherText {
                    "P0, CLEAN WITH OTHER TEXT THAN GIT"
                } else {
                    "conflict where git is clean"
                };
                unlisted.push(format!("{what}: {}", case.describe()));
            }
        }
    }
    println!(
        "{} files, {kept} cases git merges cleanly, {} tidied, {} differ; listed: {hits:?}",
        sources.len(),
        tidy.into_inner(),
        found.len()
    );
    assert!(
        unlisted.is_empty(),
        "{} of {kept} cases differ from git:\n{}",
        unlisted.len(),
        unlisted[..unlisted.len().min(25)].join("\n")
    );
    let stale: Vec<String> = REFUSED
        .iter()
        .filter(|r| !hits.contains_key(r.shape))
        .map(|r| format!("{} ({})", r.shape, r.why))
        .collect();
    assert!(stale.is_empty(), "no case hits these any more: {stale:#?}");
    // A change to the fixtures or the edits must not leave the test empty.
    assert!(kept as u64 >= 1000 * times, "only {kept} cases");
}

#[test]
fn only_the_two_tidy_ups_may_differ_from_git() {
    let cases = [
        ("a.py", "a\n\n\nb\n", "a\nb\n", true),
        ("a.py", "a\nb\n", "a\n\nb\n", false),
        ("a.py", "a\n\nb\n", "a\n", false),
        ("a.py", "a\n\nb\n", "b\na\n", false),
        ("a.yaml", "a: |\n\n  b\n", "a: |\n  b\n", false),
        ("a.json", "{\"a\": 1,}", "{\"a\": 1}", true),
        ("a.json", "[1, 2]", "[12]", false),
        ("a.json", "[[1,], [2,]]", "[[1], [2]]", true),
        ("a.json", "[[1,], [2,]]", "[[1,], [2]]", true),
        ("a.json", "[1 2]", "[1 2]", false),
        ("a.json", "{\"a\": 1,}", "{\"a\": 2}", false),
    ];
    for (path, git, yonk, want) in cases {
        assert_eq!(tidied(path, git, yonk), want, "{path}: {git:?} {yonk:?}");
    }
}
