//! Laws that every merge must keep, checked on random edits of real files.
//!
//! `far_apart_edits.rs` compares Yonk with git where git is clean. Where git
//! conflicts there is nothing to compare with, so this test needs no expected
//! answer. The base is every file that test edits; the edits may touch each
//! other, so git conflicts often. The laws:
//!
//! 1. `merge(B, X, B) = X` and `merge(B, B, X) = X`, byte for byte.
//! 2. `merge(B, X, X) = X`.
//! 3. Swapping ours and theirs keeps clean against conflict. Two clean
//!    results hold the same lines the same number of times.
//! 4. A clean result loses nothing: a line that one side added and that
//!    stands nowhere else is in it, and a line that one side deleted, that
//!    stood once in base and that the other side kept, is not.
//! 5. A clean result parses if all three versions parse (code and JSON; there
//!    is no YAML or TOML parser here to ask).
//!
//! A law broken by a clean result is a wrong merge. The broken laws that have
//! a ticket are in [`KNOWN`]; anything else fails the test. The seed of a case
//! comes from its file's path and its number. `YONK_MERGE_LAWS=50` runs 50
//! times the cases.

#[path = "support/fixture_edits.rs"]
mod fixture_edits;
#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use fixture_edits::{edit, hash, is_data, sources, Rng};
use yonk_core::parse::parse_entities;
use yonk_core::{merge_files, Language, MergeOptions, MergeOutcome};

/// Cases per code file and per Markdown, YAML, TOML or JSON file.
const CODE_CASES: u64 = 1;
const DATA_CASES: u64 = 6;

/// A law that a case breaks.
struct Failure {
    law: u8,
    what: String,
    /// Law 4: the deleted base line that came back.
    back: Option<usize>,
    /// Law 4 or 5: every result that breaks it is `git merge-file`'s own.
    as_git: bool,
}

/// A broken law that has a ticket. An entry that neither its own example nor
/// a random case hits any more fails the test: delete it, the bug is fixed.
struct Known {
    ticket: &'static str,
    law: u8,
    matches: fn(&Case, &Failure) -> bool,
    example: Example,
}

/// The smallest merge that shows a ticket's bug: each change is a side (ours
/// is `true`), the base line it starts at (from 0), how many lines it takes
/// out and what it puts there.
struct Example {
    path: &'static str,
    base: &'static str,
    changes: &'static [(bool, usize, usize, &'static str)],
}

impl Example {
    fn case(&self, ticket: &str) -> Case {
        Case {
            file: format!("the example of {ticket}"),
            path: self.path.to_owned(),
            seed: 0,
            base: self.base.to_owned(),
            changes: self
                .changes
                .iter()
                .map(|&(ours, at, remove, insert)| Change {
                    ours,
                    kind: "example",
                    ops: vec![Op {
                        at,
                        remove,
                        insert: insert.to_owned(),
                    }],
                })
                .collect(),
        }
    }
}

