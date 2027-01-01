//! `yonk find <pattern> [<path>...] [--json] [--limit N]`: search entities
//! by name across the repository, one `path::Entity  kind start-end` line
//! each, so an agent finds a function without grepping and reading whole
//! files. Bead yonk-5ns.14.
//!
//! Files come from `git ls-files --cached --others --exclude-standard`, so
//! `.gitignore` is respected; outside a git repository the directory is
//! walked, skipping hidden directories, `node_modules` and `target`. Each
//! file in a supported language is parsed once with `yonk outline`'s
//! helpers; files that don't parse are skipped.
//!
//! A pattern with `*` or `?` is a glob matched against the whole qualified
//! name (`Counter.inc`) or its last part (`inc`); any other pattern is a
//! substring of the qualified name. A pattern containing `::` is matched
//! against `path::name` instead; if it is a glob, also against the whole
//! name, which can hold a `::` and a `*` itself (`describe('a::b*')`).
//! A glob also matches a repeated definition (`Foo#2`: an overload, a
//! property setter) by its name without the number.
//! Matching ignores case, char by char. Exit codes: 0 at least one match,
//! 1 none.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};
use clap::Args;
use serde_json::json;
use yonk_core::parse::{is_ecma, last_part, member_keys, member_patterns};
use yonk_core::{EntityKind, Language};

use crate::outline::{self, Item, Outline};

/// Files larger than this are skipped (generated or minified code).
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Args, Debug)]
pub struct FindArgs {
    /// Name to search for: a substring (`inc`), or a glob (`Counter.*`,
    /// `get_*`); with `::`, matched against `path::name` (`src/*::*`).
    pub pattern: String,
    /// Only search these files or directories (default: the current directory).
    pub paths: Vec<String>,
    /// Print the matches as JSON.
    #[arg(long)]
    pub json: bool,
    /// Print at most this many matches, then a `+N more` line (0: no limit).
    #[arg(long, default_value_t = 50)]
    pub limit: usize,
}

/// One matching entity.
#[derive(Debug, PartialEq, Eq)]
struct Hit {
    path: String,
    entity: String,
    /// `entity` as printed ([`Item::display`]), when it differs.
    display: Option<String>,
    kind: &'static str,
    start: usize,
    end: usize,
}

pub fn run(args: FindArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let files = files(&cwd, &args.paths)?;
    let matcher = Matcher::new(&args.pattern);
    let hits = search(&cwd, &files, &matcher);
    let total = hits.len();
    let shown = if args.limit == 0 {
        total
    } else {
        total.min(args.limit)
    };
    let omitted = total - shown;
    if args.json {
        let matches: Vec<_> = hits[..shown]
            .iter()
            .map(|h| {
                let mut v = json!({
                    "path": h.path,
                    "entity": h.entity,
                    "kind": h.kind,
                    "start": h.start,
                    "end": h.end,
                });
                if let Some(d) = &h.display {
                    v["display"] = json!(d);
                }
                v
            })
            .collect();
        println!(
            "{}",
            crate::json_out::stamp(
                "find",
                json!({ "matches": matches, "total": total, "omitted": omitted })
            )
        );
    } else {
        let mut out = String::new();
        for h in &hits[..shown] {
            out.push_str(&format!(
                "{}::{}  {} {}-{}\n",
                h.path,
                h.display.as_ref().unwrap_or(&h.entity),
                h.kind,
                h.start,
                h.end
            ));
        }
        if omitted > 0 {
            out.push_str(&format!("+{omitted} more (raise --limit, 0 for all)\n"));
        }
        if total == 0 {
            eprintln!("yonk find: no entity matches `{}`", args.pattern);
        }
        print!("{out}");
    }
    Ok(if total == 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

/// Candidate files in a supported language, relative to `cwd`, sorted.
fn files(cwd: &Path, paths: &[String]) -> Result<Vec<String>> {
    let mut out = match git_files(cwd, paths) {
        Some(files) => files,
        None => {
            let mut out = Vec::new();
            let roots: Vec<PathBuf> = if paths.is_empty() {
                vec![PathBuf::from(".")]
            } else {
                paths.iter().map(PathBuf::from).collect()
            };
            for root in roots {
                walk(cwd, &root, &mut out);
            }
            out
        }
    };
    out.retain(|p| Language::from_path(Path::new(p)).is_some());
    out.sort();
    out.dedup();
    Ok(out)
}

/// Tracked and untracked-but-not-ignored files under `cwd` (or `paths`),
/// relative to `cwd`. `None` outside a git repository.
pub(crate) fn git_files(cwd: &Path, paths: &[String]) -> Option<Vec<String>> {
    let out = Command::new("git")
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
        ])
        .args(paths)
        .current_dir(cwd)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Some(
        text.split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

/// Files under `dir` (relative to `cwd`), skipping hidden directories,
/// `node_modules` and `target`. Unreadable entries are skipped.
pub(crate) fn walk(cwd: &Path, dir: &Path, out: &mut Vec<String>) {
    let full = cwd.join(dir);
    if full.is_file() {
        out.push(rel(dir));
        return;
    }
    let Ok(entries) = std::fs::read_dir(&full) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = dir.join(&*name);
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            if name.starts_with('.') || name == "node_modules" || name == "target" {
                continue;
            }
            walk(cwd, &path, out);
        } else if ft.is_file() {
            out.push(rel(&path));
        }
    }
}

