//! Project manifests that change how a file names another module, read from
//! the files [`super::plan`] gets:
//! - `tsconfig.json` / `jsconfig.json` `compilerOptions.paths` and `baseUrl`,
//!   so `import {foo} from '@/lib'` is followed, with `extends` and project
//!   `references` followed (see [`tsconfig`]);
//! - `Cargo.toml` `[lib] name` / `[package] name`, so a renamed library and
//!   a package at the repository root are reached by their real crate name;
//! - `go.mod` `module`, so Go imports match the package's exact import path
//!   (a root-level package included) instead of a path suffix.
//!
//! Every resolver is best effort and errs toward "not found": a manifest
//! that does not parse is ignored, which leaves the scanner's own
//! file-path rules (and its refusals) in charge.

use std::collections::{HashMap, HashSet};

use super::scan::{dir_of, join};
use super::SourceFile;

#[path = "tsconfig.rs"]
mod tsconfig;
pub(crate) use tsconfig::linked_configs;
use tsconfig::TsConfig;

/// The manifests of the repository, as far as the refactor scanners need
/// them. [`Project::default`] (no manifests) is what a merge replay uses.
#[derive(Debug, Default, Clone)]
pub(crate) struct Project {
    tsconfigs: Vec<TsConfig>,
    /// Module keys ([`module_key`]) of the JavaScript-family files plan
    /// sees, so a path alias resolves to the first substitution that exists.
    ecma_modules: HashSet<String>,
    /// Module keys that name both a file and a directory with an index
    /// (`src/lib` for `src/lib.ts` beside `src/lib/index.ts`) where the file
    /// is known to win ([`ecma_pairs`]). Empty when the file list isn't known.
    ecma_pairs: HashSet<String>,
    /// Package directory (`""` at the root) and its library's crate name,
    /// `None` when its `Cargo.toml` names no package (a virtual workspace).
    crates: Vec<(String, Option<String>)>,
    /// Module root directory and its module path.
    go_modules: Vec<(String, String)>,
}

impl Project {
    pub(crate) fn from_files(files: &[SourceFile]) -> Project {
        let mut p = Project {
            tsconfigs: tsconfig::load(files),
            ecma_pairs: ecma_pairs(files),
            ..Project::default()
        };
        for f in files {
            let dir = dir_of(f.path);
            match f.path.rsplit('/').next().unwrap_or(f.path) {
                "Cargo.toml" => p.crates.push((dir.to_string(), cargo_crate_name(f.text))),
                "go.mod" => {
                    if let Some(m) = go_module(f.text) {
                        p.go_modules.push((dir.to_string(), m));
                    }
                }
                _ => {}
            }
        }
        if !p.tsconfigs.is_empty() {
            p.ecma_modules = files
                .iter()
                .filter(|f| super::ecma::is_ecma_path(f.path))
                .flat_map(|f| {
                    let key = module_key(f.path);
                    let dir = key
                        .strip_suffix("/index")
                        .or((key == "index").then_some(""))
                        .map(str::to_string);
                    std::iter::once(key.to_string()).chain(dir)
                })
                .collect();
        }
        p
    }

    /// The files a bare (non-relative) specifier written in `importer` may
    /// name through the nearest `tsconfig.json` / `jsconfig.json`, as
    /// repository paths (extension optional): the first substitution that
    /// exists of the `paths` pattern it matches, or `baseUrl/spec` if it
    /// matches none. As in tsc, a matched pattern whose substitutions are
    /// all missing does not fall back to `baseUrl`. Where a file and a
    /// directory's index share that path, the result says which one is meant
    /// ([`Project::ecma_pick`]).
    pub(crate) fn ts_resolve(&self, importer: &str, spec: &str) -> Option<String> {
        let tc = self.tsconfig_for(importer)?;
        let resolve = |root: &str, rel: &str| {
            let path = join(root, rel)?;
            if !self.ecma_modules.contains(module_key(&path)) {
                return None;
            }
            Some(self.ecma_pick(root, rel).unwrap_or(path))
        };
        // TypeScript picks the matching pattern with the longest prefix
        // (an exact pattern beats every wildcard).
        let mut best: Option<(usize, &str, &[tsconfig::Substitution])> = None;
        for (pat, subs) in &tc.paths {
            let (rank, star) = match pat.split_once('*') {
                None if pat == spec => (usize::MAX, ""),
                None => continue,
                Some((pre, suf)) => {
                    if spec.len() < pre.len() + suf.len()
                        || !spec.starts_with(pre)
                        || !spec.ends_with(suf)
                    {
                        continue;
                    }
                    (pre.len(), &spec[pre.len()..spec.len() - suf.len()])
                }
            };
            if best.map_or(true, |(r, _, _)| rank > r) {
                best = Some((rank, star, subs));
            }
        }
        if let Some((_, star, subs)) = best {
            return subs
                .iter()
                .find_map(|(root, s)| resolve(root, &s.replacen('*', star, 1)));
        }
        let base = tc.base_url.as_deref()?;
        resolve(base, spec)
    }

    /// The exact module key that `rel`, read against `dir`, names when a file
    /// and a directory's index both fit it: `src/lib` for `src/lib.ts`, or
    /// `src/lib/index` when `rel` is written as a directory (`./lib/`, `.`,
    /// `..`). `None` when only one can be meant, or it isn't known which.
    pub(crate) fn ecma_pick(&self, dir: &str, rel: &str) -> Option<String> {
        if self.ecma_pairs.is_empty() {
            return None;
        }
        let path = join(dir, rel)?;
        // `join` drops a trailing slash, so look at `rel` itself.
        if matches!(rel.rsplit('/').next(), Some("" | "." | "..")) {
            // A directory has no extension to drop.
            return self
                .ecma_pairs
                .contains(&path)
                .then(|| format!("{path}/index"));
        }
        let key = module_key(&path);
        self.ecma_pairs.contains(key).then(|| key.to_string())
    }