const KNOWN: &[Known] = &[
    Known {
        ticket: "bug-yonk-merge-python-one-side-deletes",
        law: 4,
        matches: |c, f| {
            c.ext() == "py" && f.back.is_some() && touching(c).is_none() && loses_a_header_line(c)
        },
        example: Example {
            path: "client.py",
            base: "class Client:\n    def __init__(self, session):\n        self.session = session\n\n    async def get(self, path):\n        return await self.session.get(path)\n\n    async def post(self, path):\n        return await self.session.post(path)\n",
            changes: &[(true, 4, 2, ""), (false, 0, 1, "")],
        },
    },
    Known {
        ticket: "bug-yonk-merge-python-both-sides-add-a",
        law: 4,
        matches: |c, f| c.ext() == "py" && f.back.is_some_and(|at| added_beside(c, at, 4)),
        example: Example {
            path: "counter.py",
            base: "def make_counter(start):\n    count = start\n\n    def step():\n        nonlocal count\n        count -= 1\n        return count\n\n    return step\n",
            changes: &[
                (false, 5, 2, ""),
                (true, 2, 0, "def added_ours():\n    return 1\n\n"),
                (false, 2, 0, "def added_theirs():\n    return 2\n\n"),
            ],
        },
    },
    Known {
        ticket: "bug-yonk-merge-toml-and-lockfiles-clean",
        law: 4,
        matches: |c, _| is_keyed(c) && touching(c).is_some(),
        example: Example {
            path: "Cargo.toml",
            base: "[package]\nname = \"paths\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            changes: &[(true, 0, 4, ""), (false, 0, 1, "")],
        },
    },
    Known {
        ticket: "bug-yonk-merge-one-side-deletes-a-block",
        law: 4,
        matches: |c, _| !is_keyed(c) && touching(c) == Some(true),
        example: Example {
            path: "utils.js",
            base: "\n\ndescribe('utils.flatten(arr)', function(){\n})\n\n",
            changes: &[
                (true, 2, 1, "describe('utilsOurs.flatten(arr)', function(){\n"),
                (false, 2, 2, ""),
            ],
        },
    },
    Known {
        ticket: "bug-yonk-merge-both-sides-delete",
        law: 4,
        matches: |c, _| !is_keyed(c) && touching(c) == Some(false),
        example: Example {
            path: "ops.py",
            base: "import math\n\n\ndef add(a, b):\n    return a + b\n\n\ndef negate(a):\n    return -a\n",
            changes: &[(true, 6, 3, ""), (false, 7, 1, "")],
        },
    },
    Known {
        ticket: "bug-yonk-merge-a-member-moved-to-another",
        law: 3,
        matches: |c, _| matches!(c.ext(), "java" | "cs") && moves(c),
        example: Example {
            path: "A.java",
            base: "class A {\n    int f() {\n        return 1;\n    }\n\n    int g() {\n        return 2;\n    }\n}\n\nclass B {\n    int h() {\n        return 3;\n    }\n}\n",
            changes: &[
                (true, 1, 4, ""),
                (true, 11, 0, "    int f() {\n        return 1;\n    }\n\n"),
                (false, 2, 1, "        return 10;\n"),
            ],
        },
    },
    Known {
        ticket: "bug-yonk-merge-toml-and-lockfiles-clean",
        law: 3,
        matches: |c, _| is_keyed(c),
        example: Example {
            path: "Cargo.toml",
            base: "[package]\nname = \"paths\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            changes: &[(false, 0, 1, ""), (true, 0, 1, "[packageOurs]\n")],
        },
    },
    Known {
        ticket: "bug-yonk-merge-code-merges-clean-one-way",
        law: 3,
        matches: |c, _| !is_keyed(c),
        example: Example {
            path: "block.py",
            base: "class Block:\n    end: int  # comment\n\n\ndef f():\n    return 2\n",
            changes: &[
                (true, 0, 0, "def added():\n    return 1\n\n"),
                (false, 0, 1, ""),
            ],
        },
    },
    Known {
        ticket: "bug-yonk-merge-after-its-own-merge",
        law: 5,
        matches: |_, f| f.as_git,
        example: Example {
            path: "release.go",
            base: "package release\n\nconst (\n\tMajor = 1\n\tMinor = 0\n\tPatch = 0\n)\n",
            changes: &[
                (true, 6, 1, ""),
                (true, 2, 1, ""),
                (false, 6, 1, ""),
                (false, 4, 0, ")\n"),
            ],
        },
    },
];

/// Whether the file is configuration or a lockfile, merged key by key.
fn is_keyed(case: &Case) -> bool {
    matches!(case.ext(), "toml" | "lock" | "yaml" | "yml" | "json")
}

/// The ops of one side.
fn ops(case: &Case, ours: bool) -> impl Iterator<Item = &Op> {
    case.changes
        .iter()
        .filter(move |c| c.ours == ours)
        .flat_map(|c| &c.ops)
}

/// Whether a change takes a `class` or `def` line out of the base.
fn loses_a_header_line(case: &Case) -> bool {
    let lines: Vec<&str> = case.base.lines().collect();
    [true, false].iter().any(|&ours| {
        ops(case, ours).filter(|o| o.insert.is_empty()).any(|o| {
            lines[o.at..o.at + o.remove].iter().any(|l| {
                let l = l.trim_start();
                l.starts_with("class ") || l.starts_with("def ")
            })
        })
    })
}

/// Whether one side takes lines out in one place and puts them in another.
fn moves(case: &Case) -> bool {
    let lines: Vec<&str> = case.base.split_inclusive('\n').collect();
    [true, false].iter().any(|&ours| {
        ops(case, ours).filter(|o| o.insert.is_empty()).any(|out| {
            let taken = lines[out.at..out.at + out.remove].concat();
            ops(case, ours).any(|put| put.remove == 0 && put.insert == taken)
        })
    })
}