fn rel(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    s.strip_prefix("./").map(str::to_string).unwrap_or(s)
}

/// Parse every file (in parallel, a few threads) and collect the matches,
/// in file order then source order.
fn search(cwd: &Path, files: &[String], matcher: &Matcher) -> Vec<Hit> {
    if files.is_empty() {
        return Vec::new();
    }
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, 8)
        .min(files.len());
    let chunk = files.len().div_ceil(threads);
    std::thread::scope(|s| {
        let handles: Vec<_> = files
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    let mut hits = Vec::new();
                    for path in part {
                        search_file(cwd, path, matcher, &mut hits);
                    }
                    hits
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    })
}

fn search_file(cwd: &Path, path: &str, matcher: &Matcher, hits: &mut Vec<Hit>) {
    let full = cwd.join(path);
    if std::fs::metadata(&full).map_or(true, |m| m.len() > MAX_FILE_BYTES) {
        return;
    }
    let Ok(src) = std::fs::read_to_string(&full) else {
        return;
    };
    let Outline::Entities { items, .. } =
        outline::outline(Language::from_path(Path::new(path)), &src)
    else {
        return;
    };
    for item in &items {
        visit(path, item, matcher, hits);
        for m in &item.members {
            visit(path, m, matcher, hits);
        }
    }
}

fn visit(path: &str, item: &Item, matcher: &Matcher, hits: &mut Vec<Hit>) {
    if matches!(item.kind, EntityKind::Import | EntityKind::Statement) {
        return;
    }
    let display = (item.display != item.name).then(|| item.display.clone());
    if matcher.matches(path, &item.name)
        || display.as_ref().is_some_and(|d| matcher.matches(path, d))
        || item
            .cs
            .as_ref()
            .is_some_and(|c| matcher.matches(path, &c.plain))
        || (item.kind == EntityKind::Method && matcher.matches_member(path, &item.name))
    {
        hits.push(Hit {
            path: path.to_string(),
            entity: item.name.clone(),
            display,
            kind: item.label,
            start: item.start,
            end: item.end,
        });
    }
}

/// A case-folded pattern and how to apply it.
struct Matcher {
    pattern: Vec<char>,
    glob: bool,
    with_path: bool,
    /// The pattern with a TS/JS member spelled as its key: `C.k` for `C["k"]`.
    keyed: Vec<Matcher>,
}

impl Matcher {
    fn new(pattern: &str) -> Self {
        let (path, name) = match pattern.split_once("::") {
            Some((path, name)) => (Some(path), name),
            None => (None, pattern),
        };
        let mut names = member_patterns(name);
        if !name.contains(['*', '?']) {
            names.extend(member_keys(Language::TypeScript, name));
            names.sort();
            names.dedup();
        }
        let keyed = names.into_iter().map(|name| {
            Matcher::plain(&match path {
                Some(path) => format!("{path}::{name}"),
                None => name,
            })
        });
        Matcher {
            keyed: keyed.collect(),
            ..Matcher::plain(pattern)
        }
    }

    fn plain(pattern: &str) -> Self {
        Matcher {
            pattern: pattern.chars().map(fold).collect(),
            glob: pattern.contains(['*', '?']),
            with_path: pattern.contains("::"),
            keyed: Vec::new(),
        }
    }

    /// Whether the pattern spells the TS/JS member keyed `name` another way
    /// than its key. `'k'` is a whole name: it finds `C.k`, not `C.key`.
    fn matches_member(&self, path: &str, name: &str) -> bool {
        if self.keyed.is_empty() || !Language::from_path(Path::new(path)).is_some_and(is_ecma) {
            return false;
        }
        self.keyed.iter().any(|m| {
            if m.glob {
                return m.matches(path, name);
            }
            let text = if m.with_path {
                format!("{path}::{name}")
            } else {
                name.to_string()
            };
            [text.as_str(), unnumbered(&text)].iter().any(|text| {
                let text: Vec<char> = text.chars().map(fold).collect();
                text.strip_suffix(m.pattern.as_slice())
                    .is_some_and(|before| {
                        // An owner may be cut short, as in any other pattern.
                        m.pattern.contains(&'.')
                            || matches!(before.last(), None | Some('.' | '/' | ' '))
                    })
            })
        })
    }

    fn matches(&self, path: &str, name: &str) -> bool {
        let full: Vec<char> = name.chars().map(fold).collect();
        // ASCII, so as many chars as bytes, and without a `.` or `/`, so
        // also the end of the last part.
        let suffix = name.len() - unnumbered(name).len();
        if self.with_path {
            let mut text: Vec<char> = path.chars().chain("::".chars()).map(fold).collect();
            text.extend_from_slice(&full);
            return self.test_numbered(&text, suffix)
                || (self.glob && self.test_numbered(&full, suffix));
        }
        if self.test_numbered(&full, suffix) {
            return true;
        }
        // Globs also match the last name part: `inc*` finds `Counter.inc`.
        self.glob && {
            let last: Vec<char> = last_part(name).chars().map(fold).collect();
            last.len() != full.len() && self.test_numbered(&last, suffix)
        }
    }

