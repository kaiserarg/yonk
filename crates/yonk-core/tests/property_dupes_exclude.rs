//! Check the drift radar's exclude rules against a small recursive matcher
//! written from the module docs, and against `git check-ignore` for the
//! syntax the two share.
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use proptest::{
    prelude::*,
    sample::{select, Index},
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::dupes::exclude::{Exclude, Matcher, IGNORE_FILE};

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

/// A scratch directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("yonk-prop-exclude-{}-{n}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// How often each interesting case came up, so no test passes vacuously.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<&'static str, usize>>);

impl Counts {
    fn hit(&self, name: &'static str, on: bool) {
        *self.0.borrow_mut().entry(name).or_default() += usize::from(on);
    }

    fn at_least(&self, floors: &[(&str, usize)]) {
        let counts = self.0.borrow();
        for &(name, floor) in floors {
            let n = counts.get(name).copied().unwrap_or(0);
            assert!(n >= floor, "{name}: {n} < {floor} in {counts:?}");
        }
    }
}

// ---- Generators ----

const NAMES: [&str; 6] = ["a", "b", "ab", "ba", "a.x", "b.x"];
const GLOBS: [&str; 6] = ["*", "?", "a*", "*.x", "?b", "a**"];
const NOISE: [&str; 6] = ["# a", "#", "#!a", "", " ", "   "];

fn path() -> impl Strategy<Value = String> {
    prop::collection::vec(select(&NAMES[..]), 1..6).prop_map(|c| c.join("/"))
}

/// One pattern line; `dir` allows a trailing `/`.
fn pattern(dir: bool) -> impl Strategy<Value = String> {
    let part = prop_oneof![
        4 => select(&NAMES[..]),
        2 => select(&GLOBS[..]),
        2 => Just("**"),
    ];
    // Mostly short, so that rules often match.
    let parts = prop_oneof![
        3 => prop::collection::vec(part.clone(), 1..3),
        2 => prop::collection::vec(part, 3..6),
    ];
    let flag = |p: f64| prop::bool::weighted(p);
    (flag(0.35), flag(0.25), parts, flag(0.25)).prop_map(move |(negate, top, parts, slash)| {
        format!(
            "{}{}{}{}",
            if negate { "!" } else { "" },
            if top { "/" } else { "" },
            parts.join("/"),
            if slash && dir { "/" } else { "" },
        )
    })
}

/// A rule list with comments and blank lines mixed in.
fn lines(dir: bool) -> impl Strategy<Value = Vec<String>> {
    let line = prop_oneof![
        5 => pattern(dir),
        1 => select(&NOISE[..]).prop_map(String::from),
    ];
    prop::collection::vec(line, 1..7)
}

// ---- Oracle: the module docs, as plain recursion ----

/// `*` and `?` within one component.
fn wild(pat: &[u8], s: &[u8]) -> bool {
    match (pat, s) {
        ([], _) => s.is_empty(),
        ([b'*', p @ ..], _) => wild(p, s) || (!s.is_empty() && wild(pat, &s[1..])),
        ([b'?', p @ ..], [_, s @ ..]) => wild(p, s),
        ([c, p @ ..], [d, s @ ..]) => c == d && wild(p, s),
        (_, []) => false,
    }
}

/// Whether the pattern components match exactly these path components. A
/// final `**` stands for what is inside a directory, so for at least one.
fn hits(pat: &[&str], comps: &[&str]) -> bool {
    match (pat, comps) {
        ([], _) => comps.is_empty(),
        (["**"], _) => !comps.is_empty(),
        (["**", p @ ..], _) => hits(p, comps) || (!comps.is_empty() && hits(pat, &comps[1..])),
        ([g, p @ ..], [c, rest @ ..]) => wild(g.as_bytes(), c.as_bytes()) && hits(p, rest),
        (_, []) => false,
    }
}

/// Whether one line (without its `!`) matches the path or a parent of it.
fn line_matches(pat: &str, comps: &[&str]) -> bool {
    let pat = pat.trim_end_matches('/');
    if !pat.contains('/') {
        return comps.iter().any(|c| wild(pat.as_bytes(), c.as_bytes()));
    }
    let parts: Vec<&str> = pat.trim_start_matches('/').split('/').collect();
    (1..=comps.len()).any(|n| hits(&parts, &comps[..n]))
}

fn is_rule(line: &str) -> bool {
    !line.trim().is_empty() && !line.starts_with('#')
}

/// All lines that match `path`, in order; the last one decides.
fn matching<'a>(lines: &'a [String], path: &str) -> Vec<&'a str> {
    let comps: Vec<&str> = path.split('/').collect();
    lines
        .iter()
        .map(String::as_str)
        .filter(|l| is_rule(l) && line_matches(l.strip_prefix('!').unwrap_or(l), &comps))
        .collect()
}