/// Whether the deleted base line `at` came back next to lines the other side
/// added, at most `within` lines away.
fn added_beside(case: &Case, at: usize, within: usize) -> bool {
    [true, false].iter().any(|&ours| {
        ops(case, ours).any(|o| o.remove > 0 && (o.at..o.at + o.remove).contains(&at))
            && ops(case, !ours).any(|o| o.remove == 0 && o.at.abs_diff(at) <= within)
    })
}

/// Whether both sides take lines out of the base within two lines of each
/// other, and whether either puts something else there.
fn touching(case: &Case) -> Option<bool> {
    let mut edited = None;
    for a in ops(case, true).filter(|o| o.remove > 0) {
        for b in ops(case, false).filter(|o| o.remove > 0) {
            if a.at <= b.at + b.remove + 1 && b.at <= a.at + a.remove + 1 {
                *edited.get_or_insert(false) |= !(a.insert.is_empty() && b.insert.is_empty());
            }
        }
    }
    edited
}

/// Lines `at..at + remove` of the base replaced by `insert`.
#[derive(Clone)]
struct Op {
    at: usize,
    remove: usize,
    insert: String,
}

impl Op {
    fn clashes(&self, other: &Op) -> bool {
        let (a, b) = if self.at <= other.at {
            (self, other)
        } else {
            (other, self)
        };
        b.at < a.at + a.remove || a.at == b.at
    }
}

/// One change by one side: one op, or two for a moved block.
#[derive(Clone)]
struct Change {
    ours: bool,
    kind: &'static str,
    ops: Vec<Op>,
}

#[derive(Clone)]
struct Case {
    /// The fixture file, relative to `tests/fixtures/`.
    file: String,
    /// The path the merge sees.
    path: String,
    seed: u64,
    base: String,
    changes: Vec<Change>,
}

impl Case {
    fn side(&self, ours: bool) -> String {
        let lines: Vec<&str> = self.base.split_inclusive('\n').collect();
        let mut ops: Vec<&Op> = self
            .changes
            .iter()
            .filter(|c| c.ours == ours)
            .flat_map(|c| &c.ops)
            .collect();
        ops.sort_by_key(|o| o.at);
        let mut out = String::new();
        let mut next = 0;
        for op in ops {
            out.extend(lines[next..op.at].iter().copied());
            out += &op.insert;
            next = op.at + op.remove;
        }
        out.extend(lines[next..].iter().copied());
        out
    }

