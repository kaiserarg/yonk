use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::checks::MAX_FILE_BYTES;
use crate::parse::parse_entities;
use crate::{Entity, EntityKind, Language};

const MAX_THREADS: usize = 16;
const THREAD_STACK_BYTES: usize = 8 * 1024 * 1024;

/// Python's keywords, which name nothing.
const KEYWORDS: [&str; 35] = [
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

/// Words that start a block: they decide when the lines in it run.
const HEADS: [&str; 12] = [
    "if", "elif", "else", "try", "except", "finally", "with", "for", "while", "match", "case",
    "async",
];

/// Words that silence `shape_python` in any Python file of the merge,
/// whatever else is in it. One file with each is enough.
const GLOBAL_WORDS: [&str; 9] = [
    "setattr",
    "__setattr__",
    "__dict__",
    "__class__",
    "vars",
    "exec",
    "eval",
    "locals",
    "globals",
];

/// Too many classes have it to look at every file that does.
const INIT: &str = "__init__";

/// Distributions imported under another name, as in `checks::py_deps`.
const IMPORT_NAMES: [(&str, &str); 3] = [
    ("pillow", "PIL"),
    ("pyyaml", "yaml"),
    ("scikit_learn", "sklearn"),
];

/// A path that either side changed: its text in the merge base, on the
/// target and on the pull request, `""` where it does not exist.
#[derive(Debug, Clone, Copy)]
pub(super) struct Changed<'a> {
    pub(super) path: &'a str,
    pub(super) ancestor: &'a str,
    pub(super) base: &'a str,
    pub(super) head: &'a str,
}

impl<'a> Changed<'a> {
    /// The last part of the name a Python file is imported by.
    fn module(&self) -> Option<&'a str> {
        is_python(self.path).then(|| module_name(self.path))
    }

    /// Whether it may be left out: only the target changed it.
    fn candidate(&self) -> bool {
        self.head == self.ancestor && self.base != self.ancestor && is_python(self.path)
    }
}

fn is_python(path: &str) -> bool {
    Language::from_path(Path::new(path)) == Some(Language::Python)
}

/// The words of `text`, split as `checks` does to see whether a text
/// mentions a name.
fn all_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|w| !w.is_empty())
}

/// Those that may be a name.
fn words(text: &str) -> impl Iterator<Item = &str> {
    all_words(text).filter(|w| !w.starts_with(|c: char| c.is_ascii_digit()) && !is_keyword(w))
}

fn is_keyword(word: &str) -> bool {
    KEYWORDS.binary_search(&word).is_ok()
}

/// What one side did to a file.
#[derive(Debug, Default)]
struct Touched {
    /// The parts of the name of each definition it added, removed or
    /// changed, but for the body of a function: `K` and `run` of `K.run`.
    definitions: Vec<Vec<String>>,
    /// Other names it may have unbound.
    loose: Vec<String>,
    /// What a deleted file was imported by.
    module: Vec<String>,
    /// It made a function async.
    made_async: bool,
}

/// What [`relevant`] knows of one file.
#[derive(Debug, Default)]
struct Info<'a> {
    /// The words of its path and of all its versions.
    words: Vec<&'a str>,
    on_base: Touched,
    on_head: Touched,
    /// Names with what each stands on: a class with its bases, and an
    /// import's alias with the name it hides.
    above: Vec<(&'a str, Vec<&'a str>)>,
    /// Some check may ask for it, whatever the pull request is about.
    always: bool,
    /// Its version on the target defines an `__init__`.
    has_init: bool,
    /// The [`GLOBAL_WORDS`] of its version on the target.
    global: Vec<&'static str>,
}