fn excluded(matching: &[&str]) -> bool {
    matching.last().is_some_and(|l| !l.starts_with('!'))
}

/// Whether the last matching line is a `!` that undoes an exclusion.
fn included_again(matching: &[&str]) -> bool {
    matching
        .split_last()
        .is_some_and(|(last, before)| last.starts_with('!') && excluded(before))
}

fn matcher(lines: &[String]) -> Matcher {
    Matcher::new(lines.iter().map(String::as_str))
}

// ---- Tests ----

#[test]
fn excludes_equals_oracle() {
    let counts = Counts::default();
    let paths = prop::collection::vec(path(), 6);
    TestRunner::new(config())
        .run(&(lines(true), paths), |(lines, paths)| {
            let m = matcher(&lines);
            for path in &paths {
                let by = matching(&lines, path);
                let want = excluded(&by);
                prop_assert_eq!(m.excludes(path), want, "{} matched by {:?}", path, by);
                counts.hit("excluded", want);
                counts.hit("not excluded", !want);
                counts.hit("included again", included_again(&by));
                let stars = by.last().is_some_and(|l| {
                    let parts: Vec<&str> = l.trim_matches(['!', '/']).split('/').collect();
                    parts.len() > 1 && parts.contains(&"**")
                });
                counts.hit("decided by **", stars);
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(&[
        ("excluded", 270),
        ("not excluded", 490),
        ("included again", 30),
        ("decided by **", 110),
    ]);
}

#[test]
fn line_endings_and_comments() {
    let rules = prop::collection::vec(pattern(true), 1..5);
    let noise = prop::collection::vec((any::<Index>(), select(&NOISE[..])), 1..6);
    let paths = prop::collection::vec(path(), 4);
    let excluded = Cell::new(0usize);
    TestRunner::new(config())
        .run(&(rules, noise, paths), |(rules, noise, paths)| {
            let clean = matcher(&rules);
            let mut noisy = rules.clone();
            for (at, line) in &noise {
                noisy.insert(at.index(noisy.len() + 1), line.to_string());
            }
            let only_noise: Vec<&str> = noise.iter().map(|(_, l)| *l).collect();
            for end in ["\n", "\r\n"] {
                let text = noisy.join(end) + end;
                let m = Matcher::new(text.split('\n'));
                for p in &paths {
                    prop_assert_eq!(m.excludes(p), clean.excludes(p), "{:?} on {}", text, p);
                    excluded.set(excluded.get() + usize::from(clean.excludes(p)));
                }
                let text = only_noise.join(end) + end;
                prop_assert!(Matcher::new(text.split('\n')).is_empty(), "{:?}", text);
            }
            Ok(())
        })
        .unwrap();
    assert!(excluded.get() >= 256, "excluded: {}", excluded.get());
}

#[test]
fn ignore_file_crlf() {
    let dir = Dir::new();
    let text = "# ours\r\n\r\ngen/\r\n!vendor/\r\n/top/**/*.x\r\n";
    fs::write(dir.0.join(IGNORE_FILE), text).unwrap();
    let ex = Exclude {
        patterns: vec!["!gen/keep".into(), "vendor/bad".into()],
        ..Exclude::default()
    };
    let m = ex.matcher(&dir.0);
    for (path, want) in [
        ("gen/a.ts", true),
        ("src/gen/a.ts", true),
        ("gen/keep/a.ts", false), // a caller's pattern overrides the file
        ("vendor/a.go", false),   // the file overrides a default
        ("vendor/bad/a.go", true),
        ("fixtures/a.ts", true), // a default nobody touched
        ("top/a.x", true),
        ("top/a/b/c.x", true),
        ("src/top/a.x", false),
        ("ours", false),
    ] {
        assert_eq!(m.excludes(path), want, "{path}");
    }
}

#[test]
fn garbage_never_panics() {
    fn cut(s: &str, at: Index) -> &str {
        let ends: Vec<usize> = s.char_indices().map(|(i, _)| i).chain([s.len()]).collect();
        &s[..ends[at.index(ends.len())]]
    }
    fn text() -> impl Strategy<Value = String> {
        prop_oneof![
            any::<String>(),
            r"[!#/*?\\\[\] \r\t.aé✓]{0,40}",
            pattern(true),
            select(vec!["", "/", "!", "!/", "\\", "**/", "/**", "!**"]).prop_map(String::from),
        ]
    }
    let rules = Cell::new(0usize);
    let excluded = Cell::new(0usize);
    let input = (text(), text(), any::<Index>(), any::<Index>());
    TestRunner::new(config())
        .run(&input, |(pat, path, i, j)| {
            for pat in [pat.as_str(), cut(&pat, i)] {
                let m = Matcher::new([pat]);
                rules.set(rules.get() + usize::from(!m.is_empty()));
                for path in [path.as_str(), cut(&path, j), pat] {
                    excluded.set(excluded.get() + usize::from(m.excludes(path)));
                }
            }
            Ok(())
        })
        .unwrap();
    assert!(rules.get() >= 180, "rules: {}", rules.get());
    assert!(excluded.get() >= 180, "excluded: {}", excluded.get());
}

#[test]
fn many_double_stars_stay_fast() {
    let start = Instant::now();
    for (pat, path) in [
        ("**/a/".repeat(20) + "z", "a/".repeat(40) + "b"),
        ("**/".repeat(500) + "z", "a/".repeat(499) + "b"),
    ] {
        assert!(!Matcher::new([pat.as_str()]).excludes(&path), "{pat}");
    }
    let took = start.elapsed();
    assert!(took < Duration::from_secs(5), "took {took:?}");
}

/// `git` in `dir`, cut off from the caller's configuration and repository
/// (hooks export `GIT_DIR` and friends).
fn git(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    for var in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
    ] {
        c.env_remove(var);
    }
    c
}

/// Whether git reads the `**` in `a**/b` as spanning directories, against
/// its own documentation (`**` next to other characters is a plain `*`): it
/// strips the literal text before the first wildcard, so that `**/b` is left.
/// `?**/b` and `*/a**/b` do work as documented.
fn git_misreads(line: &str) -> bool {
    let pat = line.trim_start_matches(['!', '/']);
    line.contains('/')
        && pat.find(['*', '?']).is_some_and(|at| {
            let (literal, rest) = pat.split_at(at);
            rest.starts_with("**") && !literal.is_empty() && !literal.ends_with('/')
        })
}

/// Two documented differences are left out: patterns with a trailing `/`
/// (git matches only directories), and `!` below an excluded directory (git
/// never looks inside one; here the last matching rule wins). So is the one
/// shape that git gets wrong, see [`git_misreads`].
#[test]
fn agrees_with_git() {
    let mut runner = TestRunner::new(config());
    let strategy = (lines(false), prop::collection::vec(path(), 6));
    let counts = Counts::default();
    let dir = Dir::new();
    let mut cases = Vec::new();
    let mut stdin = String::new();
    for i in 0..400 {
        let (mut lines, paths) = strategy.new_tree(&mut runner).unwrap().current();
        lines.retain(|l| !git_misreads(l));
        let sub = format!("c{i}");
        fs::create_dir(dir.0.join(&sub)).unwrap();
        fs::write(dir.0.join(&sub).join(".gitignore"), lines.join("\n") + "\n").unwrap();
        let negated = lines.iter().any(|l| l.starts_with('!'));
        for path in paths {
            let parent = path.rsplit_once('/').map(|(parent, _)| parent);
            if negated && parent.is_some_and(|p| !matching(&lines, p).is_empty()) {
                continue;
            }
            let query = format!("{sub}/{path}");
            stdin.push_str(&query);
            stdin.push('\0');
            cases.push((lines.clone(), path, query, negated));
        }
    }

    let init = git(&dir.0).args(["init", "-q"]).status().unwrap();
    assert!(init.success(), "git init: {init}");
    // A file, not a pipe: git may write before it has read everything.
    let list = dir.0.join("paths");
    fs::write(&list, stdin).unwrap();
    let out = git(&dir.0)
        .args(["-c", "core.excludesFile=/dev/null"])
        .args(["-c", "core.ignorecase=false"])
        .args(["check-ignore", "--no-index", "--stdin", "-z"])
        .stdin(Stdio::from(fs::File::open(&list).unwrap()))
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    // 1 means that no path is ignored.
    assert!(matches!(out.status.code(), Some(0 | 1)), "git: {err}");
    let out = String::from_utf8(out.stdout).unwrap();
    let ignored: HashSet<&str> = out.split_terminator('\0').collect();

    for (lines, path, query, negated) in &cases {
        let want = ignored.contains(query.as_str());
        let got = matcher(lines).excludes(path);
        assert_eq!(got, want, "{lines:?} on {path} (right: git)");
        counts.hit("compared", true);
        counts.hit("ignored", want);
        counts.hit("not ignored", !want);
        counts.hit("with !", *negated);
        counts.hit("included again", included_again(&matching(lines, path)));
    }
    counts.at_least(&[
        ("compared", 800),
        ("ignored", 240),
        ("not ignored", 600),
        ("with !", 380),
        ("included again", 7),
    ]);
}
