//! The safety net for files the map can't scan (a syntax error, TypeScript the
//! grammar lacks, too large, not UTF-8): such a file may use anything it names.
//! Without this it has no dependencies, and a test that reaches changed code
//! only through it is left out in silence.
//!
//! What it names is read off its text:
//!
//! - TypeScript, JavaScript and Go: every string it could be importing, resolved
//!   like any import and used as a whole (the graph's `link`).
//! - Python, Rust and Java: every word. Each top-level symbol of that name,
//!   in any file of the language, is a dependency.
//! - Go: every word too, but only for the symbols of the file's own directory
//!   and of the packages it imports: Go code reaches no other by name.
//! - Python, Rust and Java: every file a word names (`utils.py`, a package's
//!   directory, a crate), as a whole.
//!
//! A file whose text can't be read at all depends on every file of its
//! language.
//!
//! The other direction needs nothing here: a file that imports an unscanned
//! one, or sees its names without importing (Go and Java packages,
//! `conftest.py`), already depends on the whole of it.

use super::{FileRec, Repo};
use crate::Language;
use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::path::Path;

/// Text past this is not read: the file depends on everything.
const MAX_TEXT_BYTES: u64 = 16 * 1024 * 1024;
/// No import specifier is longer.
const MAX_SPEC: usize = 512;

/// What an unscanned file's text says it may use.
#[derive(Debug, Default)]
pub(crate) struct Guess {
    /// Strings it may import (TypeScript, JavaScript, Go).
    pub specs: BTreeSet<String>,
    /// Those of [`specs`](Self::specs) written after `from`, `import` or
    /// `require`: only these are imports nobody can resolve when unknown.
    pub imports: BTreeSet<String>,
    /// Every identifier-shaped word (Go, Python, Rust, Java).
    pub words: BTreeSet<String>,
    /// The text could not be read.
    pub everything: bool,
}

/// TypeScript and JavaScript files import each other; other languages only
/// their own.
fn family(lang: Language) -> Language {
    match lang {
        Language::Tsx | Language::JavaScript => Language::TypeScript,
        l => l,
    }
}

pub(super) fn guess(root: &Path, path: &str, lang: Language) -> Guess {
    let Some(text) = read(&root.join(path)) else {
        return Guess {
            everything: true,
            ..Guess::default()
        };
    };
    let mut g = Guess::default();
    let ecma = family(lang) == Language::TypeScript;
    if ecma || lang == Language::Go {
        (g.specs, g.imports) = specs(&text);
    }
    if !ecma {
        g.words = text
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|w| !w.is_empty() && *w != "_")
            .map(str::to_string)
            .collect();
    }
    g
}

fn read(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_TEXT_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_TEXT_BYTES).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// Every run of text that follows a quote, up to the next quote, blank or `;`,
/// and every bare `./` or `../` word. No tokenizing: a syntax error or an
/// apostrophe in a comment must not hide the imports after it. The second set
/// holds the strings in an import's place.
fn specs(text: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let quote = |c: char| matches!(c, '"' | '\'' | '`');
    let end = |c: char| quote(c) || c.is_whitespace() || c == ';';
    let fits = |s: &str| !s.is_empty() && s.len() <= MAX_SPEC && !s.contains('\0');
    let (mut out, mut imports) = (BTreeSet::new(), BTreeSet::new());
    for (i, _) in text.match_indices(quote) {
        let rest = &text[i + 1..];
        let spec = &rest[..rest.find(end).unwrap_or(rest.len())];
        if !fits(spec) {
            continue;
        }
        let before = text[..i].trim_end_matches(|c: char| c.is_whitespace() || c == '(');
        if ["from", "import", "require"]
            .iter()
            .any(|k| before.ends_with(k))
        {
            imports.insert(spec.to_string());
        }
        out.insert(spec.to_string());
    }
    for word in text.split(end) {
        if (word.starts_with("./") || word.starts_with("../")) && fits(word) {
            out.insert(word.to_string());
        }
    }
    (out, imports)
}

/// A file and, if its name alone says too little, its directory.
type Named<'a> = (u32, Option<&'a str>);