    /// [`Matcher::test`]; a glob may also match `text` without its last
    /// `suffix` chars, the `#n` of a repeated definition.
    fn test_numbered(&self, text: &[char], suffix: usize) -> bool {
        self.test(text) || (self.glob && suffix > 0 && self.test(&text[..text.len() - suffix]))
    }

    fn test(&self, text: &[char]) -> bool {
        if self.glob {
            glob(&self.pattern, text)
        } else {
            self.pattern.is_empty() || text.windows(self.pattern.len()).any(|w| w == self.pattern)
        }
    }
}

/// `c` in lower case, always one char and whatever stands around it, unlike
/// `str::to_lowercase`: that turns `Σ` into `ς` at the end of a word only, so
/// `aΣ` would miss `aΣb`, and `İ` into two chars, which `?` would miss.
fn fold(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'ς' => 'σ',
        c => c,
    }
}

/// `name` without the `#n` the parser numbers a repeated key with:
/// `A.foo#2` -> `A.foo`. A private TS/JS member (`#x`) keeps its name.
fn unnumbered(name: &str) -> &str {
    match name.rsplit_once('#') {
        Some((base, n))
            if !base.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) =>
        {
            base
        }
        _ => name,
    }
}

/// Whole-string glob match: `*` any run of chars, `?` one char.
/// Iterative with single backtracking point, so linear-ish and no recursion.
fn glob(p: &[char], t: &[char]) -> bool {
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        match p.get(pi) {
            Some('*') => {
                star = Some((pi, ti));
                pi += 1;
            }
            Some(&c) if c == '?' || c == t[ti] => {
                pi += 1;
                ti += 1;
            }
            _ => match star {
                Some((sp, st)) => {
                    pi = sp + 1;
                    ti = st + 1;
                    star = Some((sp, st + 1));
                }
                None => return false,
            },
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(p: &str, t: &str) -> bool {
        let p: Vec<char> = p.chars().collect();
        let t: Vec<char> = t.chars().collect();
        glob(&p, &t)
    }

    #[test]
    fn glob_matches_whole_string() {
        let cases: &[(&str, &str, bool)] = &[
            ("*", "", true),
            ("*", "abc", true),
            ("a*", "abc", true),
            ("*c", "abc", true),
            ("a?c", "abc", true),
            ("a?c", "ac", false),
            ("b", "abc", false),
            ("*b*", "abc", true),
            ("a*b*c", "axxbyyc", true),
            ("a*b*c", "axxbyy", false),
            ("counter.*", "counter.inc", true),
        ];
        for (p, t, want) in cases {
            assert_eq!(g(p, t), *want, "{p} vs {t}");
        }
    }

    /// A member is found as the source spells it, and no other with it.
    #[test]
    fn quoted_members() {
        let dir = crate::test_support::TempDir::new("find-quoted");
        let src =
            "class C {\n  'k'() {}\n  key() {}\n  \"a-b\"() {}\n  k1() {}\n}\nfunction k() {}\n";
        std::fs::write(dir.path().join("a.ts"), src).unwrap();
        for (pattern, want) in [
            ("'k'", &["C.k"][..]),
            ("\"k\"", &["C.k"]),
            ("['K']", &["C.k"]),
            ("C.'k'", &["C.k"]),
            ("C[\"k\"]", &["C.k"]),
            ("a.ts::C.'k'", &["C.k"]),
            ("b.ts::C.'k'", &[]),
            ("\"a-b\"", &["C.'a-b'"]),
            ("\"a-*\"", &["C.'a-b'"]),
            ("'k*'", &["C.k", "C.key", "C.k1"]),
            ("'j'", &[]),
        ] {
            let mut hits = Vec::new();
            search_file(dir.path(), "a.ts", &Matcher::new(pattern), &mut hits);
            let got: Vec<&str> = hits.iter().map(|h| h.entity.as_str()).collect();
            assert_eq!(got, want, "{pattern}");
        }
    }

    #[test]
    fn matcher_modes() {
        let cases: &[(&str, &str, &str, bool)] = &[
            ("inc", "a.ts", "Counter.inc", true),
            ("INC", "a.ts", "Counter.inc", true),
            ("inc*", "a.ts", "Counter.inc", true),
            ("Counter.*", "a.ts", "Counter.inc", true),
            ("Counter.*", "a.ts", "Counter", false),
            ("a.ts::*", "a.ts", "Counter", true),
            ("b.ts::*", "a.ts", "Counter", false),
            ("src/*::add", "src/x.py", "add", true),
            ("xyz", "a.ts", "add", false),
            ("'a.*'", "a.ts", "C.'a.b'", true),
            // Case folding is per char, whatever stands around it.
            ("aΣ", "a.ts", "aΣb", true),
            ("ΟΔΟΣ", "a.ts", "οδοσα", true),
            ("?", "a.ts", "İ", true),
            // An exact name that holds both `::` and `*` finds itself.
            ("describe('a::b*')", "a.ts", "describe('a::b*')", true),
            ("*::add", "a.ts", "add", true),
            ("b.ts::*", "a.ts", "add", false),
            // A glob also matches a repeated definition without its number.
            ("F?o", "a.ts", "Foo#2", true),
            ("f?o", "A.java", "A.foo#12", true),
            ("A.f?o", "A.java", "A.foo#2", true),
            ("*.java::A.f?o", "A.java", "A.foo#2", true),
            ("describe('a::b*')", "a.ts", "describe('a::b*')#2", true),
            ("f?o#2", "a.ts", "foo#2", true),
            ("f?o#2", "a.ts", "foo", false),
            ("foo#?", "a.ts", "foo#2", true),
            ("f?o", "a.ts", "fooo#2", false),
            ("f?o", "a.ts", "foo#x", false),
            ("?", "a.ts", "C.#x", false),
            ("foo#2", "a.ts", "foo", false),
        ];
        let wrong: Vec<_> = cases
            .iter()
            .filter(|(pat, path, name, want)| Matcher::new(pat).matches(path, name) != *want)
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Split test suites and cases are labelled `suite` and `case`, printed
    /// and matched by their unescaped names, and keep their key.
    #[test]
    fn test_suites_and_cases_are_labelled() {
        let dir = std::env::temp_dir().join(format!("yonk-find-suite-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = "describe('res', function(){\n  describe('.send(body)', function(){\n    it('a/b', function(){})\n  })\n})\n";
        std::fs::write(dir.join("a.js"), src).unwrap();
        let find = |pat: &str| {
            let mut hits = Vec::new();
            search_file(&dir, "a.js", &Matcher::new(pat), &mut hits);
            hits
        };
        let all = find("*");
        let got: Vec<_> = all
            .iter()
            .map(|h| (h.entity.as_str(), h.display.as_deref(), h.kind))
            .collect();
        assert_eq!(
            got,
            [
                ("describe('res')", None, "suite"),
                (
                    "describe('res').describe('%2Esend(body)')",
                    Some("describe('res').describe('.send(body)')"),
                    "suite"
                ),
                (
                    "describe('res').describe('%2Esend(body)').it('a%2Fb')",
                    Some("describe('res').describe('.send(body)').it('a/b')"),
                    "case"
                ),
            ]
        );
        // Found by the name as printed, and by the key.
        assert_eq!(find(".send(body)').it('a/b").len(), 1);
        assert_eq!(find("%2Esend").len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Overloads and property setters, keyed `name#2`, are found by a glob
    /// for their name.
    #[test]
    fn globs_find_repeated_definitions() {
        let dir = std::env::temp_dir().join(format!("yonk-find-repeated-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let java = "class A {\n  void foo() {}\n  void foo(int x) {}\n}\n";
        let py = "class C:\n    @property\n    def val(self):\n        return self._v\n\n    @val.setter\n    def val(self, v):\n        self._v = v\n";
        std::fs::write(dir.join("A.java"), java).unwrap();
        std::fs::write(dir.join("c.py"), py).unwrap();
        let cases: &[(&str, &str, &[&str])] = &[
            ("A.java", "F?o", &["A.foo", "A.foo#2"]),
            ("A.java", "A.f?o", &["A.foo", "A.foo#2"]),
            ("A.java", "*.java::A.f?o", &["A.foo", "A.foo#2"]),
            ("A.java", "f?o#2", &["A.foo#2"]),
            ("A.java", "f?", &[]),
            ("c.py", "v?l", &["C.val", "C.val#2"]),
        ];
        let got: Vec<Vec<String>> = cases
            .iter()
            .map(|(path, pat, _)| {
                let mut hits = Vec::new();
                search_file(&dir, path, &Matcher::new(pat), &mut hits);
                hits.into_iter().map(|h| h.entity).collect()
            })
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        for ((path, pat, want), got) in cases.iter().zip(&got) {
            assert_eq!(got, want, "{pat} in {path}");
        }
    }

    #[test]
    fn ts_interfaces_and_enums_are_labelled() {
        let dir = std::env::temp_dir().join(format!("yonk-find-label-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = "export interface Shape {\n  w: number;\n  m(): void;\n}\n\nenum Color {\n  Red = 1,\n}\n\nclass Box {\n  w = 1;\n}\n";
        std::fs::write(dir.join("a.ts"), src).unwrap();
        let mut hits = Vec::new();
        search_file(&dir, "a.ts", &Matcher::new("*"), &mut hits);
        let _ = std::fs::remove_dir_all(&dir);
        let got: Vec<(&str, &str)> = hits.iter().map(|h| (h.entity.as_str(), h.kind)).collect();
        assert_eq!(
            got,
            [
                ("Shape", "interface"),
                ("Shape.w", "field"),
                ("Shape.m", "method"),
                ("Color", "enum"),
                ("Color.Red", "member"),
                ("Box", "class"),
                ("Box.w", "method"),
            ]
        );
    }
}

#[cfg(test)]
mod property {
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        sample::Index,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};

    /// At least 256 cases, each in all six file types; a larger
    /// `PROPTEST_CASES` raises it.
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

    // The oracle. It shares no code with the matcher.

    /// Equal but for case, for the letters the generators use.
    fn same(a: char, b: char) -> bool {
        let lower = |c: char| match c {
            'É' => 'é',
            'Σ' | 'ς' => 'σ',
            'İ' => 'i',
            c => c.to_ascii_lowercase(),
        };
        lower(a) == lower(b)
    }

    /// Glob match by trying every length for every `*`.
    fn naive(p: &[char], t: &[char], eq: fn(char, char) -> bool) -> bool {
        match (p, t) {
            ([], _) => t.is_empty(),
            (['*', rest @ ..], _) => naive(rest, t, eq) || (!t.is_empty() && naive(p, &t[1..], eq)),
            ([c, p @ ..], [d, t @ ..]) => (*c == '?' || eq(*c, *d)) && naive(p, t, eq),
            _ => false,
        }
    }

    fn is_glob(pattern: &str) -> bool {
        pattern.contains('*') || pattern.contains('?')
    }

    /// Whether `pattern` stands for the whole `text`, or, if it is no glob,
    /// for a part of it.
    fn fits(pattern: &str, text: &str) -> bool {
        let p = if is_glob(pattern) {
            pattern.to_string()
        } else {
            format!("*{pattern}*")
        };
        naive(&chars(&p), &chars(text), same)
    }

    /// The part after the last `.` or `/`.
    fn tail(name: &str) -> &str {
        name.rfind(['.', '/']).map_or(name, |at| &name[at + 1..])
    }

    /// `name` without a `#` and digits at its end, unless that is all of it.
    fn bare(name: &str) -> &str {
        let head = name.trim_end_matches(|c: char| c.is_ascii_digit());
        match head.strip_suffix('#') {
            Some(base) if head != name && !base.is_empty() => base,
            _ => name,
        }
    }

    fn expected(pattern: &str, path: &str, name: &str) -> bool {
        // A glob may leave out the number of a repeated definition.
        let names = [name, bare(name)];
        let names = if is_glob(pattern) {
            &names[..]
        } else {
            &names[..1]
        };
        names.iter().any(|name| {
            if pattern.contains("::") {
                fits(pattern, &format!("{path}::{name}"))
                    || (is_glob(pattern) && fits(pattern, name))
            } else {
                fits(pattern, name) || (is_glob(pattern) && fits(pattern, tail(name)))
            }
        })
    }

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    // Generated files.

    /// One definition, before a language gives it a form.
    #[derive(Debug, Clone)]
    struct Def {
        /// Picks the form.
        shape: u8,
        /// Start of its name; a serial number makes it unique.
        name: String,
        /// Comment right above it (top level only).
        comment: bool,
        parts: Vec<Def>,
    }

    fn def(depth: usize) -> BoxedStrategy<Def> {
        let parts = if depth == 0 {
            Just(Vec::new()).boxed()
        } else {
            prop::collection::vec(def(depth - 1), 0..4).boxed()
        };
        (0u8..12, "[aAbBéÉσΣςİ_]{1,3}", any::<bool>(), parts)
            .prop_map(|(shape, name, comment, parts)| Def {
                shape,
                name,
                comment,
                parts,
            })
            .boxed()
    }

    fn defs() -> impl Strategy<Value = Vec<Def>> {
        prop::collection::vec(def(2), 1..6)
    }

    /// A definition `yonk find` must list.
    #[derive(Debug, Clone, PartialEq)]
    struct Want {
        entity: String,
        start: usize,
        end: usize,
        top: bool,
    }

    struct Page {
        ext: &'static str,
        text: String,
        /// Lines written so far.
        line: usize,
        serial: usize,
        want: Vec<Want>,
    }

    fn render(ext: &'static str, defs: &[Def]) -> (String, Vec<Want>) {
        let mut p = Page {
            ext,
            text: String::new(),
            line: 0,
            serial: 0,
            want: Vec::new(),
        };
        if ext == "go" {
            p.put(0, "package p");
            p.put(0, "");
        }
        for (i, d) in defs.iter().enumerate() {
            if i > 0 {
                p.put(0, "");
            }
            let start = p.line + 1;
            if d.comment {
                p.put(0, if ext == "py" { "# note" } else { "// note" });
            }
            p.top(d, start);
        }
        (p.text, p.want)
    }

    impl Page {
        fn put(&mut self, indent: usize, s: &str) {
            if !s.is_empty() {
                self.text.push_str(&"    ".repeat(indent));
                self.text.push_str(s);
            }
            self.text.push('\n');
            self.line += 1;
        }

        fn fresh(&mut self, d: &Def) -> String {
            self.serial += 1;
            format!("{}{}", d.name, self.serial)
        }

        /// A definition that began on line `start`; its end is set by
        /// [`Page::finish`].
        fn begin(&mut self, entity: &str, start: usize, top: bool) -> usize {
            self.want.push(Want {
                entity: entity.to_string(),
                start,
                end: 0,
                top,
            });
            self.want.len() - 1
        }

        /// The definition ended on the last line written.
        fn finish(&mut self, at: usize) {
            self.want[at].end = self.line;
        }

        /// `head`, an empty body and its closer.
        fn callable(&mut self, indent: usize, head: &str) {
            if self.ext == "py" {
                self.put(indent, &format!("{head}:"));
                self.put(indent + 1, "pass");
            } else {
                self.put(indent, &format!("{head} {{"));
                self.put(indent, "}");
            }
        }

        fn top(&mut self, d: &Def, start: usize) {
            let n = self.fresh(d);
            // Containers twice as often as functions.
            let function = d.shape % 3 == 0;
            let odd = d.shape % 2 == 1;
            let head = match (self.ext, function) {
                ("ts" | "js", true) => format!("function {n}()"),
                ("py", true) => format!("def {n}()"),
                ("go", true) if odd => {
                    let m = format!("m{}", self.serial);
                    let at = self.begin(&format!("{n}.{m}"), start, true);
                    self.callable(0, &format!("func (r {n}) {m}()"));
                    self.finish(at);
                    return;
                }
                ("go", true) => format!("func {n}()"),
                ("rs", true) => format!("fn {n}()"),
                ("go", false) => format!("type {n} struct"),
                ("rs", false) if odd => format!("struct {n}"),
                ("rs", false) => format!("impl {n}"),
                // Java and C# have no functions outside a class.
                _ => format!("class {n}"),
            };
            let at = self.begin(&n, start, true);
            if function && !matches!(self.ext, "java" | "cs") {
                self.callable(0, &head);
            } else {
                self.container(d, 0, &head, &n);
            }
            self.finish(at);
        }

        fn container(&mut self, d: &Def, indent: usize, head: &str, name: &str) {
            let py = self.ext == "py";
            self.put(indent, &format!("{head}{}", if py { ":" } else { " {" }));
            for m in &d.parts {
                self.member(m, indent + 1, head, name);
            }
            if !py {
                self.put(indent, "}");
            } else if d.parts.is_empty() {
                self.put(indent + 1, "pass");
            }
        }

        fn member(&mut self, m: &Def, indent: usize, head: &str, owner: &str) {
            let n = self.fresh(m);
            let field = head.starts_with("struct");
            let full = format!("{owner}.{}{n}", if field { "field " } else { "" });
            let at = self.begin(&full, self.line + 1, false);
            let nested = indent == 1 && m.shape % 2 == 1;
            match self.ext {
                "py" | "java" | "cs" if nested => {
                    self.container(m, indent, &format!("class {n}"), &full);
                }
                "py" => self.callable(indent, &format!("def {n}()")),
                "java" | "cs" => self.callable(indent, &format!("void {n}()")),
                "go" => self.put(indent, &format!("{n} string")),
                "rs" if field => self.put(indent, &format!("{n}: u8,")),
                "rs" => self.callable(indent, &format!("fn {n}()")),
                _ => self.callable(indent, &format!("{n}()")),
            }
            self.finish(at);
        }
    }

    /// Sorted, as [`files`] returns them.
    const FILES: [(&str, &str); 7] = [
        ("Src/A.cs", "cs"),
        ("Src/A.go", "go"),
        ("Src/A.java", "java"),
        ("Src/A.js", "js"),
        ("Src/A.py", "py"),
        ("Src/A.rs", "rs"),
        ("Src/A.ts", "ts"),
    ];

    fn scratch(tag: &str) -> TempDir {
        let dir = TempDir::new(tag);
        std::fs::create_dir_all(dir.join("Src")).unwrap();
        dir
    }

    /// A hit or a want: path, entity, first and last line.
    type Row = (String, String, usize, usize);

    /// Write `defs` in every language; what a search must list, in order.
    fn write(dir: &TempDir, defs: &[Def]) -> Vec<(&'static str, Want)> {
        let mut all = Vec::new();
        for (path, ext) in FILES {
            let (src, want) = render(ext, defs);
            std::fs::write(dir.join(path), src).unwrap();
            all.extend(want.into_iter().map(|w| (path, w)));
        }
        all
    }

    fn row(path: &str, w: &Want) -> Row {
        (path.to_string(), w.entity.clone(), w.start, w.end)
    }

    fn find(dir: &TempDir, pattern: &str) -> Vec<Row> {
        let files: Vec<String> = FILES.iter().map(|(p, _)| p.to_string()).collect();
        search(dir, &files, &Matcher::new(pattern))
            .into_iter()
            .map(|h| (h.path, h.entity, h.start, h.end))
            .collect()
    }

    fn sources(defs: &[Def]) -> String {
        let show =
            |(path, ext): (&str, &'static str)| format!("== {path}\n{}", render(ext, defs).0);
        FILES.map(show).concat()
    }

    // Generated patterns.

    fn text_of(pieces: &'static [&'static str], max: usize) -> impl Strategy<Value = String> {
        prop::collection::vec(prop::sample::select(pieces), 0..max + 1).prop_map(|v| v.concat())
    }

    fn pattern() -> impl Strategy<Value = String> {
        const PIECES: &[&str] = &[
            "a", "A", "b", "é", "É", "σ", "Σ", "ς", "İ", "_", ".", "*", "*", "*", "?", "?", "::",
            "#2",
        ];
        text_of(PIECES, 8)
    }

    fn name() -> impl Strategy<Value = String> {
        const PIECES: &[&str] = &[
            "a", "A", "b", "B", "é", "É", "σ", "Σ", "ς", "İ", "_", ".", "/", "*", "?", "::", "#",
            "2", "#2",
        ];
        // Half of them numbered, as a repeated definition is.
        (text_of(PIECES, 10), any::<bool>())
            .prop_map(|(name, again)| if again { name + "#2" } else { name })
    }

    /// A change to a real name that makes it a pattern.
    #[derive(Debug, Clone)]
    enum Change {
        Any(Index),
        Run(Index, usize),
        Case(Index),
    }

    #[derive(Debug, Clone)]
    struct Changes {
        /// Only the last part of the name.
        last: bool,
        /// With the path before it.
        path: bool,
        changes: Vec<Change>,
    }

    fn changes() -> impl Strategy<Value = Changes> {
        let change = prop_oneof![
            any::<Index>().prop_map(Change::Any),
            (any::<Index>(), 0usize..6).prop_map(|(at, n)| Change::Run(at, n)),
            any::<Index>().prop_map(Change::Case),
        ];
        let changes = prop::collection::vec(change, 0..4);
        (any::<bool>(), prop::bool::weighted(0.3), changes).prop_map(|(last, path, changes)| {
            Changes {
                last,
                path,
                changes,
            }
        })
    }

    fn swap_case(c: char) -> char {
        match c {
            'é' => 'É',
            'É' => 'é',
            'σ' | 'ς' => 'Σ',
            'Σ' => 'ς',
            'İ' => 'i',
            c if c.is_ascii_uppercase() => c.to_ascii_lowercase(),
            c => c.to_ascii_uppercase(),
        }
    }

    impl Changes {
        fn apply(&self, path: &str, entity: &str) -> String {
            let name = if self.last { tail(entity) } else { entity };
            let mut p = if self.path {
                chars(&format!("{path}::{name}"))
            } else {
                chars(name)
            };
            for c in &self.changes {
                match c {
                    Change::Any(at) => {
                        let at = at.index(p.len());
                        p[at] = '?';
                    }
                    Change::Run(at, n) => {
                        let at = at.index(p.len());
                        let end = (at + n).min(p.len());
                        p.splice(at..end, ['*']);
                    }
                    Change::Case(at) => {
                        let at = at.index(p.len());
                        p[at] = swap_case(p[at]);
                    }
                }
            }
            p.into_iter().collect()
        }
    }

    /// Damage to a file; the result may or may not still parse.
    #[derive(Debug, Clone)]
    enum Damage {
        Cut(Index),
        Drop(Index),
        Insert(Index, String),
        Crlf,
        Replace(String),
    }

    fn damage() -> impl Strategy<Value = Damage> {
        let junk = "[{}()\"'`/*#\\\\\n\r\t :;,.$@a-cé\u{1f980}\u{2028}]{1,6}";
        prop_oneof![
            4 => any::<Index>().prop_map(Damage::Cut),
            3 => any::<Index>().prop_map(Damage::Drop),
            3 => (any::<Index>(), junk).prop_map(|(at, s)| Damage::Insert(at, s)),
            1 => Just(Damage::Crlf),
            1 => "\\PC{0,40}".prop_map(Damage::Replace),
        ]
    }

    impl Damage {
        fn apply(&self, src: &str) -> String {
            let boundary = |at: &Index| {
                let mut at = at.index(src.len() + 1);
                while !src.is_char_boundary(at) {
                    at -= 1;
                }
                at
            };
            match self {
                Damage::Cut(at) => src[..boundary(at)].to_string(),
                Damage::Drop(at) => {
                    let mut lines: Vec<&str> = src.split_inclusive('\n').collect();
                    lines.remove(at.index(lines.len()));
                    lines.concat()
                }
                Damage::Insert(at, s) => {
                    let at = boundary(at);
                    format!("{}{s}{}", &src[..at], &src[at..])
                }
                Damage::Crlf => src.replace('\n', "\r\n"),
                Damage::Replace(s) => s.clone(),
            }
        }
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn glob_equals_naive(pattern in pattern(), text in name()) {
            let (p, t) = (chars(&pattern), chars(&text));
            prop_assert_eq!(glob(&p, &t), naive(&p, &t, |a, b| a == b));
            for path in ["a.ts", "Σ/É.py"] {
                prop_assert_eq!(
                    Matcher::new(&pattern).matches(path, &text),
                    expected(&pattern, path, &text),
                    "{} vs {}::{}", pattern, path, text
                );
            }
        }
    }

    /// A matcher that backtracks into every `*` would take years.
    #[test]
    fn glob_is_fast() {
        let text = vec!['a'; 20_000];
        let start = Instant::now();
        for p in ["*a*a*a*a*b".to_string(), "*a".repeat(50) + "*b"] {
            assert!(!glob(&chars(&p), &text), "{p}");
        }
        let took = start.elapsed();
        assert!(took < Duration::from_secs(5), "{took:?}");
    }

    #[test]
    fn star_lists_each_definition_once() {
        let dir = scratch("find-star");
        proptest!(config(), |(defs in defs())| {
            let want: Vec<Row> = write(&dir, &defs).iter().map(|(p, w)| row(p, w)).collect();
            prop_assert_eq!(find(&dir, "*"), want, "{}", sources(&defs));
        });
    }

    #[test]
    fn patterns_find_what_the_oracle_says() {
        let dir = scratch("find-pattern");
        proptest!(config(), |(
            defs in defs(),
            picks in any::<[Index; 2]>(),
            changes in changes(),
        )| {
            let want = write(&dir, &defs);
            for (top, pick) in [true, false].into_iter().zip(picks) {
                let of_kind: Vec<_> = want.iter().filter(|(_, w)| w.top == top).collect();
                if of_kind.is_empty() {
                    continue;
                }
                let (path, w) = pick.get(&of_kind);
                let exact = find(&dir, &w.entity);
                let hits = exact.iter().filter(|h| **h == row(path, w)).count();
                prop_assert_eq!(hits, 1, "{} in {:?}\n{}", w.entity, exact, sources(&defs));

                let pattern = changes.apply(path, &w.entity);
                let want: Vec<Row> = want
                    .iter()
                    .filter(|(p, w)| expected(&pattern, p, &w.entity))
                    .map(|(p, w)| row(p, w))
                    .collect();
                prop_assert_eq!(find(&dir, &pattern), want, "{}\n{}", pattern, sources(&defs));
            }
        });
    }

    /// Calls [`search_file`] itself: [`search`] hides a thread's panic.
    #[test]
    fn garbage_never_panics() {
        let dir = scratch("find-garbage");
        proptest!(config(), |(defs in defs(), damage in damage(), pattern in "\\PC{0,12}")| {
            for (path, ext) in FILES {
                let src = damage.apply(&render(ext, &defs).0);
                std::fs::write(dir.join(path), &src).unwrap();
                let lines = src.lines().count();
                for pattern in ["*", &pattern] {
                    let mut hits = Vec::new();
                    search_file(&dir, path, &Matcher::new(pattern), &mut hits);
                    for h in hits {
                        prop_assert!(
                            1 <= h.start && h.start <= h.end && h.end <= lines,
                            "{:?} of {} lines\n{}", h, lines, src
                        );
                    }
                }
            }
        });
    }

    /// The generators reach what the tests above are about, so none passes
    /// on nothing.
    #[test]
    fn generator_reaches_the_code() {
        let dir = scratch("find-reach");
        let seen = RefCell::new(BTreeMap::<String, usize>::new());
        let count = |what: &str, n: usize| {
            *seen.borrow_mut().entry(what.to_string()).or_default() += n;
        };
        let input = (
            (defs(), damage(), changes()),
            (any::<Index>(), pattern(), name()),
        );
        TestRunner::new(config())
            .run(
                &input,
                |((defs, damage, changes), (pick, pattern, text))| {
                    let want = write(&dir, &defs);
                    for (path, ext) in FILES {
                        let here: Vec<&Want> = want
                            .iter()
                            .filter(|(p, _)| *p == path)
                            .map(|(_, w)| w)
                            .collect();
                        let members: Vec<&Want> = here.iter().copied().filter(|w| !w.top).collect();
                        count(&format!("{ext} top"), here.len() - members.len());
                        count(&format!("{ext} member"), members.len());
                        let nested = members.iter().filter(|w| w.entity.matches('.').count() > 1);
                        count(&format!("{ext} nested member"), nested.count());
                        if !members.is_empty() {
                            let w = pick.get(&members);
                            let mut hits = Vec::new();
                            search_file(&dir, path, &Matcher::new(&w.entity), &mut hits);
                            let found = hits.iter().any(|h| h.entity == w.entity);
                            count(&format!("{ext} member found"), usize::from(found));
                        }
                        let src = damage.apply(&render(ext, &defs).0);
                        let parsed = matches!(
                            outline::outline(Language::from_path(Path::new(path)), &src),
                            Outline::Entities { .. }
                        );
                        let what = if parsed { "parses" } else { "does not parse" };
                        count(&format!("{ext} damaged, {what}"), 1);
                    }
                    let (path, w) = pick.get(&want);
                    count("numbered name", usize::from(bare(&text) != text));
                    count("non-ASCII name", usize::from(!w.entity.is_ascii()));
                    for (p, path, name) in [
                        (&changes.apply(path, &w.entity), *path, &w.entity),
                        (&pattern, "a.ts", &text),
                    ] {
                        if p.contains("::") {
                            count("path pattern", 1);
                        }
                        if is_glob(p) {
                            let hit = Matcher::new(p).matches(path, name);
                            count(if hit { "glob hits" } else { "glob misses" }, 1);
                            let whole = fits(p, name) || fits(p, bare(name));
                            let last_only = hit && !p.contains("::") && !whole;
                            count("last part only", usize::from(last_only));
                        }
                    }
                    Ok(())
                },
            )
            .unwrap();

        // About half of what 256 cases gave.
        let seen = seen.into_inner();
        let mut floors = vec![
            ("glob hits".to_string(), 70),
            ("glob misses".to_string(), 85),
            ("last part only".to_string(), 10),
            ("path pattern".to_string(), 55),
            ("non-ASCII name".to_string(), 110),
            ("numbered name".to_string(), 60),
            ("py nested member".to_string(), 300),
            ("java nested member".to_string(), 470),
        ];
        for (_, ext) in FILES {
            floors.extend([
                (format!("{ext} top"), 390),
                (format!("{ext} member"), 380),
                (format!("{ext} member found"), 100),
                (format!("{ext} damaged, parses"), 20),
                (format!("{ext} damaged, does not parse"), 50),
            ]);
        }
        for (what, floor) in &floors {
            let n = seen.get(what).copied().unwrap_or(0);
            assert!(n >= *floor, "{what}: {n} < {floor} in {seen:#?}");
        }
    }
}
