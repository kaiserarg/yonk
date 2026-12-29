//! Paths the drift radar skips: test fixtures, vendored and generated code.
//!
//! Fixture files and vendored copies of libraries are duplicates by design
//! (a fixture repeats the function it tests a merge of; `vendor/` holds
//! someone else's code), so reporting them only buries real drift. Rules,
//! later ones win:
//!
//! 1. [`DEFAULT_EXCLUDES`], unless [`Exclude::defaults`] is off
//!    (`yonk dupes --no-default-excludes`).
//! 2. `.yonkignore` at the top of the worktree, one pattern per line.
//! 3. [`Exclude::patterns`] (`yonk dupes --exclude <pattern>`).
//!
//! Patterns are a subset of `.gitignore` syntax: blank lines and lines
//! starting with `#` are skipped; `!pattern` includes again what an earlier
//! rule excluded; a trailing `/` is ignored (only files are matched, and a
//! directory pattern excludes everything under it). A pattern without a `/`
//! matches any one path component (`fixtures` matches `tests/fixtures/a.ts`
//! and `fixtures.ts`); a pattern with a `/` is anchored at the top of the
//! repo (`/` at its start is dropped) and matches the path or one of its
//! parent directories. `*` and `?` match within a component; `**` matches
//! any number of components, and a trailing `/**` matches everything inside
//! the directory, not the directory's own name.

use std::path::Path;

/// Paths skipped unless `--no-default-excludes` is given: test fixtures,
/// test data, vendored and third-party code, installed packages and
/// minified bundles.
pub const DEFAULT_EXCLUDES: &[&str] = &[
    "fixtures/",
    "__fixtures__/",
    "testdata/",
    "vendor/",
    "third_party/",
    "node_modules/",
    "*.min.js",
];

/// The ignore file read from the top of the worktree.
pub const IGNORE_FILE: &str = ".yonkignore";

/// What to exclude, as configured by the caller.
#[derive(Debug, Clone)]
pub struct Exclude {
    /// Apply [`DEFAULT_EXCLUDES`].
    pub defaults: bool,
    /// Read [`IGNORE_FILE`] from the top of the worktree.
    pub ignore_file: bool,
    /// Extra patterns, applied last.
    pub patterns: Vec<String>,
}

impl Default for Exclude {
    fn default() -> Self {
        Exclude {
            defaults: true,
            ignore_file: true,
            patterns: Vec::new(),
        }
    }
}

impl Exclude {
    /// Nothing excluded.
    pub fn none() -> Self {
        Exclude {
            defaults: false,
            ignore_file: false,
            patterns: Vec::new(),
        }
    }

    /// The compiled rules for the worktree at `top`. An unreadable
    /// `.yonkignore` counts as empty.
    pub fn matcher(&self, top: &Path) -> Matcher {
        let mut m = Matcher::default();
        if self.defaults {
            m.extend(DEFAULT_EXCLUDES.iter().copied());
        }
        if self.ignore_file {
            if let Ok(text) = std::fs::read_to_string(top.join(IGNORE_FILE)) {
                m.extend(text.lines());
            }
        }
        m.extend(self.patterns.iter().map(String::as_str));
        m
    }
}

#[derive(Debug, Clone)]
struct Rule {
    negate: bool,
    anchored: bool,
    parts: Vec<String>,
}

/// Compiled exclude rules; see the module docs.
#[derive(Debug, Clone, Default)]
pub struct Matcher {
    rules: Vec<Rule>,
}

impl Matcher {
    /// A matcher from pattern lines, in order.
    pub fn new<'a>(lines: impl IntoIterator<Item = &'a str>) -> Self {
        let mut m = Matcher::default();
        m.extend(lines);
        m
    }

    fn extend<'a>(&mut self, lines: impl IntoIterator<Item = &'a str>) {
        for line in lines {
            if let Some(rule) = parse(line) {
                self.rules.push(rule);
            }
        }
    }

    /// Whether no rule is set.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Whether the repo-relative `path` (with `/` separators) is excluded.
    pub fn excludes(&self, path: &str) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        let comps: Vec<&str> = path.split('/').filter(|c| !c.is_empty()).collect();
        let mut out = false;
        for r in &self.rules {
            if r.negate == out {
                // Only a rule that would flip the outcome needs checking.
                if rule_matches(r, &comps) {
                    out = !r.negate;
                }
            }
        }
        out
    }
}

fn parse(line: &str) -> Option<Rule> {
    let line = line.trim_end_matches(['\r', '\n']).trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (negate, pat) = match line.strip_prefix('!') {
        Some(p) => (true, p),
        None => (false, line.strip_prefix('\\').unwrap_or(line)),
    };
    let pat = pat.trim_end_matches('/');
    let anchored = pat.contains('/');
    let pat = pat.trim_start_matches('/');
    let parts: Vec<String> = pat
        .split('/')
        .filter(|c| !c.is_empty())
        .map(str::to_string)
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(Rule {
        negate,
        anchored,
        parts,
    })
}

fn rule_matches(r: &Rule, comps: &[&str]) -> bool {
    if r.anchored {
        anchored_match(&r.parts, comps)
    } else {
        comps.iter().any(|c| glob(&r.parts[0], c))
    }
}

