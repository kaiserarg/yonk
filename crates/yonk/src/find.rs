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
//! against `path::name` instead. Matching ignores case. Exit codes: 0 at
//! least one match, 1 none.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};
use clap::Args;
use serde_json::json;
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

/// A lowercased pattern and how to apply it.
struct Matcher {
    pattern: Vec<char>,
    glob: bool,
    with_path: bool,
}

impl Matcher {
    fn new(pattern: &str) -> Self {
        Matcher {
            pattern: pattern.to_lowercase().chars().collect(),
            glob: pattern.contains(['*', '?']),
            with_path: pattern.contains("::"),
        }
    }

    fn matches(&self, path: &str, name: &str) -> bool {
        let name = name.to_lowercase();
        if self.with_path {
            let full: Vec<char> = format!("{}::{name}", path.to_lowercase()).chars().collect();
            return self.test(&full);
        }
        let full: Vec<char> = name.chars().collect();
        if self.test(&full) {
            return true;
        }
        // Globs also match the last name part: `inc*` finds `Counter.inc`.
        self.glob && {
            let last: Vec<char> = last_part(&name).chars().collect();
            last.len() != full.len() && self.test(&last)
        }
    }

    fn test(&self, text: &[char]) -> bool {
        if self.glob {
            glob(&self.pattern, text)
        } else {
            self.pattern.is_empty() || text.windows(self.pattern.len()).any(|w| w == self.pattern)
        }
    }
}

/// `Counter.inc` -> `inc`, `if TYPE_CHECKING/foo` -> `foo`.
fn last_part(name: &str) -> &str {
    let tail = name.rsplit('/').next().unwrap_or(name);
    tail.rsplit('.').next().unwrap_or(tail)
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
        ];
        for (pat, path, name, want) in cases {
            assert_eq!(
                Matcher::new(pat).matches(path, name),
                *want,
                "{pat} vs {path}::{name}"
            );
        }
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