/// Whether each of `files` has to be checked, in order. `files` are all
/// changed paths with text, also those left in conflict.
pub(super) fn relevant(files: &[Changed]) -> Vec<bool> {
    let keep_all = || vec![true; files.len()];
    if !files.iter().any(Changed::candidate) {
        return keep_all();
    }
    // On any failure, every file is checked.
    let Some(infos) = infos(files) else {
        return keep_all();
    };
    let all = || files.iter().zip(&infos);
    let of_pr = || all().filter(|(f, _)| f.head != f.ancestor);

    // From a name to what it stands on, and back.
    let mut above: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut below: HashMap<&str, Vec<&str>> = HashMap::new();
    for (name, bases) in infos.iter().flat_map(|i| &i.above) {
        above.entry(name).or_default().extend(bases);
        for base in bases {
            below.entry(base).or_default().push(name);
        }
    }

    // What the pull request talks about.
    let code = of_pr().filter(|(f, _)| !is_prose(f.path));
    let mut about: HashSet<&str> = code.flat_map(|(_, i)| i.words.iter().copied()).collect();
    close(&mut about, &above);

    // Which files have a change that concerns it, and the names.
    let mut concerns: HashSet<&str> = HashSet::new();
    let mut homes: Vec<&Changed> = Vec::new();
    let mut callers_of_async: HashSet<&str> = HashSet::new();
    for (f, info) in all() {
        let mut found: Vec<&str> = Vec::new();
        for (touched, by_pr) in [(&info.on_head, true), (&info.on_base, false)] {
            let known = |w: &&String| by_pr || about.contains(w.as_str());
            // The names of a deleted module may be in another one now.
            let gone = touched.module.iter().any(|w| known(&w));
            let start = found.len();
            for parts in &touched.definitions {
                if gone || parts.iter().filter(|p| *p != INIT).any(|p| known(&p)) {
                    found.extend(parts.iter().map(String::as_str));
                }
            }
            let loose = touched.loose.iter().chain(&touched.module);
            found.extend(loose.filter(known).map(String::as_str));
            if touched.made_async && found.len() > start {
                callers_of_async.extend(&info.words);
            }
        }
        if f.head != f.ancestor || !found.is_empty() {
            homes.push(f);
        }
        concerns.extend(found.into_iter().filter(|w| *w != INIT));
    }
    let init_touched = infos.iter().any(|i| {
        let touched = i.on_head.definitions.iter().chain(&i.on_base.definitions);
        touched.flatten().any(|p| p == INIT)
    });
    // One file that still has an `__init__` tells the checks that the name
    // is not gone. Without one, every mention of it counts.
    let init_witness = all().position(|(f, i)| f.candidate() && i.has_init);
    if init_touched && init_witness.is_none() {
        concerns.insert(INIT);
    }
    close(&mut concerns, &below);

    // The classes those of the concerns, and of the pull request, are
    // based on: they have to be found for the checks to read a class.
    let mut bases: HashSet<&str> = HashSet::new();
    let mut from: Vec<&str> = concerns.iter().copied().collect();
    from.extend(of_pr().flat_map(|(_, i)| i.above.iter().map(|(name, _)| *name)));
    while let Some(name) = from.pop() {
        for &base in above.get(name).into_iter().flatten() {
            if bases.insert(base) {
                from.push(base);
            }
        }
    }
    let has_base = |i: &Info| i.above.iter().any(|(name, _)| bases.contains(name));

    let mut stems: HashSet<&str> = homes.iter().filter_map(|f| f.module()).collect();
    stems.extend(
        all()
            .filter(|(_, i)| has_base(i))
            .filter_map(|(f, _)| f.module()),
    );

    // Two migrations of one directory, or an Alembic revision anywhere.
    let added = || of_pr().filter(|(f, _)| f.ancestor.is_empty() && is_python(f.path));
    let dirs: HashSet<&str> = added().map(|(f, _)| dir(f.path)).collect();
    let revision = "down_revision";
    let revisions = added().any(|(f, _)| f.head.contains(revision));
    // Files of other kinds name files by their path, and see where one
    // went by its text.
    let names_paths = of_pr().any(|(f, _)| !is_python(f.path) && !is_prose(f.path));

    let mut keep: Vec<bool> = all()
        .map(|(f, i)| {
            !f.candidate()
                || i.always
                || i.words.iter().any(|w| concerns.contains(w))
                || has_base(i)
                || stems.contains(module_name(f.path))
                || dirs.contains(dir(f.path))
                || (revisions && [f.ancestor, f.base].iter().any(|t| t.contains(revision)))
                || (names_paths && (f.ancestor.is_empty() || f.base.is_empty()))
                || (!callers_of_async.is_empty()
                    && async_defs(f.base)
                        .chain(async_defs(f.ancestor))
                        .any(|name| callers_of_async.contains(name)))
        })
        .collect();

    // One file is enough for each of these.
    let mut also = |at: Option<usize>| {
        if let Some(slot) = at.and_then(|at| keep.get_mut(at)) {
            *slot = true;
        }
    };
    also(init_witness);
    for word in GLOBAL_WORDS {
        also(all().position(|(f, i)| f.candidate() && i.global.contains(&word)));
    }
    // Whether a package a module was deleted from still has a file.
    let mut packages: HashSet<&str> = HashSet::new();
    for f in homes
        .iter()
        .filter(|f| f.base.is_empty() || f.head.is_empty())
    {
        packages.extend(ancestors(f.path));
    }
    for (at, (f, _)) in all().enumerate() {
        if packages.is_empty() {
            break;
        }
        if f.candidate() && !f.base.is_empty() && f.path.ends_with(".py") {
            let found: Vec<&str> = ancestors(f.path)
                .filter(|dir| packages.contains(dir))
                .collect();
            if !found.is_empty() {
                also(Some(at));
                found.iter().for_each(|dir| {
                    packages.remove(dir);
                });
            }
        }
    }
    keep
}