    /// The config tsc would use for the importer: the nearest
    /// `tsconfig.json` / `jsconfig.json` at or above its directory if that
    /// project takes the file in (`files` / `include` / `exclude`), else
    /// the first project its `references` reach (breadth first) that does,
    /// as in a solution-style config. If none does, the nearest config.
    fn tsconfig_for(&self, importer: &str) -> Option<&TsConfig> {
        let nearest = self
            .tsconfigs
            .iter()
            .filter(|tc| tc.discoverable && is_within(dir_of(importer), &tc.dir))
            .max_by_key(|tc| (tc.dir.len(), tc.ts))?;
        if nearest.owns(importer) {
            return Some(nearest);
        }
        let mut queue = vec![nearest];
        let mut i = 0;
        while i < queue.len() && i < tsconfig::MAX_REFERENCED {
            let tc = queue[i];
            i += 1;
            if i > 1 && tc.owns(importer) {
                return Some(tc);
            }
            for r in &tc.references {
                if let Some(next) = self.tsconfigs.iter().find(|t| &t.path == r) {
                    if !queue.iter().any(|q| q.path == next.path) {
                        queue.push(next);
                    }
                }
            }
        }
        Some(nearest)
    }

    /// The library crate name of the package in `root` (its directory):
    /// `Some(None)` when its `Cargo.toml` was seen but names no package,
    /// `None` when no `Cargo.toml` there was seen at all.
    pub(crate) fn crate_name(&self, root: &str) -> Option<Option<&str>> {
        self.crates
            .iter()
            .find(|(dir, _)| dir == root)
            .map(|(_, name)| name.as_deref())
    }

    /// The exact Go import path of the package in `dir`, from the nearest
    /// `go.mod` at or above it.
    pub(crate) fn go_import_path(&self, dir: &str) -> Option<String> {
        let (root, module) = self
            .go_modules
            .iter()
            .filter(|(root, _)| is_within(dir, root))
            .max_by_key(|(root, _)| root.len())?;
        let rel = dir[root.len()..].trim_start_matches('/');
        Some(if rel.is_empty() {
            module.clone()
        } else {
            format!("{module}/{rel}")
        })
    }
}