    fn ext(&self) -> &str {
        Path::new(&self.path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
    }

    fn describe(&self) -> String {
        let lines: Vec<&str> = self.base.split_inclusive('\n').collect();
        let mut out = format!("{} (as {}), seed {:#x}", self.file, self.path, self.seed);
        for c in &self.changes {
            out += &format!(
                "\n    {} {}",
                if c.ours { "ours:  " } else { "theirs:" },
                c.kind
            );
            for op in &c.ops {
                out += &format!(
                    "\n        line {}: {:?} -> {:?}",
                    op.at + 1,
                    lines[op.at..op.at + op.remove].concat(),
                    op.insert
                );
            }
        }
        out
    }
}

/// A new definition or entry that no other line of any version spells.
fn addition(ext: &str, ours: bool, n: usize) -> Option<String> {
    let who = if ours { "Ours" } else { "Theirs" };
    Some(match ext {
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => {
            format!("function added{who}{n}() {{\n  return \"{who}{n}\";\n}}\n")
        }
        "py" => format!("def added{who}{n}():\n    return \"{who}{n}\"\n\n"),
        "go" => format!("func added{who}{n}() string {{\n\treturn \"{who}{n}\"\n}}\n"),
        "rs" => format!("fn added{who}{n}() -> &'static str {{\n    \"{who}{n}\"\n}}\n"),
        "java" | "cs" => format!("String added{who}{n}() {{\n    return \"{who}{n}\";\n}}\n"),
        "md" | "markdown" | "mdx" => format!("Added{who}{n} paragraph.\n\n"),
        "yaml" | "yml" => format!("added{who}{n}: {n}\n"),
        "toml" => format!("added{who}{n} = {n}\n"),
        "json" => format!("\"added{who}{n}\": {n},\n"),
        _ => return None,
    })
}

/// `text` with each of its lines indented as `like` is.
fn indented(text: &str, like: &str) -> String {
    let indent = &like[..like.len() - like.trim_start_matches([' ', '\t']).len()];
    text.split_inclusive('\n')
        .map(|l| {
            if l == "\n" {
                l.to_owned()
            } else {
                format!("{indent}{l}")
            }
        })
        .collect()
}

/// The length of the block at `at`: up to the next blank line, six at most.
fn block(lines: &[&str], at: usize) -> usize {
    1 + lines[at + 1..]
        .iter()
        .take(5)
        .take_while(|l| !l.trim().is_empty())
        .count()
}

fn change(rng: &mut Rng, case: &Case, lines: &[&str], ours: bool, line: usize) -> Option<Change> {
    let one = |at, remove, insert| Op { at, remove, insert };
    let (kind, ops) = match rng.below(8) {
        k @ 0..=3 => {
            let e = edit(rng, ours, lines, line, k)?;
            (e.kind, vec![one(line, 1, e.new)])
        }
        4 | 5 => {
            let new = addition(case.ext(), ours, line)?;
            ("add", vec![one(line, 0, indented(&new, lines[line]))])
        }
        6 => (
            "delete block",
            vec![one(line, block(lines, line), String::new())],
        ),
        _ => {
            let len = block(lines, line);
            let to = rng.below(lines.len());
            // Past the block's end, or before its start.
            if (line..=line + len).contains(&to) {
                return None;
            }
            let moved = lines[line..line + len].concat();
            if !moved.ends_with('\n') {
                return None;
            }
            (
                "move",
                vec![one(line, len, String::new()), one(to, 0, moved)],
            )
        }
    };
    Some(Change { ours, kind, ops })
}

/// Two to four changes, the sides in turn, most of them close together.
fn changes(rng: &mut Rng, case: &Case) -> Option<Vec<Change>> {
    let lines: Vec<&str> = case.base.split_inclusive('\n').collect();
    if lines.len() < 4 {
        return None;
    }
    let count = 2 + rng.below(3);
    let anchor = rng.below(lines.len());
    let mut out: Vec<Change> = Vec::new();
    for _ in 0..100 {
        if out.len() == count {
            break;
        }
        let line = if rng.below(3) < 2 {
            (anchor + rng.below(9))
                .saturating_sub(4)
                .min(lines.len() - 1)
        } else {
            rng.below(lines.len())
        };
        let ours = out.len() % 2 == 0;
        let Some(new) = change(rng, case, &lines, ours, line) else {
            continue;
        };
        let taken = out
            .iter()
            .filter(|c| c.ours == ours)
            .flat_map(|c| &c.ops)
            .any(|a| new.ops.iter().any(|b| a.clashes(b)));
        if !taken {
            out.push(new);
        }
    }
    (out.len() >= 2).then_some(out)
}

/// The text when the merge is clean.
fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> Option<String> {
    let merged = merge_files(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("a merge never fails");
    match merged {
        MergeOutcome::Clean(text) => Some(text),
        MergeOutcome::Conflict { .. } => None,
    }
}

/// A line as the laws compare it. A JSON line's comma says only what follows
/// it, so it is left out.
fn key<'a>(path: &str, line: &'a str) -> &'a str {
    if path.ends_with(".json") {
        line.trim_end().trim_end_matches(',')
    } else {
        line
    }
}

/// How often each line stands in `text`.
fn counts<'a>(path: &str, text: &'a str) -> BTreeMap<&'a str, usize> {
    let mut out = BTreeMap::new();
    for line in text.lines().map(|l| key(path, l)) {
        if !line.trim().is_empty() {
            *out.entry(line).or_default() += 1;
        }
    }
    out
}