/// Add to `names` all that `next` leads to from them.
fn close<'a>(names: &mut HashSet<&'a str>, next: &HashMap<&'a str, Vec<&'a str>>) {
    let mut todo: Vec<&str> = names.iter().copied().collect();
    while let Some(name) = todo.pop() {
        for &other in next.get(name).into_iter().flatten() {
            if names.insert(other) {
                todo.push(other);
            }
        }
    }
}

/// The directory of `path`, `""` at the root.
fn dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// Every directory above `path`, but not the root.
fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(dir(path)), |d| Some(dir(d))).take_while(|d| !d.is_empty())
}

/// The last part of the name a module is imported by: `b` of `a/b.py` and
/// of `a/b/__init__.py`.
fn module_name(path: &str) -> &str {
    let last = |path: &'_ str| path.rfind('/').map_or(0, |i| i + 1);
    let file = path.get(last(path)..).unwrap_or(path);
    let stem = file.split('.').next().unwrap_or(file);
    // A package, also a JavaScript or Rust one.
    if matches!(stem, INIT | "index" | "mod") {
        let dir = dir(path);
        return dir.get(last(dir)..).unwrap_or(dir);
    }
    stem
}

fn is_prose(path: &str) -> bool {
    let extension = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    matches!(
        extension.as_deref(),
        Some("md" | "markdown" | "rst" | "txt" | "adoc")
    )
}

/// The names after `async def` in `text`.
fn async_defs(text: &str) -> impl Iterator<Item = &str> {
    text.split("async def ")
        .skip(1)
        .filter_map(|rest| all_words(rest).next())
}

/// [`Info::read`] of each file, on a few threads. `None` if one failed.
fn infos<'a>(files: &[Changed<'a>]) -> Option<Vec<Info<'a>>> {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let threads = cores.min(MAX_THREADS).min(files.len()).max(1);
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        while let Some((at, f)) = {
            let at = next.fetch_add(1, Ordering::Relaxed);
            files.get(at).map(|f| (at, f))
        } {
            done.push((at, Info::read(f)));
        }
        done
    };
    let work = &work;
    let parts: Option<Vec<_>> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                std::thread::Builder::new()
                    .name("yonk-relevant".into())
                    .stack_size(THREAD_STACK_BYTES)
                    .spawn_scoped(s, work)
            })
            .collect();
        // Join them all before looking at the results.
        let parts: Vec<_> = workers
            .into_iter()
            .filter_map(|w| w.ok())
            .map(|w| w.join().ok())
            .collect();
        parts.into_iter().collect()
    });
    let mut read: Vec<(usize, Info)> = parts?.into_iter().flatten().collect();
    read.sort_unstable_by_key(|(at, _)| *at);
    (read.len() == files.len()).then(|| read.into_iter().map(|(_, info)| info).collect())
}