/// The names a word of an unscanned file may refer to.
#[derive(Default)]
pub(super) struct Index<'a> {
    /// `(family, symbol or class name)` -> the symbols of that name.
    symbols: HashMap<(Language, &'a str), Vec<(u32, &'a str)>>,
    /// `(family, file, directory or crate name)` -> the files of that name,
    /// with the directory that has to be named or near too, if any.
    files: HashMap<(Language, String), Vec<Named<'a>>>,
    all: HashMap<Language, Vec<u32>>,
    /// The path of each file.
    paths: Vec<&'a str>,
}

/// What one unscanned file depends on by name.
pub(super) struct Matches<'a> {
    pub symbols: Vec<(u32, &'a str)>,
    /// Files used as a whole.
    pub files: Vec<u32>,
}

impl<'a> Index<'a> {
    pub(super) fn new(files: &'a [FileRec], repo: &Repo) -> Index<'a> {
        let mut index = Index {
            paths: files.iter().map(|f| f.path.as_str()).collect(),
            ..Index::default()
        };
        for (i, f) in files.iter().enumerate() {
            let (i, lang) = (i as u32, family(f.lang));
            index.all.entry(lang).or_default().push(i);
            if lang == Language::TypeScript {
                continue;
            }
            for s in f.scan.iter().flat_map(|s| &s.symbols) {
                // `Class.method` is reached through its class's name.
                let name = s.name.split('.').next().unwrap_or(&s.name);
                index
                    .symbols
                    .entry((lang, name))
                    .or_default()
                    .push((i, s.name.as_str()));
            }
            // A Go import names a directory, which its path already resolves.
            if lang != Language::Go {
                for (name, dir) in file_names(&f.path, repo) {
                    index.files.entry((lang, name)).or_default().push((i, dir));
                }
            }
        }
        index
    }

    /// What `from`, unscanned, depends on by name; `loads` holds the files
    /// its imports resolve to, sorted.
    pub(super) fn matches(&self, from: &FileRec, g: &Guess, loads: &[u32]) -> Matches<'a> {
        let lang = family(from.lang);
        let dir = |path: &'a str| path.rsplit_once('/').map_or("", |p| p.0);
        let own = from.path.rsplit_once('/').map_or("", |p| p.0);
        let near = |&&(file, _): &&(u32, &str)| {
            lang != Language::Go
                || loads.binary_search(&file).is_ok()
                || self.paths.get(file as usize).is_some_and(|p| dir(p) == own)
        };
        let mut out = Matches {
            symbols: Vec::new(),
            files: Vec::new(),
        };
        if g.everything {
            out.files = self.all.get(&lang).cloned().unwrap_or_default();
            return out;
        }
        for word in &g.words {
            out.symbols.extend(
                self.symbols
                    .get(&(lang, word.as_str()))
                    .into_iter()
                    .flatten()
                    .filter(near),
            );
            for &(file, parent) in self.files.get(&(lang, word.clone())).into_iter().flatten() {
                // `const.py` is in every package: its stem alone says little.
                // An import names its directory, or starts from one above or
                // below it (`.const`, `..const`).
                if parent.map_or(true, |p| {
                    g.words.contains(p.rsplit('/').next().unwrap_or(p))
                        || within(p, own)
                        || within(own, p)
                }) {
                    out.files.push(file);
                }
            }
        }
        out.files.sort_unstable();
        out.files.dedup();
        out
    }
}

/// Whether `dir` is `top` or below it.
fn within(dir: &str, top: &str) -> bool {
    dir.strip_prefix(top)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The names code may import `path` by, each with the directory that must be
/// named or near too: the file's stem in its directory; for a package or
/// crate's entry file, the directory or crate name alone.
fn file_names<'a>(path: &'a str, repo: &Repo) -> Vec<(String, Option<&'a str>)> {
    let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = file.split('.').next().unwrap_or(file);
    if !matches!(stem, "__init__" | "mod" | "lib" | "main") {
        // A file at the root has no directory to name.
        return vec![(stem.to_string(), Some(dir).filter(|d| !d.is_empty()))];
    }
    let mut out: Vec<(String, Option<&str>)> = Vec::new();
    out.extend(
        dir.rsplit('/')
            .next()
            .filter(|n| !n.is_empty())
            .map(|n| (n.to_string(), None)),
    );
    let crate_dir = dir.strip_suffix("src").map(|d| d.trim_end_matches('/'));
    out.extend(
        repo.cargo_crates
            .iter()
            .filter(|(_, d)| Some(d.as_str()) == crate_dir)
            .map(|(name, _)| (name.replace('-', "_"), None)),
    );
    out
}