/// Whether the pattern components match the path or one of its parent
/// directories. `**` spans any number of components, but at least one at the
/// end of the pattern. Tracks every reachable pattern position at once, so
/// the time is at most `parts` x `comps` globs however many `**` there are.
fn anchored_match(parts: &[String], comps: &[&str]) -> bool {
    // A `**` that isn't last may span nothing: step over it.
    let skip_stars = |reach: &mut [bool]| {
        for i in 0..parts.len().saturating_sub(1) {
            if reach[i] && parts[i] == "**" {
                reach[i + 1] = true;
            }
        }
    };
    // `reach[i]`: the first `i` parts match the components read so far.
    let mut reach = vec![false; parts.len() + 1];
    let mut next = reach.clone();
    reach[0] = true;
    skip_stars(&mut reach);
    for c in comps {
        next.fill(false);
        for (i, part) in parts.iter().enumerate().filter(|&(i, _)| reach[i]) {
            if part == "**" {
                next[i] = true;
                next[i + 1] = true;
            } else if glob(part, c) {
                next[i + 1] = true;
            }
        }
        if next[parts.len()] {
            return true;
        }
        skip_stars(&mut next);
        std::mem::swap(&mut reach, &mut next);
    }
    false
}

/// `*` and `?` glob match of one component.
fn glob(pat: &str, s: &str) -> bool {
    let (p, s): (Vec<char>, Vec<char>) = (pat.chars().collect(), s.chars().collect());
    let (mut pi, mut si) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while si < s.len() {
        match p.get(pi) {
            Some('*') => {
                star = Some((pi, si));
                pi += 1;
            }
            Some(&c) if c == '?' || c == s[si] => {
                pi += 1;
                si += 1;
            }
            _ => match star {
                Some((sp, ss)) => {
                    pi = sp + 1;
                    si = ss + 1;
                    star = Some((sp, ss + 1));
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

    #[test]
    fn glob_basics() {
        for (pat, s, want) in [
            ("*.min.js", "app.min.js", true),
            ("*.min.js", "app.js", false),
            ("a?c", "abc", true),
            ("a?c", "ac", false),
            ("*", "", true),
            ("fix*", "fixtures", true),
            ("*x*y", "axbxy", true),
            ("*x*y", "axbx", false),
        ] {
            assert_eq!(glob(pat, s), want, "{pat} vs {s}");
        }
    }

    #[test]
    fn default_excludes_skip_fixtures_and_vendored_code() {
        let m = Matcher::new(DEFAULT_EXCLUDES.iter().copied());
        for (path, want) in [
            ("tests/fixtures/merge/a.ts", true),
            ("crates/yonk/tests/fixtures/x/base.py", true),
            ("src/__fixtures__/user.ts", true),
            ("pkg/testdata/a.go", true),
            ("vendor/github.com/x/y.go", true),
            ("third_party/lib/a.py", true),
            ("web/node_modules/left-pad/index.js", true),
            ("public/app.min.js", true),
            ("src/fixture.ts", false),
            ("src/vendors.ts", false),
            ("src/app.js", false),
            ("tests/merge_test.py", false),
        ] {
            assert_eq!(m.excludes(path), want, "{path}");
        }
    }

    #[test]
    fn patterns_follow_gitignore_rules() {
        let m = Matcher::new([
            "# comment",
            "",
            "/generated/",
            "docs/**/*.ts",
            "legacy",
            "fixtures/",
            "!tests/fixtures/keep/",
        ]);
        for (path, want) in [
            ("generated/api.ts", true),
            ("src/generated/api.ts", false), // anchored
            ("docs/a/b/c.ts", true),
            ("docs/c.ts", true), // ** matches zero components
            ("docs/c.py", false),
            ("src/legacy/a.py", true), // unanchored: any component
            ("legacy", true),
            ("tests/fixtures/a.ts", true),
            ("tests/fixtures/keep/a.ts", false), // negated later
            ("src/a.ts", false),
        ] {
            assert_eq!(m.excludes(path), want, "{path}");
        }
    }

    #[test]
    fn double_star_at_the_end_needs_a_component() {
        for (pat, path, want) in [
            ("a/**", "a", false),
            ("a/**", "a/b", true),
            ("a/**", "a/b/c", true),
            ("a/**/**", "a", false),
            ("a/**/**", "a/b", true),
            ("/**", "a", true),
            ("**/a", "a", true),
            ("**/a", "b/a/c", true),
            ("a/**/b", "a/b", true),
            ("a/**/b", "a/c/d/b", true),
            ("a/**/b", "a/c", false),
        ] {
            assert_eq!(Matcher::new([pat]).excludes(path), want, "{pat} vs {path}");
        }
    }

    #[test]
    fn no_rules_excludes_nothing() {
        let m = Exclude::none().matcher(Path::new("/nonexistent"));
        assert!(m.is_empty());
        assert!(!m.excludes("tests/fixtures/a.ts"));
    }

    #[test]
    fn ignore_file_and_patterns_layer_on_defaults() {
        let dir = std::env::temp_dir().join(format!("yonk-exclude-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(IGNORE_FILE), "gen/\n!vendor/\n").unwrap();
        let ex = Exclude {
            patterns: vec!["*.gen.ts".to_string()],
            ..Exclude::default()
        };
        let m = ex.matcher(&dir);
        assert!(m.excludes("gen/a.ts"));
        assert!(
            !m.excludes("vendor/a.go"),
            ".yonkignore re-includes vendor/"
        );
        assert!(m.excludes("tests/fixtures/a.ts"));
        assert!(m.excludes("src/x.gen.ts"));
        let no_defaults = Exclude {
            defaults: false,
            ..ex
        };
        assert!(!no_defaults.matcher(&dir).excludes("tests/fixtures/a.ts"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