impl<'a> Info<'a> {
    fn read(f: &Changed<'a>) -> Info<'a> {
        let versions = [f.ancestor, f.base, f.head];
        let mut info = Info::default();
        info.words.extend(words(f.path));
        for (i, text) in versions.iter().enumerate() {
            if !versions.iter().take(i).any(|t| t == text) {
                info.words.extend(words(text));
            }
        }
        info.words.sort_unstable();
        info.words.dedup();

        let lang = Language::from_path(Path::new(f.path));
        if lang == Some(Language::Python) {
            for (i, text) in versions.iter().enumerate() {
                if !versions.iter().take(i).any(|t| t == text) {
                    stands_on(text, &mut info.above);
                }
            }
            info.global = GLOBAL_WORDS.to_vec();
            info.global.retain(|w| all_words(f.base).any(|b| b == *w));
        }
        let Some(lang) = lang else {
            info.on_base = Touched::plain(f.path, f.ancestor, f.base);
            info.on_head = Touched::plain(f.path, f.ancestor, f.head);
            return info;
        };
        let parse = |text: &str| -> Option<Vec<Entity>> {
            (text.len() <= MAX_FILE_BYTES)
                .then(|| parse_entities(lang, text).ok())
                .flatten()
        };
        let old = parse(f.ancestor);
        let mut touched = |new: &str| {
            if new == f.ancestor {
                return Touched::default();
            }
            let parsed = parse(new);
            if lang == Language::Python && new == f.base {
                info.has_init = parsed.iter().flatten().any(|e| {
                    !matches!(e.kind, EntityKind::Interstitial | EntityKind::Import)
                        && name_parts(&e.name).any(|p| p == INIT)
                });
            }
            match (&old, &parsed) {
                (Some(old), Some(entities)) => {
                    Touched::read(lang, f.path, (f.ancestor, old), (new, entities))
                }
                // The checks can't read it either: to them it defines and
                // uses nothing, and they only look for words in it.
                _ => {
                    info.always = true;
                    let mut unread = Touched::default();
                    if new.is_empty() {
                        unread.module = deleted_module(f.path);
                    }
                    unread
                }
            }
        };
        let mut on_base = touched(f.base);
        let mut on_head = touched(f.head);
        // `attrs_python` reads a class both sides changed, and then asks
        // every file about an attribute that one of them dropped.
        if lang == Language::Python && f.base != f.ancestor && f.head != f.ancestor {
            on_base.loose.extend(lost_attributes(f.ancestor, f.base));
            on_head.loose.extend(lost_attributes(f.ancestor, f.head));
        }
        info.on_base = on_base;
        info.on_head = on_head;
        info.always |= module_file(f.path) == "__init__"
            || versions.iter().any(|text| asked_for_anywhere(text));
        info
    }
}

/// The names that `new` has less often after a dot than `old`.
fn lost_attributes(old: &str, new: &str) -> Vec<String> {
    let mut left: HashMap<&str, i64> = HashMap::new();
    for (text, step) in [(old, 1), (new, -1)] {
        for part in text.split('.').skip(1) {
            if let Some(name) = words(part).next().filter(|n| part.starts_with(n)) {
                *left.entry(name).or_default() += step;
            }
        }
    }
    left.retain(|_, n| *n > 0);
    left.into_keys().map(str::to_string).collect()
}

/// The name of the file at `path` without its extension.
fn module_file(path: &str) -> &str {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.split('.').next().unwrap_or(file)
}

/// Whether a check looks for something `text` has in every file: a star
/// import, another module or `__init__` put in place of one, or a class
/// made abstract by hand.
fn asked_for_anywhere(text: &str) -> bool {
    let after = |word: &'static str| {
        text.match_indices(word)
            .filter_map(move |(i, _)| Some(text.get(i + word.len()..)?.trim_start()))
    };
    [
        "sys.modules",
        "__abstractmethods__",
        "update_abstractmethods",
    ]
    .iter()
    .any(|word| text.contains(word))
        || after("import").any(|rest| rest.starts_with('*'))
        || after(".__init__").any(|rest| !rest.starts_with('('))
        || (text.contains("setattr")
            && (text.contains("\"__init__\"") || text.contains("'__init__'")))
}