/// `dir` is `root` or below it (both `/`-separated, `""` is the root).
fn is_within(dir: &str, root: &str) -> bool {
    root.is_empty()
        || dir == root
        || dir
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// A JavaScript-family path without its extension.
fn module_key(path: &str) -> &str {
    super::ecma::stem(path)
}

/// The module keys where a file wins over the index of the directory of the
/// same name, as `./lib` means `src/lib.ts` and not `src/lib/index.ts`.
/// Pairs whose winner is in doubt are left out, so either file still matches:
/// - `lib.mts`, `.cts`, `.mjs`, `.cjs`: `./lib` never names them;
/// - `lib.js` beside a TypeScript index: it depends on tsc's
///   `moduleResolution` which one is tried first.
fn ecma_pairs(files: &[SourceFile]) -> HashSet<String> {
    let is_ts = |path: &str| path.ends_with(".ts") || path.ends_with(".tsx");
    let is_js = |path: &str| path.ends_with(".js") || path.ends_with(".jsx");
    let ecma = || {
        files
            .iter()
            .map(|f| f.path)
            .filter(|path| super::ecma::is_ecma_path(path))
    };
    // Directories with an index, and whether it is a `.ts` / `.tsx` one.
    let mut indexed: HashMap<&str, bool> = HashMap::new();
    for path in ecma() {
        if let Some(dir) = module_key(path).strip_suffix("/index") {
            *indexed.entry(dir).or_default() |= is_ts(path);
        }
    }
    ecma()
        .filter_map(|path| {
            let key = module_key(path);
            let ts_index = *indexed.get(key)?;
            (is_ts(path) || (is_js(path) && !ts_index)).then(|| key.to_string())
        })
        .collect()
}

/// JSON with comments and trailing commas (what `tsc` accepts) to JSON.
pub(super) fn strip_jsonc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_str = false;
    let mut escaped = false;
    while let Some(c) = chars.next() {
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = ' ';
                for c in chars.by_ref() {
                    if prev == '*' && c == '/' {
                        break;
                    }
                    prev = c;
                }
                out.push(' ');
            }
            '}' | ']' => {
                let kept = out.trim_end().len();
                if out[..kept].ends_with(',') {
                    out.truncate(kept - 1);
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// The library crate name a `Cargo.toml` gives: `[lib] name`, else
/// `[package] name` with `-` read as `_`. A small line reader: enough for
/// the `name = "..."` keys Cargo writes, without a TOML dependency. `None`
/// when in doubt: a library name it can't read is never replaced by the
/// package's.
fn cargo_crate_name(text: &str) -> Option<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut section = None;
    let mut package = None;
    let mut lib = None;
    let mut open = None;
    for line in text.lines() {
        let inside = open.is_some();
        open = toml_open_string(line, open);
        if inside {
            continue;
        }
        let line = line.trim();
        if let Some(rest) = line.strip_prefix('[') {
            section = Some(rest.split(']').next().unwrap_or("").trim());
            continue;
        }
        match section {
            // `lib.name = "x"` or `lib = { name = "x" }`.
            None => {
                if let Some(rest) = line.strip_prefix("lib") {
                    if rest.trim_start().starts_with(['.', '=']) {
                        return None;
                    }
                }
            }
            Some("package") => package = toml_string_value(line, "name").or(package),
            Some("lib") => {
                let rest = line.strip_prefix("name").map(str::trim_start);
                if rest.is_some_and(|r| r.is_empty() || r.starts_with('=')) {
                    lib = Some(toml_string_value(line, "name")?);
                }
            }
            _ => {}
        }
    }
    if open.is_some() {
        return None;
    }
    let name = lib.or(package)?.replace('-', "_");
    super::is_ident(&name).then_some(name)
}

/// The multi-line string (`"""` or `'''`) still open after `line`, given
/// the one open before it.
fn toml_open_string(line: &str, mut open: Option<&'static str>) -> Option<&'static str> {
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        let escape = c == '\\';
        if let Some(delim) = open {
            if let Some(after) = rest.strip_prefix(delim) {
                // Up to two more quotes belong to the string.
                let quote = &delim[..1];
                let after = after.strip_prefix(quote).unwrap_or(after);
                rest = after.strip_prefix(quote).unwrap_or(after);
                open = None;
                continue;
            }
            rest = &rest[c.len_utf8()..];
            if escape && delim == "\"\"\"" {
                rest = skip_char(rest);
            }
            continue;
        }
        if c == '#' {
            break;
        }
        open = ["\"\"\"", "'''"].into_iter().find(|d| rest.starts_with(d));
        if let Some(delim) = open {
            rest = &rest[delim.len()..];
            continue;
        }
        rest = &rest[c.len_utf8()..];
        if c == '"' || c == '\'' {
            // A string on one line: go past its closing quote.
            while let Some(s) = rest.chars().next() {
                rest = &rest[s.len_utf8()..];
                if s == c {
                    break;
                }
                if s == '\\' && c == '"' {
                    rest = skip_char(rest);
                }
            }
        }
    }
    open
}

/// `s` without its first character.
fn skip_char(s: &str) -> &str {
    let mut chars = s.chars();
    chars.next();
    chars.as_str()
}

/// `key = "value"` (or `'value'`) on one line, with nothing but a comment
/// after it: the value.
fn toml_string_value(line: &str, key: &str) -> Option<String> {
    let rest = line.strip_prefix(key)?.trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let (value, after) = rest[1..].split_once(quote)?;
    let after = after.trim_start();
    let whole = after.is_empty() || after.starts_with('#');
    (whole && !value.contains('\\')).then(|| value.to_string())
}

/// The module path of a `go.mod`: `module path`, or a `module ( ... )`
/// block that holds one path.
fn go_module(text: &str) -> Option<String> {
    let mut lines = text
        .lines()
        .map(|line| line.split("//").next().unwrap_or("").trim())
        .filter(|line| !line.is_empty());
    while let Some(line) = lines.next() {
        let rest = line
            .strip_prefix("module")
            .filter(|r| r.starts_with(|c: char| c.is_whitespace() || "\"`(".contains(c)));
        let Some(rest) = rest else {
            // Another directive's block, whose lines are not directives.
            if line.ends_with('(') {
                lines.find(|line| line.starts_with(')'));
            }
            continue;
        };
        let rest = rest.trim();
        if rest != "(" {
            return go_path(rest);
        }
        let path = go_path(lines.next()?)?;
        return (lines.next()? == ")").then_some(path);
    }
    None
}

/// A Go module path, bare or between matching quotes.
fn go_path(s: &str) -> Option<String> {
    let path = match s.chars().next()? {
        q @ ('"' | '`') => s[1..].strip_suffix(q)?,
        _ => s,
    };
    let bad = |c: char| c.is_whitespace() || "\"`'\\()[]{},".contains(c);
    (!path.is_empty() && !path.contains(bad)).then(|| path.to_string())
}

#[cfg(test)]
#[path = "project_tests.rs"]
mod tests;

/// Generated manifests against a model that knows each true target, plus
/// truncated and garbage manifests. `extends`, `include` and `references`
/// are modelled in more depth in `tsconfig.rs`.
#[cfg(test)]
mod property_tests {
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};

    use proptest::{
        prelude::*,
        sample::{select, subsequence, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use serde_json::{json, Map, Value};

    use super::*;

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

    /// The behaviours one case reached.
    type Seen = BTreeSet<&'static str>;

    /// Run `check` on generated values, then require that at least one case
    /// in 40 reached each of `required`, so the test can't pass vacuously.
    fn run_counted<S: Strategy>(
        strategy: S,
        required: &[&str],
        check: impl Fn(S::Value, &mut Seen) -> Result<(), TestCaseError>,
    ) {
        let config = config();
        let least = (config.cases / 40).max(1);
        let counts = RefCell::new(BTreeMap::<&str, u32>::new());
        let result = TestRunner::new(config).run(&strategy, |value| {
            let mut seen = Seen::new();
            check(value, &mut seen)?;
            for what in seen {
                *counts.borrow_mut().entry(what).or_default() += 1;
            }
            Ok(())
        });
        if let Err(e) = result {
            panic!("{e}");
        }
        let counts = counts.into_inner();
        for what in required {
            let n = counts.get(what).copied().unwrap_or(0);
            assert!(n >= least, "{what}: {n} < {least}; all: {counts:?}");
        }
    }

    fn project<P: AsRef<str>, T: AsRef<str>>(files: &[(P, T)]) -> Project {
        let files: Vec<SourceFile> = files
            .iter()
            .map(|(path, text)| SourceFile {
                path: path.as_ref(),
                text: text.as_ref(),
            })
            .collect();
        Project::from_files(&files)
    }

    // ---- JSONC ------------------------------------------------------------

    /// Whitespace and comments tsc accepts between two tokens.
    const TRIVIA: [&str; 8] = [
        "",
        " ",
        "\r\n\t",
        "/**/",
        "/***/",
        "/* \", } // */",
        "// \" */ ]\n",
        "/*/ [ */ // {\n",
    ];

    /// Picks trivia and trailing commas from a generated list, repeated.
    struct Style<'a> {
        picks: &'a [Index],
        next: usize,
        trailing: bool,
    }

    impl<'a> Style<'a> {
        fn new(picks: &'a [Index]) -> Self {
            Style {
                picks,
                next: 0,
                trailing: false,
            }
        }

        fn pick(&mut self, n: usize) -> usize {
            self.next += 1;
            self.picks[self.next % self.picks.len()].index(n)
        }

        fn gap(&mut self, out: &mut String) {
            out.push_str(TRIVIA[self.pick(TRIVIA.len())]);
        }

        fn close(&mut self, empty: bool, close: char, out: &mut String) {
            if !empty && self.pick(2) == 1 {
                self.trailing = true;
                out.push(',');
                self.gap(out);
            }
            out.push(close);
        }

        /// `v` as JSONC. The last character closes `v` itself.
        fn render(&mut self, v: &Value, out: &mut String) {
            self.gap(out);
            match v {
                Value::Array(items) => {
                    out.push('[');
                    for (i, item) in items.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        self.render(item, out);
                        self.gap(out);
                    }
                    self.close(items.is_empty(), ']', out);
                }
                Value::Object(map) => {
                    out.push('{');
                    for (i, (key, item)) in map.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        self.gap(out);
                        out.push_str(&Value::from(key.as_str()).to_string());
                        self.gap(out);
                        out.push(':');
                        self.render(item, out);
                        self.gap(out);
                    }
                    self.close(map.is_empty(), '}', out);
                }
                leaf => out.push_str(&leaf.to_string()),
            }
        }
    }

    fn picks() -> impl Strategy<Value = Vec<Index>> {
        prop::collection::vec(any::<Index>(), 1..24)
    }

    fn jsonc(v: &Value, picks: &[Index]) -> String {
        let mut out = String::new();
        Style::new(picks).render(v, &mut out);
        out
    }

    fn json_text() -> impl Strategy<Value = String> {
        let piece = select(vec![
            "/", "*", ",", "]", "}", "\"", "\\", ":", "é", "\n", "//", "/*", "*/", "a",
        ]);
        prop::collection::vec(piece, 0..6).prop_map(|p| p.concat())
    }

    fn json_value() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            1 => Just(Value::Null),
            1 => any::<bool>().prop_map(Value::from),
            1 => any::<i64>().prop_map(Value::from),
            4 => json_text().prop_map(Value::from),
        ];
        leaf.prop_recursive(4, 32, 5, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..5).prop_map(Value::from),
                prop::collection::btree_map(json_text(), inner, 0..5)
                    .prop_map(|m| Value::Object(m.into_iter().collect::<Map<_, _>>())),
            ]
        })
    }

    #[test]
    fn strip_jsonc_keeps_meaning() {
        let required = ["trailing comma", "comment", "comment marker in a string"];
        run_counted((json_value(), picks()), &required, |(v, picks), seen| {
            let compact = v.to_string();
            let mut style = Style::new(&picks);
            let mut commented = String::new();
            style.render(&v, &mut commented);
            if style.trailing {
                seen.insert("trailing comma");
            }
            if compact.contains("//") || compact.contains("/*") {
                seen.insert("comment marker in a string");
            } else if commented.contains("//") || commented.contains("/*") {
                seen.insert("comment");
            }
            for text in [compact, format!("{v:#}"), commented] {
                let got: Option<Value> = serde_json::from_str(&strip_jsonc(&text)).ok();
                prop_assert_eq!(got.as_ref(), Some(&v), "{}", text);
            }
            Ok(())
        });
    }

    // ---- tsconfig ---------------------------------------------------------

    const SOURCES: [&str; 7] = [
        "lib.ts",
        "src/lib.ts",
        "src/util/index.ts",
        "shared/lib.ts",
        "types/a.ts",
        "app/src/lib.ts",
        "app/lib.tsx",
    ];
    const IMPORTERS: [&str; 3] = ["main.ts", "src/main.ts", "app/x/main.ts"];
    const SPECS: [&str; 16] = [
        "lib",
        "a",
        "util",
        "react",
        "src/lib",
        "types/a",
        "shared/lib.js",
        "@/lib",
        "@/lib.js",
        "@/util",
        "@/util/index",
        "@/util/lib",
        "@/nope",
        "@x/lib",
        "@x/lib-y",
        "@x/nope-y",
    ];

    type Paths = Vec<(&'static str, Vec<&'static str>)>;

    #[derive(Debug, Clone)]
    struct TsOptions {
        /// Extend `config/base.json`.
        extends: bool,
        base_url: Option<&'static str>,
        paths: Option<Paths>,
    }

    #[derive(Debug, Clone)]
    struct TsTree {
        sources: Vec<&'static str>,
        root: Option<TsOptions>,
        app: Option<TsOptions>,
        base: TsOptions,
    }

    /// Patterns in any order. `@x/*` and `@x/*-y` share a prefix: when both
    /// match, tsc takes the first in the file.
    fn ts_paths() -> impl Strategy<Value = Paths> {
        let patterns = subsequence(vec!["lib", "@/*", "@/util/*", "@x/*", "@x/*-y", "*"], 1..=6)
            .prop_shuffle();
        let subs = select(vec![
            "src/*",
            "./*",
            "../shared/*",
            "missing/*",
            "src/lib.ts",
        ]);
        patterns.prop_flat_map(move |patterns| {
            let n = patterns.len();
            prop::collection::vec(prop::collection::vec(subs.clone(), 1..4), n)
                .prop_map(move |subs| patterns.iter().copied().zip(subs).collect())
        })
    }

    fn ts_options(base_urls: Vec<&'static str>) -> impl Strategy<Value = TsOptions> {
        (
            any::<bool>(),
            prop::option::of(select(base_urls)),
            prop::option::of(ts_paths()),
        )
            .prop_map(|(extends, base_url, paths)| TsOptions {
                extends,
                base_url,
                paths,
            })
    }

    fn ts_tree() -> impl Strategy<Value = TsTree> {
        let nested = || vec![".", "src", "..", "../src"];
        (
            subsequence(SOURCES.to_vec(), 2..=SOURCES.len()),
            prop::option::weighted(0.9, ts_options(vec![".", "src", "./src/"])),
            prop::option::of(ts_options(nested())),
            ts_options(nested()),
        )
            .prop_map(|(sources, root, app, base)| TsTree {
                sources,
                root,
                app,
                base,
            })
    }

    impl TsOptions {
        fn json(&self, extends: &str) -> Value {
            let mut options = Map::new();
            if let Some(b) = self.base_url {
                options.insert("baseUrl".into(), b.into());
            }
            if let Some(paths) = &self.paths {
                let paths: Map<_, _> = paths
                    .iter()
                    .map(|(pattern, subs)| (pattern.to_string(), json!(subs)))
                    .collect();
                options.insert("paths".into(), paths.into());
            }
            let mut v = json!({ "compilerOptions": options });
            if self.extends && !extends.is_empty() {
                v["extends"] = extends.into();
            }
            v
        }
    }

    /// `rel` from `dir`; `None` above the repository.
    fn place(dir: &str, rel: &str) -> Option<String> {
        let mut at: Vec<&str> = Vec::new();
        for part in dir.split('/').chain(rel.split('/')) {
            if part == ".." {
                at.pop()?;
            } else if !part.is_empty() && part != "." {
                at.push(part);
            }
        }
        Some(at.join("/"))
    }

    impl TsTree {
        /// The configs, then the sources.
        fn files(&self, picks: &[Index]) -> Vec<(&'static str, String)> {
            let mut out = vec![("config/base.json", jsonc(&self.base.json(""), picks))];
            if let Some(c) = &self.root {
                out.push(("tsconfig.json", jsonc(&c.json("./config/base"), picks)));
            }
            if let Some(c) = &self.app {
                let text = jsonc(&c.json("../config/base.json"), picks);
                out.push(("app/tsconfig.json", text));
            }
            out.extend(self.sources.iter().map(|s| (*s, String::new())));
            out
        }

        /// The source file that `path` names, extension optional.
        fn source(&self, path: &str) -> Option<&'static str> {
            let bare = |p: &str| {
                let name = p.rsplit('/').next().unwrap_or(p);
                p[..p.len() - name.len()].to_string() + name.split('.').next().unwrap_or(name)
            };
            let path = bare(path);
            self.sources.iter().copied().find(|s| {
                let s = bare(s);
                s == path || s == format!("{path}/index")
            })
        }

        /// The file `spec` names in `importer`.
        fn target(&self, importer: &str, spec: &str, seen: &mut Seen) -> Option<&'static str> {
            let (dir, own) = match (&self.app, &self.root) {
                (Some(app), _) if importer.starts_with("app/") => ("app", app),
                (_, Some(root)) => ("", root),
                _ => return None,
            };
            let base = own.extends.then_some(("config", &self.base));
            let layers = || [Some((dir, own)), base].into_iter().flatten();
            // Each option comes whole from the first config that sets it.
            let base_url = layers()
                .find_map(|(dir, o)| Some((dir, o.base_url?)))
                .map(|(from, url)| (from, place(from, url).unwrap()));
            let paths = layers().find_map(|(dir, o)| Some((dir, o.paths.as_ref()?)));

            if let Some((from, paths)) = paths {
                let mut best: Option<(&str, String, &Vec<&str>)> = None;
                for (pattern, subs) in paths {
                    let Some((pre, post)) = pattern.split_once('*') else {
                        if *pattern == spec {
                            best = Some((pattern, String::new(), subs));
                            break;
                        }
                        continue;
                    };
                    let star = spec.strip_prefix(pre).and_then(|s| s.strip_suffix(post));
                    if let Some(star) = star {
                        // `@x/*-y` before `@x/*`: the order that sorting loses.
                        let tie = best.as_ref().is_some_and(|(b, ..)| b.len() == pre.len());
                        if tie && post.is_empty() {
                            seen.insert("first of one prefix");
                        }
                        if best.as_ref().map_or(true, |(b, ..)| b.len() < pre.len()) {
                            best = Some((pre, star.to_string(), subs));
                        }
                    }
                }
                if let Some((_, star, subs)) = best {
                    let root = base_url.as_ref().map_or(from, |(_, url)| url);
                    for (i, sub) in subs.iter().enumerate() {
                        let hit = place(root, &sub.replace('*', &star));
                        if let Some(file) = hit.and_then(|p| self.source(&p)) {
                            seen.insert("alias hit");
                            if from != dir {
                                seen.insert("inherited option");
                            }
                            if i > 0 {
                                seen.insert("later substitution");
                            }
                            return Some(file);
                        }
                    }
                    seen.insert("alias without a file");
                    if let Some((_, url)) = &base_url {
                        if self.source(&place(url, spec).unwrap()).is_some() {
                            seen.insert("alias hides baseUrl");
                        }
                    }
                    return None;
                }
            }
            let (from, url) = base_url?;
            let file = self.source(&place(&url, spec)?)?;
            seen.insert("baseUrl hit");
            if from != dir {
                seen.insert("inherited option");
            }
            Some(file)
        }
    }

    /// Every [`SPECS`] import in every one of [`IMPORTERS`].
    fn ts_answers(p: &Project) -> Vec<Option<String>> {
        let all = IMPORTERS.iter().flat_map(|i| SPECS.map(|s| (i, s)));
        all.map(|(i, s)| p.ts_resolve(i, s)).collect()
    }

    #[test]
    fn ts_resolve_matches_model() {
        let required = [
            "alias hit",
            "baseUrl hit",
            "inherited option",
            "later substitution",
            "alias without a file",
            "alias hides baseUrl",
            "first of one prefix",
        ];
        run_counted((ts_tree(), picks()), &required, |(tree, picks), seen| {
            let files = tree.files(&picks);
            let p = project(&files);
            for importer in IMPORTERS {
                for spec in SPECS {
                    let got = p.ts_resolve(importer, spec);
                    let file = got.as_ref().map(|g| tree.source(g).unwrap_or("no file"));
                    let want = tree.target(importer, spec, seen);
                    prop_assert_eq!(file, want, "{} in {}: {:?}", spec, importer, files);
                }
            }
            Ok(())
        });
    }

    // ---- Cargo.toml -------------------------------------------------------

    const CRATE_DIRS: [&str; 3] = ["", "crates/a", "crates/ab"];

    /// Text that names no crate, one table (or comment) each.
    const DECOYS: [&str; 6] = [
        "[[bin]]\nname = \"decoy\"\npath = \"src/main.rs\"\n",
        "[dependencies]\nname = \"1\"\nlib = { version = \"1\" }\n",
        "[package.metadata.x]\nname = 'decoy'\nlib.name = \"decoy\"\n",
        "# [lib]\n# name = \"decoy\" \"\"\"\n",
        "[package.metadata.y]\nq = '\"\"\"' # '''\nr = \"\\\"'''\"\n",
        "[lib.metadata]\nname = \"decoy\"\n",
    ];

    /// Multi-line strings that look like manifest lines.
    const DESCRIPTIONS: [&str; 4] = [
        "description = \"\"\"\nname = \"decoy\"\n[lib]\nname = \"decoy\"\n\"\"\"\n",
        "description = '''\n[lib]\nname = \"decoy\" \\'''\n",
        "description = \"\"\"a \\\"\"\"\n[lib]\nname = \"decoy\"\n\"\"\"\"\" # \"\"\"\n",
        "description = \"\"\"one line\"\"\"\n",
    ];

    #[derive(Debug, Clone)]
    struct Cargo {
        /// `None` for a virtual workspace.
        package: Option<&'static str>,
        lib: Option<&'static str>,
        description: Option<&'static str>,
        /// The order of `[package]`, `[lib]` and the decoys picked.
        order: Vec<usize>,
        /// Quote, line end, spacing and comment choices.
        single: bool,
        crlf: bool,
        tight: bool,
        comment: bool,
    }

    /// A rendered `Cargo.toml` and where its names end.
    struct CargoText {
        text: String,
        package_end: usize,
        /// The end of `name` and of its value in `[lib]`.
        lib_ends: Option<(usize, usize)>,
    }

    fn cargo() -> impl Strategy<Value = Cargo> {
        let blocks = subsequence((2..2 + DECOYS.len()).collect::<Vec<_>>(), 0..4);
        (
            prop::option::weighted(0.85, select(vec!["my-pkg", "core", "a_b"])),
            prop::option::of(select(vec!["fast", "my_lib"])),
            prop::option::of(select(DESCRIPTIONS.to_vec())),
            blocks.prop_flat_map(|b| Just([vec![0, 1], b].concat()).prop_shuffle()),
            any::<(bool, bool, bool, bool)>(),
        )
            .prop_map(
                |(package, lib, description, order, (single, crlf, tight, comment))| Cargo {
                    package,
                    lib,
                    description,
                    order,
                    single,
                    crlf,
                    tight,
                    comment,
                },
            )
    }

    impl Cargo {
        fn name(&self) -> Option<String> {
            let package = self.package?;
            Some(self.lib.unwrap_or(package).replace('-', "_"))
        }

        fn render(&self) -> CargoText {
            let quote = if self.single { '\'' } else { '"' };
            let eq = if self.tight { "=" } else { " = " };
            let eol = if self.crlf { "\r\n" } else { "\n" };
            let after = if self.comment { " # \"it's\"" } else { "" };
            let mut out = CargoText {
                text: String::new(),
                package_end: 0,
                lib_ends: None,
            };
            let push = |text: &mut String, s: &str| text.push_str(&s.replace('\n', eol));
            if self.package.is_none() {
                push(&mut out.text, "[workspace]\nmembers = [\"crates/*\"]\n");
                return out;
            }
            let text = &mut out.text;
            // `name = "value"`: where the key and the value end.
            let name = |text: &mut String, value: &str| {
                text.push_str("name");
                let key = text.len();
                text.push_str(&format!("{eq}{quote}{value}{quote}"));
                let end = text.len();
                push(text, &format!("{after}\n"));
                (key, end)
            };
            for block in &self.order {
                match block {
                    0 => {
                        push(text, "[package]\n");
                        // Half of the time before the name.
                        if self.tight {
                            push(text, self.description.unwrap_or(""));
                        }
                        out.package_end = name(text, self.package.unwrap_or("")).1;
                        push(text, "version = \"0.1.0\"\n");
                        if !self.tight {
                            push(text, self.description.unwrap_or(""));
                        }
                    }
                    1 => {
                        push(text, &format!("[lib]{after}\npath = \"src/lib.rs\"\n"));
                        out.lib_ends = self.lib.map(|lib| name(text, lib));
                    }
                    decoy => push(text, DECOYS[decoy - 2]),
                }
            }
            out
        }
    }

    // ---- go.mod -----------------------------------------------------------

    const GO_ROOTS: [(&str, &str); 3] = [
        ("", "example.com/m"),
        ("tools", "example.com/tools"),
        ("tools/gen", "example.org/gen/v2"),
    ];
    const GO_DIRS: [&str; 8] = [
        "",
        "internal/util",
        "tools",
        "tools/x",
        "tools/gen",
        "tools/gen/deep/er",
        "toolsx",
        "tools/genx",
    ];

    /// Before and after the module path.
    const GO_FORMS: [(&str, &str); 7] = [
        ("module ", "\n"),
        ("// module decoy\n\nmodule\t", " // trailing\n"),
        ("module \"", "\"\n"),
        ("module `", "` // \"c\"\n"),
        ("module (\n\t", "\n)\n"),
        ("module( // c\n\n\t// d\n\t\"", "\" // e\n\n)\n"),
        ("require (\n\tmodule v1.0.0\n)\nmodule ", "\n"),
    ];

    /// The forms with nothing to close after the path.
    const GO_BARE: [usize; 3] = [0, 1, 6];

    #[derive(Debug, Clone)]
    struct GoMod {
        form: usize,
        crlf: bool,
    }

    fn go_mod() -> impl Strategy<Value = GoMod> {
        (0..GO_FORMS.len(), any::<bool>()).prop_map(|(form, crlf)| GoMod { form, crlf })
    }

    impl GoMod {
        /// The file, and where the module path starts.
        fn render(&self, module: &str) -> (String, usize) {
            let eol = if self.crlf { "\r\n" } else { "\n" };
            let (before, after) = GO_FORMS[self.form];
            let before = before.replace('\n', eol);
            let rest = format!("{after}\ngo 1.22\n\nrequire example.com/decoy v1.0.0\n");
            let text = format!("{before}{module}{}", rest.replace('\n', eol));
            (text, before.len())
        }
    }

    #[test]
    fn cargo_and_go_match_model() {
        let trees = (
            prop::array::uniform3(prop::option::weighted(0.7, cargo())),
            prop::array::uniform3(prop::option::weighted(0.7, go_mod())),
        );
        let required = [
            "lib name over package name",
            "package name",
            "virtual workspace",
            "multi-line decoy",
            "nested go.mod",
            "no go.mod",
        ];
        run_counted(trees, &required, |(cargos, gos), seen| {
            let at = |dir: &str, name: &str| place(dir, name).unwrap();
            let mut files = Vec::new();
            for (dir, c) in CRATE_DIRS.iter().zip(&cargos) {
                files.extend(c.as_ref().map(|c| (at(dir, "Cargo.toml"), c.render().text)));
            }
            for ((dir, module), g) in GO_ROOTS.iter().zip(&gos) {
                files.extend(g.as_ref().map(|g| (at(dir, "go.mod"), g.render(module).0)));
            }
            let p = project(&files);

            for (dir, c) in CRATE_DIRS.iter().zip(&cargos) {
                let want = c.as_ref().map(Cargo::name);
                let got = p.crate_name(dir).map(|n| n.map(str::to_string));
                prop_assert_eq!(got, want, "{}: {:?}", dir, files);
                let Some(c) = c else { continue };
                seen.insert(match (c.package, c.lib) {
                    (None, _) => "virtual workspace",
                    (_, Some(_)) => "lib name over package name",
                    _ => "package name",
                });
                if c.package.is_some() && c.description.is_some_and(|d| d.contains("decoy")) {
                    seen.insert("multi-line decoy");
                }
            }
            prop_assert_eq!(p.crate_name("crates"), None);

            for dir in GO_DIRS {
                // The deepest root that holds `dir` comes last.
                let mut want = None;
                for ((root, module), g) in GO_ROOTS.iter().zip(&gos) {
                    let below = format!("{dir}/");
                    let rest = match *root {
                        "" => Some(below.as_str()),
                        root => below.strip_prefix(&format!("{root}/")),
                    };
                    if let (Some(rest), Some(_)) = (rest, g) {
                        let path = format!("{module}/{rest}");
                        want = Some(path.trim_end_matches('/').to_string());
                        if !root.is_empty() {
                            seen.insert("nested go.mod");
                        }
                    }
                }
                if want.is_none() {
                    seen.insert("no go.mod");
                }
                prop_assert_eq!(p.go_import_path(dir), want, "{}: {:?}", dir, files);
            }
            Ok(())
        });
    }

    // ---- Broken manifests -------------------------------------------------

    #[test]
    fn broken_manifests_are_ignored() {
        let cases = (
            (ts_tree(), picks(), any::<Index>()),
            cargo(),
            go_mod(),
            any::<Index>(),
        );
        let required = [
            "truncated tsconfig ignored",
            "truncated Cargo.toml ignored",
            "truncated Cargo.toml still named",
            "truncated go.mod ignored",
        ];
        run_counted(cases, &required, |(ts, cargo, go, cut), seen| {
            // A config cut before its last `}` is as good as absent.
            let (tree, picks, which) = ts;
            let mut files = tree.files(&picks);
            let intact = ts_answers(&project(&files));
            let which = which.index(files.len() - tree.sources.len());
            let end = cut.index(files[which].1.len());
            files[which].1.truncate(end);
            let broken = ts_answers(&project(&files));
            let (path, text) = files.remove(which);
            prop_assert_eq!(&broken, &ts_answers(&project(&files)), "{}: {}", path, text);
            if broken != intact {
                seen.insert("truncated tsconfig ignored");
            }

            // A crate name is a whole one, and never the package's when the
            // library names itself.
            let whole = cargo.render();
            let end = cut.index(whole.text.len() + 1);
            let text = &whole.text[..end];
            let got = cargo_crate_name(text);
            if let Some(got) = &got {
                let ok = match (whole.lib_ends, cargo.lib) {
                    (Some((key, _)), _) if end < key => None,
                    (Some((_, value)), Some(lib)) => Some(got == lib && end >= value),
                    _ => None,
                };
                let package = cargo.package.unwrap_or("").replace('-', "_");
                let ok = ok.unwrap_or(*got == package && end >= whole.package_end);
                prop_assert!(ok, "{:?} from {:?}", got, text);
                if end < whole.text.len() {
                    seen.insert("truncated Cargo.toml still named");
                }
            } else if cargo.name().is_some() {
                seen.insert("truncated Cargo.toml ignored");
            }

            // An unquoted module path cut in the middle is a valid go.mod.
            let module = GO_ROOTS[2].1;
            let (whole, start) = go.render(module);
            let end = cut.index(whole.len() + 1);
            let got = go_module(&whole[..end]);
            if let Some(got) = &got {
                let cut_path =
                    GO_BARE.contains(&go.form) && (start + 1..start + module.len()).contains(&end);
                let want = if cut_path { &whole[start..end] } else { module };
                prop_assert_eq!(got, want, "{:?}", &whole[..end]);
            } else {
                seen.insert("truncated go.mod ignored");
            }
            Ok(())
        });
    }

    /// Rings of configs, longer than the `extends` depth limit too.
    #[test]
    fn cycles_end() {
        for n in 1..=20 {
            let next = |i: usize| (i + 1) % n;
            // An `extends` ring: tsc rejects every config on it.
            let mut files = Vec::new();
            for i in 0..n {
                let v = json!({
                    "extends": format!("../p{}/tsconfig.json", next(i)),
                    "compilerOptions": { "baseUrl": ".", "paths": { "@lib": ["./lib.ts"] } },
                });
                files.push((format!("p{i}/tsconfig.json"), v.to_string()));
                files.push((format!("p{i}/lib.ts"), String::new()));
            }
            let p = project(&files);
            for i in 0..n {
                for spec in ["lib", "@lib"] {
                    let got = p.ts_resolve(&format!("p{i}/main.ts"), spec);
                    assert_eq!(got, None, "{spec} from {i} of {n}");
                }
            }

            // A `references` ring: the config that owns the importer gives
            // the alias, else the nearest one does.
            for owner in (0..n).map(Some).chain([None]) {
                let mut files = Vec::new();
                for i in 0..n {
                    let mut v = json!({
                        "files": [],
                        "references": [{ "path": format!("../p{}", next(i)) }],
                        "compilerOptions": { "paths": { "@lib": ["./lib.ts"] } },
                    });
                    if owner == Some(i) {
                        v["include"] = json!(["../p0/src"]);
                    }
                    files.push((format!("p{i}/tsconfig.json"), v.to_string()));
                    files.push((format!("p{i}/lib.ts"), String::new()));
                }
                let got = project(&files).ts_resolve("p0/src/main.ts", "@lib");
                let want = format!("p{}/lib.ts", owner.unwrap_or(0));
                assert_eq!(got, Some(want), "owner {owner:?} of {n}");
            }
        }
    }

    /// Where to cut a manifest, and what to put where.
    type Damage = (Option<Index>, Vec<(Index, String)>);

    fn damage() -> impl Strategy<Value = Damage> {
        (
            prop::option::weighted(0.3, any::<Index>()),
            prop::collection::vec((any::<Index>(), garbage(1..6)), 0..4),
        )
    }

    fn garbage(len: std::ops::Range<usize>) -> impl Strategy<Value = String> {
        let chars = "{}[],:\"'\\/*#=()é\u{feff}\n\r` ".chars();
        prop::collection::vec(select(chars.collect::<Vec<_>>()), len).prop_map(String::from_iter)
    }

    fn apply((cut, inserts): &Damage, text: &str) -> String {
        let mut chars: Vec<char> = text.chars().collect();
        if let Some(cut) = cut {
            chars.truncate(cut.index(chars.len() + 1));
        }
        for (at, garbage) in inserts {
            let at = at.index(chars.len() + 1);
            chars.splice(at..at, garbage.chars());
        }
        chars.into_iter().collect()
    }

    #[test]
    fn garbage_never_panics() {
        let cases = (
            (ts_tree(), picks(), cargo(), go_mod()),
            prop::array::uniform3(damage()),
            garbage(0..40),
        );
        let required = ["tsconfig resolves", "crate named", "module named"];
        run_counted(cases, &required, |(manifests, hurt, junk), seen| {
            let (tree, picks, cargo, go) = manifests;
            let mut files: Vec<(String, String)> = tree
                .files(&picks)
                .into_iter()
                .map(|(path, text)| (path.to_string(), text))
                .collect();
            for (path, text) in &mut files {
                if path.ends_with(".json") {
                    *text = apply(&hurt[0], text);
                }
            }
            let go = go.render(GO_ROOTS[0].1).0;
            files.push(("Cargo.toml".into(), apply(&hurt[1], &cargo.render().text)));
            files.push(("go.mod".into(), apply(&hurt[2], &go)));
            for name in ["tsconfig.json", "Cargo.toml", "go.mod"] {
                files.push((format!("é/{name}"), junk.clone()));
            }
            for (path, text) in &files {
                strip_jsonc(text);
                linked_configs(path, text);
                cargo_crate_name(text);
                go_module(text);
            }
            let p = project(&files);
            let specs = [
                "lib", "@/lib", "@/é", "é", "@x/-y", "@x/é-y", "@x/", "", "*", "../é",
            ];
            for importer in ["main.ts", "app/x/main.ts", "é/ü/main.ts", "é.ts", ""] {
                if specs.iter().any(|s| p.ts_resolve(importer, s).is_some()) {
                    seen.insert("tsconfig resolves");
                }
            }
            for dir in ["", "é", "é/ü", "éa", "tools"] {
                if p.crate_name(dir).flatten().is_some() {
                    seen.insert("crate named");
                }
                if p.go_import_path(dir).is_some() {
                    seen.insert("module named");
                }
            }
            Ok(())
        });
    }

    // ---- Regressions ------------------------------------------------------

    /// tsc never tries `baseUrl` for a specifier that matches a `paths`
    /// pattern, even if none of its substitutions exists.
    #[test]
    fn matched_alias_hides_base_url() {
        let config = r#"{"compilerOptions": {"baseUrl": "src", "paths": {"*": ["types/*"]}}}"#;
        let p = project(&[("tsconfig.json", config), ("src/lib.ts", "")]);
        assert_eq!(p.ts_resolve("main.ts", "lib"), None);
    }

    #[test]
    fn cargo_name_regressions() {
        // What follows `[package] name = "p"`, and the crate name.
        for (rest, want) in [
            // Lines of a multi-line string are not keys or tables.
            ("d = \"\"\"\nname = \"x\"\n\"\"\"\n", Some("p")),
            ("d = '''\n[lib]\nname = \"x\"\n'''\n", Some("p")),
            ("d = \"\"\"\n", None),
            // A library name that can't be read is not the package's name.
            ("[lib]\nname", None),
            ("[lib]\nname = \"li", None),
            ("[lib]\nname = \"l\\u0069b\"\n", None),
            ("[lib]\nname = \"\"\"lib\"\"\"\n", None),
            // Another key that starts with `name`.
            ("[lib]\nnames = 1\n", Some("p")),
        ] {
            let text = format!("[package]\nname = \"p\"\n{rest}");
            assert_eq!(cargo_crate_name(&text).as_deref(), want, "{text}");
        }
        // What comes before it.
        for (first, want) in [
            ("lib.name = \"l\"\n", None),
            ("lib = { name = \"l\" }\n", None),
            ("\u{feff}[lib]\nname = \"l\"\n", Some("l")),
        ] {
            let text = format!("{first}[package]\nname = \"p\"\n");
            assert_eq!(cargo_crate_name(&text).as_deref(), want, "{text}");
        }
    }

    #[test]
    fn go_module_regressions() {
        for (text, want) in [
            ("module \"a/b", None),
            ("module a/b\"\n", None),
            ("module \"a/b`\n", None),
            ("module (\n\ta/b\n)\n", Some("a/b")),
            ("module (\n\t\"a/b\" // c\n)\n", Some("a/b")),
            ("module (\n\ta/b\n", None),
            ("module (\n\ta/b\n\tc/d\n)\n", None),
            ("module (\n)\n", None),
            ("module ( a/b )\n", None),
            ("require (\n\tmodule v1.0.0\n)\nmodule a/b\n", Some("a/b")),
        ] {
            assert_eq!(go_module(text).as_deref(), want, "{text}");
        }
    }
}