/// What `result` lost or brought back (law 4), with the base line that came
/// back. "The other side kept" a base line when none of its changes removes
/// it, a move included.
fn lost(case: &Case, ours: &str, theirs: &str, result: &str) -> Option<(String, Option<usize>)> {
    let path = case.path.as_str();
    let base_lines: Vec<&str> = case.base.lines().collect();
    let base = counts(path, &case.base);
    let held = counts(path, result);
    let sides = [counts(path, ours), counts(path, theirs)];
    let removed = [true, false].map(|ours| {
        case.changes
            .iter()
            .filter(|c| c.ours == ours)
            .flat_map(|c| &c.ops)
            .flat_map(|o| o.at..o.at + o.remove)
            .collect::<BTreeSet<usize>>()
    });
    // Both sides changed parts of one line, and the result has one with both.
    let joined = result.lines().any(|l| {
        let l = l.to_ascii_lowercase();
        l.contains("ours") && l.contains("theirs")
    }) && removed[0].intersection(&removed[1]).next().is_some();
    for (s, o) in [(0, 1), (1, 0)] {
        for (line, &n) in &sides[s] {
            let new = n == 1 && !base.contains_key(line) && !sides[o].contains_key(line);
            if new && !held.contains_key(line) && !joined {
                return Some((format!("lost the added line {line:?}"), None));
            }
        }
        for &at in removed[s].difference(&removed[o]) {
            let line = key(path, base_lines[at]);
            let gone = !sides[s].contains_key(line);
            let once = base.get(line) == Some(&1) && sides[o].get(line) == Some(&1);
            if gone && once && held.contains_key(line) {
                return Some((format!("brought back the deleted line {line:?}"), Some(at)));
            }
        }
    }
    None
}

/// Whether `text` parses, or `None` when there is nothing to ask.
fn parses(path: &str, text: &str) -> Option<bool> {
    if let Some(language) = Language::from_path(Path::new(path)) {
        return Some(parse_entities(language, text).is_ok());
    }
    path.ends_with(".json")
        .then(|| serde_json::from_str::<serde_json::Value>(text).is_ok())
}

/// Whether `git merge-file` merges `ours` and `theirs` into exactly `result`.
fn as_git(dir: &Path, base: &str, ours: &str, theirs: &str, result: &str) -> bool {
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
    out.status.success() && out.stdout == result.as_bytes()
}

/// The laws `case` breaks, one failure for each.
fn broken(case: &Case, dir: &Path) -> Vec<Failure> {
    let (path, base) = (case.path.as_str(), case.base.as_str());
    let (ours, theirs) = (case.side(true), case.side(false));
    let mut out: Vec<Failure> = Vec::new();
    let mut fail = |law, what, back, as_git| match out.iter_mut().find(|f| f.law == law) {
        Some(f) => f.as_git &= as_git,
        None => out.push(Failure {
            law,
            what,
            back,
            as_git,
        }),
    };
    for side in [&ours, &theirs] {
        for (a, b) in [(side.as_str(), base), (base, side.as_str())] {
            if merge(path, base, a, b).as_ref() != Some(side) {
                fail(1, "one side unchanged".to_owned(), None, false);
            }
        }
        if merge(path, base, side, side).as_ref() != Some(side) {
            fail(2, "both sides equal".to_owned(), None, false);
        }
    }
    let one = merge(path, base, &ours, &theirs);
    let two = merge(path, base, &theirs, &ours);
    let swapped = match (&one, &two) {
        (Some(a), Some(b)) if counts(path, a) != counts(path, b) => {
            Some(format!("other lines when swapped: {a:?} and {b:?}"))
        }
        (Some(_), None) => Some("clean, but a conflict when swapped".to_owned()),
        (None, Some(_)) => Some("a conflict, but clean when swapped".to_owned()),
        _ => None,
    };
    if let Some(what) = swapped {
        fail(3, what, None, false);
    }
    let inputs_parse = [base, &ours, &theirs]
        .iter()
        .all(|v| parses(path, v) == Some(true));
    for (result, a, b) in [(&one, &ours, &theirs), (&two, &theirs, &ours)] {
        let Some(result) = result else { continue };
        let lost = lost(case, &ours, &theirs, result);
        let unparsed = inputs_parse && parses(path, result) == Some(false);
        if lost.is_none() && !unparsed {
            continue;
        }
        let git = as_git(dir, base, a, b, result);
        if let Some((what, back)) = lost {
            fail(4, format!("{what} in {result:?}"), back, git);
        }
        if unparsed {
            fail(5, format!("does not parse: {result:?}"), None, git);
        }
    }
    out
}

/// The failure of `law` in `case`, if it breaks it.
fn breaks(case: &Case, law: u8, dir: &Path) -> Option<Failure> {
    broken(case, dir).into_iter().find(|f| f.law == law)
}