/// Push each `class N(bases)` and each `X as N` of the Python `text`.
/// Goes by the words, so that one in a string counts too.
fn stands_on<'a>(text: &'a str, out: &mut Vec<(&'a str, Vec<&'a str>)>) {
    for (i, word) in text.match_indices("class") {
        let Some(rest) = text.get(i + word.len()..) else {
            continue;
        };
        let head = rest.trim_start();
        if head.len() == rest.len() {
            continue;
        }
        let Some(name) = words(head).next().filter(|n| head.starts_with(n)) else {
            continue;
        };
        // Up to the `:` of the class; `[T: int]` and `(a[b:c])` have one too.
        let mut depth = 0usize;
        let end = head.char_indices().find(|&(_, c)| {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                _ => {}
            }
            c == ':' && depth == 0
        });
        let head = end.and_then(|(end, _)| head.get(..end)).unwrap_or(head);
        out.push((name, words(head).filter(|w| *w != name).collect()));
    }
    for line in text.lines() {
        // `except E as e` and `with f as g` name no class or module.
        let first = all_words(line).next();
        if matches!(first, Some("except" | "with" | "case")) && !line.contains("import") {
            continue;
        }
        let mut before = None;
        let mut all = all_words(line).peekable();
        while let Some(word) = all.next() {
            if let ("as", Some(target), Some(&alias)) = (word, before, all.peek()) {
                if !is_keyword(alias) {
                    out.push((alias, vec![target]));
                }
            }
            before = Some(word);
        }
    }
}

/// The identifiers in the name of an entity: `K` and `f` of `K.f#2`.
fn name_parts(name: &str) -> impl Iterator<Item = &str> {
    name.split(['.', '/']).filter_map(|part| {
        let part = part.split_once('#').map_or(part, |(head, n)| match head {
            "" => n, // A JavaScript private name.
            _ => head,
        });
        let part = ["get ", "set ", "field "]
            .iter()
            .find_map(|p| part.strip_prefix(p))
            .unwrap_or(part);
        (words(part).next() == Some(part)).then_some(part)
    })
}

/// What another file can tell of the Python function `text`: its decorators
/// and signature, and its `return`s, `yield`s and nested definitions with
/// their columns. `None` if that can't be read. No check asks for more of
/// a function in another file.
fn interface(text: &str) -> Option<Vec<(usize, &str)>> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    // Where a signature or a statement of interest began, once in one.
    let mut open: Option<usize> = Some(0);
    let mut in_head = true;
    let mut seen_def = false;
    let mut line = 0;
    let mut at = 0;
    // Only a tuple's values are counted: any other `return` is like the next.
    let mut commas = false;
    let statement = |start: usize, end: usize, commas: bool| {
        let text = text.get(start..end)?.trim_end();
        match text.strip_prefix("return") {
            Some(value) if !commas && !value.trim_start().starts_with('(') => Some("return"),
            _ => Some(text),
        }
    };
    while let Some(rest) = text.get(at..).filter(|rest| !rest.is_empty()) {
        let c = rest.chars().next()?;
        let mut end = at + c.len_utf8();
        if c == '#' {
            at += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if matches!(c, '"' | '\'') {
            at += string_len(rest)?;
            continue;
        }
        if c == '\\' {
            // A continued line.
            at = end + rest.get(1..)?.chars().next()?.len_utf8();
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            let word = all_words(rest).next()?;
            end = at + word.len();
            if depth == 0 && in_head {
                seen_def |= word == "def";
            } else if depth == 0
                && open.is_none()
                && matches!(word, "return" | "def" | "class" | "lambda")
            {
                open = Some(at);
                commas = false;
            }
            if word == "yield" && !in_head {
                out.push((0, word));
            }
        }
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.checked_sub(1)?,
            ',' if depth == 0 => commas = true,
            ':' if depth == 0 && in_head && seen_def => {
                out.push((0, text.get(..at)?));
                in_head = false;
                open = None;
            }
            '\n' if depth == 0 => {
                if let Some(start) = open.filter(|_| !in_head) {
                    out.push((start.saturating_sub(line), statement(start, at, commas)?));
                    open = None;
                }
                line = end;
            }
            _ => {}
        }
        at = end;
    }
    if let Some(start) = open.filter(|_| !in_head) {
        out.push((
            start.saturating_sub(line),
            statement(start, text.len(), commas)?,
        ));
    }
    (!in_head && depth == 0).then_some(out)
}

/// The length of the string literal that `text` starts with, from its
/// first quote. `None` if it doesn't end.
fn string_len(text: &str) -> Option<usize> {
    let quote = ["\"\"\"", "'''", "\"", "'"]
        .into_iter()
        .find(|q| text.starts_with(q))?;
    let mut at = quote.len();
    loop {
        let rest = text.get(at..)?;
        if rest.starts_with(quote) {
            return Some(at + quote.len());
        }
        let c = rest.chars().next()?;
        at += c.len_utf8();
        if c == '\\' {
            at += rest.get(1..)?.chars().next()?.len_utf8();
        }
    }
}

impl Touched {
    /// Note that the definition with the entity name `name` is another one.
    fn define(&mut self, name: &str) {
        let parts: Vec<String> = name_parts(name).map(str::to_string).collect();
        if !parts.is_empty() {
            self.definitions.push(parts);
        }
    }

    /// What changed from `old` to `new`, each a text with its entities.
    fn read(
        lang: Language,
        path: &str,
        (old, old_entities): (&str, &[Entity]),
        (new, new_entities): (&str, &[Entity]),
    ) -> Touched {
        // Occurrences in the old version less those in the new one. What is
        // between two definitions is named after them, so not by that.
        let mut left: HashMap<(EntityKind, &str, &str), i64> = HashMap::new();
        for (text, entities, step) in [(old, old_entities, 1), (new, new_entities, -1)] {
            for e in entities {
                let name = match e.kind {
                    EntityKind::Interstitial | EntityKind::Import => "",
                    _ => e.name.as_str(),
                };
                let text = text.get(e.span.clone()).unwrap_or_default();
                *left.entry((e.kind, name, text)).or_default() += step;
            }
        }
        left.retain(|_, n| *n != 0);

        let mut out = Touched::default();
        if new.is_empty() {
            out.module = deleted_module(path);
        }
        let python = lang == Language::Python;
        let mut imported: HashMap<&str, i64> = HashMap::new();
        let mut loose = Lines::default();
        let mut functions: HashMap<(EntityKind, &str), [Vec<&str>; 2]> = HashMap::new();
        for (&(kind, name, text), &n) in &left {
            match kind {
                EntityKind::Function | EntityKind::Method if python => {
                    let [before, after] = functions.entry((kind, name)).or_default();
                    if n > 0 { before } else { after }.push(text);
                    continue;
                }
                // Everything gets at a class or constant by its name, and
                // the bases of a class are followed.
                EntityKind::Class | EntityKind::Constant | EntityKind::Type if python => {}
                // An import that is added is a use, not a definition. Who
                // imports from a deleted module names the module.
                EntityKind::Import if python => {
                    for name in imported_names(text) {
                        *imported.entry(name).or_default() += n;
                    }
                }
                EntityKind::Interstitial if python && is_docstring(text) => {}
                EntityKind::Function | EntityKind::Method => {}
                _ => loose.add(text, n),
            }
            out.define(name);
        }
        for ((_, name), [before, after]) in functions {
            if let ([before], [after]) = (before.as_slice(), after.as_slice()) {
                let same = interface(before);
                if same.is_some() && same == interface(after) {
                    continue;
                }
                let is_async = |text: &str| text.contains("async def");
                out.made_async |= !is_async(before) && is_async(after);
            }
            out.define(name);
        }
        if !new.is_empty() {
            let gone = imported.iter().filter(|(_, n)| **n > 0);
            out.loose.extend(gone.map(|(w, _)| w.to_string()));
        }
        loose.unbound(python, &mut out.loose);
        out
    }