/// `case` without every change that the law breaks without.
fn smallest(mut case: Case, mut failure: Failure, dir: &Path) -> (Case, Failure) {
    let mut i = 0;
    while i < case.changes.len() {
        let mut less = case.clone();
        less.changes.remove(i);
        match breaks(&less, failure.law, dir) {
            // Not down to what git does too, which would hide Yonk's own.
            Some(f) if f.as_git <= failure.as_git => (case, failure) = (less, f),
            _ => i += 1,
        }
    }
    (case, failure)
}

#[test]
fn merges_of_random_edits_keep_the_laws() {
    let times: u64 = std::env::var("YONK_MERGE_LAWS")
        .ok()
        .map(|v| v.parse().expect("YONK_MERGE_LAWS is a number"))
        .unwrap_or(1);
    let tmp = std::env::temp_dir().join(format!("yonk-merge-laws-{}", std::process::id()));
    let sources = sources();
    let next = AtomicUsize::new(0);
    let tried = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let mut found: Vec<(Case, Failure)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|t| {
                let dir = tmp.join(t.to_string());
                std::fs::create_dir_all(&dir).unwrap();
                let (sources, next, tried) = (&sources, &next, &tried);
                scope.spawn(move || {
                    let mut found = Vec::new();
                    while let Some(source) = sources.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let per = if is_data(&source.path) {
                            DATA_CASES
                        } else {
                            CODE_CASES
                        };
                        for k in 0..per * times {
                            let seed = hash(&source.file) ^ k.wrapping_mul(0xD6E8_FEB8_6659_FD93);
                            let mut case = Case {
                                file: source.file.clone(),
                                path: source.path.clone(),
                                seed,
                                base: source.text.clone(),
                                changes: Vec::new(),
                            };
                            let Some(changes) = changes(&mut Rng(seed), &case) else {
                                continue;
                            };
                            case.changes = changes;
                            tried.fetch_add(1, Ordering::Relaxed);
                            for failure in broken(&case, &dir) {
                                found.push(smallest(case.clone(), failure, &dir));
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
    // The tickets' own examples are cases too.
    let dir = tmp.join("known");
    std::fs::create_dir_all(&dir).unwrap();
    for known in KNOWN {
        let case = known.example.case(known.ticket);
        // Some merges answer differently from run to run
        // (bug-yonk-merge-is-not-deterministic-the), so ask a few times.
        for _ in 0..40 {
            let failure = broken(&case, &dir)
                .into_iter()
                .find(|f| f.law == known.law && (known.matches)(&case, f));
            if let Some(failure) = failure {
                found.push((case.clone(), failure));
                break;
            }
        }
    }
    std::fs::remove_dir_all(&tmp).ok();
    found.sort_by(|a, b| (a.1.law, &a.0.file, a.0.seed).cmp(&(b.1.law, &b.0.file, b.0.seed)));

    let tried = tried.into_inner();
    let mut hits: BTreeMap<(&str, u8), usize> = BTreeMap::new();
    let mut unlisted = Vec::new();
    let mut by_law: BTreeMap<u8, usize> = BTreeMap::new();
    let mut gits = 0;
    for (case, failure) in &found {
        // A line git's own merge loses is not Yonk's to answer for. A result
        // that does not parse is, and has a ticket.
        if failure.law == 4 && failure.as_git {
            gits += 1;
            continue;
        }
        *by_law.entry(failure.law).or_default() += 1;
        let known = KNOWN
            .iter()
            .find(|k| k.law == failure.law && (k.matches)(case, failure));
        match known {
            Some(k) => *hits.entry((k.ticket, k.law)).or_default() += 1,
            None => unlisted.push(format!(
                "law {}: {}\n    {:.600}",
                failure.law,
                case.describe(),
                failure.what
            )),
        }
    }
    println!(
        "{} files, {tried} cases, broken by law: {by_law:?} (examples too), \
         {gits} more as git does; listed: {hits:?}",
        sources.len()
    );
    assert!(
        unlisted.is_empty(),
        "{} broken laws with no ticket:\n{}",
        unlisted.len(),
        unlisted[..unlisted.len().min(15)].join("\n")
    );
    let stale: BTreeSet<(&str, u8)> = KNOWN
        .iter()
        .filter(|k| !hits.contains_key(&(k.ticket, k.law)))
        .map(|k| (k.ticket, k.law))
        .collect();
    assert!(stale.is_empty(), "no case hits these any more: {stale:#?}");
    // A change to the fixtures or the edits must not leave the test empty.
    assert!(tried as u64 >= 1000 * times, "only {tried} cases");
}