    /// The same for a file in no known language: the packages a
    /// requirements file lost, by the names they are imported by, and what
    /// a deleted file is imported by.
    fn plain(path: &str, old: &str, new: &str) -> Touched {
        let mut out = Touched::default();
        if old == new {
            return out;
        }
        if new.is_empty() {
            out.module = deleted_module(path);
        }
        if path.ends_with(".toml") || path.to_ascii_lowercase().ends_with(".txt") {
            let kept: HashSet<&str> = new.lines().collect();
            let name_char = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
            for line in old.lines().filter(|l| !kept.contains(l)) {
                for word in line.split(|c| !name_char(c)).filter(|w| !w.is_empty()) {
                    let parts = word.split(['-', '_', '.']).filter(|p| !p.is_empty());
                    let name = parts.collect::<Vec<_>>().join("_").to_ascii_lowercase();
                    let import = IMPORT_NAMES.iter().find(|(dist, _)| *dist == name);
                    out.loose
                        .push(import.map_or(name, |(_, import)| import.to_string()));
                }
            }
        }
        out
    }
}

/// The words an import of the deleted file at `path` has.
fn deleted_module(path: &str) -> Vec<String> {
    let name = module_name(path);
    words(name).map(str::to_string).collect()
}

/// Whether `text` is one string and nothing else.
fn is_docstring(text: &str) -> bool {
    let text = text.trim();
    ["\"\"\"", "'''"].iter().any(|quote| {
        text.strip_prefix(quote)
            .and_then(|t| t.strip_suffix(quote))
            .is_some_and(|t| !t.contains(quote))
    })
}

/// The names that the import statements in `text` bind, and those they
/// bind under another one, without `from __future__`.
fn imported_names(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut in_module, mut future) = (false, false);
    let code = |line: &'_ str| line.find('#').unwrap_or(line.len());
    for line in text.lines() {
        for word in all_words(line.get(..code(line)).unwrap_or(line)) {
            match word {
                "from" => (in_module, future) = (true, false),
                "import" => {
                    future &= in_module;
                    in_module = false;
                }
                "__future__" if in_module => future = true,
                _ if in_module || future || is_keyword(word) => {}
                _ => out.push(word),
            }
        }
    }
    out
}

/// The lines of statements that are no definition, by how many more the
/// old version has than the new one.
#[derive(Default)]
struct Lines<'a> {
    left: HashMap<&'a str, i64>,
    /// All of them, changed or not.
    old: HashSet<&'a str>,
    new: HashSet<&'a str>,
}

impl<'a> Lines<'a> {
    fn add(&mut self, text: &'a str, n: i64) {
        let comment = |l: &&str| l.trim_start().starts_with(['#', '/', '*']);
        for line in text.lines().map(str::trim_end).filter(|l| !comment(l)) {
            *self.left.entry(line).or_default() += n;
            match n > 0 {
                true => self.old.insert(line),
                false => self.new.insert(line),
            };
        }
    }

    /// The names that may no longer be bound, or not in the same way. In
    /// another language than Python, those of every line that changed.
    fn unbound(self, python: bool, out: &mut Vec<String>) {
        let indent = |line: &str| line.len() - line.trim_start().len();
        let changed = || self.left.iter().filter(|(_, n)| **n != 0);
        if !python {
            out.extend(changed().flat_map(|(l, _)| words(l)).map(str::to_string));
            return;
        }
        let mut left: HashMap<(usize, &str), i64> = HashMap::new();
        for (line, n) in changed() {
            for word in words(line) {
                *left.entry((indent(line), word)).or_default() += n;
            }
        }
        let gone = left.iter().filter(|(_, n)| **n > 0);
        out.extend(gone.map(|((_, word), _)| word.to_string()));
        // Under another condition, the lines that stayed mean another thing.
        let is_head = |l: &str| all_words(l).next().is_some_and(|w| HEADS.contains(&w));
        if changed().any(|(line, _)| is_head(line)) {
            let stayed = self.old.intersection(&self.new);
            let inner = stayed.filter(|l| indent(l) > 0);
            out.extend(inner.flat_map(|l| words(l)).map(str::to_string));
        }
    }
}
