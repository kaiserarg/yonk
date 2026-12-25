//! A Makefile target that one side renamed or removed, where the other side
//! added a use of it (bead yonk-1lp83.110).
//!
//! One side renames the rule `gen` to `generate`, the other adds `all: gen`.
//! The two edits don't touch, so the merge is clean, but `make all` stops with
//! "No rule to make target 'gen', needed by 'all'". Each lost name is one
//! [`FindingKind::BrokenReference`], at the first rule of the merged file with
//! a prerequisite the other side added. The files are `Makefile`,
//! `GNUmakefile` and `*.mk`.
//!
//! A line scanner reads the four versions, and only when both sides changed
//! the file; `merged` is read only when a side lost a target the other kept,
//! and the repository is asked only when there is something to report.
//!
//! # What is missed
//!
//! Whatever can't be told with certainty gives no finding:
//!
//! - Without a [`RepoFiles`] that can list directories nothing is reported, as
//!   `gen` may be a file. A file such as `gen.c` counts too: make's built-in
//!   rules may build `gen` from it.
//! - A file with an `include`, `define`, `eval`, `vpath`, `.DEFAULT`, a
//!   variable in a target or in `.PHONY`, or any line the scanner doesn't know
//!   (conflict markers, BSD make) is skipped.
//! - A use counts only in a rule outside conditionals whose prerequisites are
//!   all plain names. A target defined in a conditional is never called lost.
//! - A name that a pattern or suffix rule may make, that is still in `.PHONY`,
//!   or that the removing side still uses or has in a variable. A target like
//!   `.env` reads as a suffix rule, which may make any name.
//! - Uses in another file than the lost rule, and a `Makefile` beside a
//!   `GNUmakefile` or `makefile`, which make reads instead.
//! - A file that another Makefile includes, unless that one includes nothing
//!   else, and can't make the name and doesn't mention it either. A `*.mk` file
//!   that no Makefile includes is skipped; a `Makefile` is not.
//! - Any file, if it can't be told who includes it: a Makefile anywhere in the
//!   repository, or a file it includes, has a variable or a glob in an
//!   `include`, or includes a file that can't be read (a generated one, say).
//!
//! Known limit: a directory with only subdirectories looks absent, because
//! [`RepoFiles::files_in`] lists files.

use super::{FileVersions, Finding, FindingKind, MergeSide, RepoFiles, BASE, MAX_FILE_BYTES};
use std::borrow::Cow;
use std::collections::HashSet;

/// The names make looks for, in its order.
const MAIN: [&str; 3] = ["GNUmakefile", "makefile", "Makefile"];

/// Targets with a meaning of their own, which are no suffix rules.
const SPECIAL: [&str; 16] = [
    ".PHONY",
    ".SUFFIXES",
    ".PRECIOUS",
    ".INTERMEDIATE",
    ".NOTINTERMEDIATE",
    ".SECONDARY",
    ".SECONDEXPANSION",
    ".DELETE_ON_ERROR",
    ".IGNORE",
    ".LOW_RESOLUTION_TIME",
    ".SILENT",
    ".EXPORT_ALL_VARIABLES",
    ".NOTPARALLEL",
    ".ONESHELL",
    ".POSIX",
    ".WAIT",
];

struct Rule {
    /// The first line, from 1.
    line: usize,
    targets: Vec<String>,
    /// The prerequisites or, unless `certain`, every word that may be one.
    needs: Vec<String>,
    /// Whether this certainly is a rule for its targets, whatever it needs.
    defines: bool,
    /// Whether each target also certainly needs each of `needs`.
    certain: bool,
    recipe: Vec<String>,
}

#[derive(Default)]
struct Makefile {
    rules: Vec<Rule>,
    /// The values of the variables.
    values: Vec<String>,
    /// The files it includes.
    includes: Vec<String>,
}

impl Makefile {
    fn targets(&self) -> HashSet<&str> {
        let targets = self.rules.iter().flat_map(|r| &r.targets);
        targets.map(String::as_str).collect()
    }

    fn has_target(&self, name: &str) -> bool {
        self.rules.iter().any(|r| has(&r.targets, name))
    }

    /// Whether `name` is a prerequisite, or may be one through a variable.
    fn mentions(&self, name: &str) -> bool {
        self.rules.iter().any(|r| has(&r.needs, name))
            || self.values.iter().any(|v| has_word(v, name))
    }

    /// Whether make may accept or build `name` because of this file.
    fn may_make(&self, name: &str) -> bool {
        let sources = sources(name);
        self.may_build(name)
            || copied_from(name).is_some_and(|n| self.may_build(n))
            || self.rules.iter().any(|r| {
                let special = r.targets.iter().any(|t| t.starts_with('.'));
                let mut words = r.targets.iter().chain(&r.needs);
                (special && has(&r.needs, name))
                    || words.any(|w| w != name && sources.iter().any(|s| w.starts_with(s.as_str())))
            })
    }

    /// Whether a rule of this file is, or may be, for `name`.
    fn may_build(&self, name: &str) -> bool {
        let last = split_path(name).1;
        let mut targets = self.rules.iter().flat_map(|r| &r.targets);
        targets.any(|t| t == name || matches_pattern(t, name, last) || matches_suffix(t, name))
    }
}

/// Push a finding onto `out` for each target that one side removed from a
/// Makefile while the other side added a rule that needs it.
pub(super) fn run(files: &[FileVersions], repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    let Some(repo) = repo else { return };
    for f in files {
        if !is_makefile(f.path) || !both_changed(f) {
            continue;
        }
        // `None`: something in the file can't be read with certainty.
        let mut found = check_file(f).unwrap_or_default();
        if found.is_empty() || is_shadowed(f.path, files, repo) {
            continue;
        }
        let dir = split_path(f.path).0;
        found.retain(|x| !may_exist(dir, &x.symbol, files, repo));
        if found.is_empty() {
            continue;
        }
        let Some(includers) = includers(f.path, files, repo) else {
            continue;
        };
        // Nobody runs a `*.mk` file that nothing includes.
        if includers.is_empty() && !MAIN.contains(&split_path(f.path).1) {
            continue;
        }
        found.retain(|x| {
            let name = x.symbol.as_str();
            includers.iter().all(|(at, makefile)| {
                !makefile.mentions(name)
                    && !makefile.may_make(name)
                    && (*at == dir || !may_exist(at, name, files, repo))
            })
        });
        out.append(&mut found);
    }
}

fn is_makefile(path: &str) -> bool {
    let name = split_path(path).1;
    matches!(name, "Makefile" | "GNUmakefile") || name.ends_with(".mk")
}

/// The directory of `path`, with its slash, and the file name.
fn split_path(path: &str) -> (&str, &str) {
    let name = path.rsplit('/').next().unwrap_or(path);
    (path.strip_suffix(name).unwrap_or(""), name)
}

fn both_changed(f: &FileVersions) -> bool {
    [f.base, f.ours, f.theirs, f.merged]
        .iter()
        .all(|t| !t.is_empty() && t.len() <= MAX_FILE_BYTES)
        && f.ours != f.base
        && f.theirs != f.base
        && f.ours != f.theirs
}

/// The findings of one file, before anything outside it is looked at.
fn check_file(f: &FileVersions) -> Option<Vec<Finding>> {
    let read = |text| scan(text).filter(|m| m.includes.is_empty());
    let versions = [read(f.base)?, read(f.ours)?, read(f.theirs)?];
    let base = versions.get(BASE)?;

    // The targets exactly one side lost, with that side.
    let mut lost: Vec<(MergeSide, &Rule, &str)> = Vec::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let removing = versions.get(side.version())?.targets();
        let adding = versions.get(side.other().version())?.targets();
        let mut seen = HashSet::new();
        for rule in base.rules.iter().filter(|r| r.defines) {
            for name in rule.targets.iter().map(String::as_str) {
                if is_plain(name)
                    && !removing.contains(name)
                    && adding.contains(name)
                    && seen.insert(name)
                {
                    lost.push((side, rule, name));
                }
            }
        }
    }
    if lost.is_empty() {
        return None;
    }

    let merged = read(f.merged)?;
    let certain = merged.rules.iter().filter(|r| r.certain);
    let needed: HashSet<&str> = certain
        .flat_map(|r| r.needs.iter().map(String::as_str))
        .collect();
    lost.retain(|(_, _, name)| needed.contains(name));
    let mut found = Vec::new();
    for (side, rule, name) in lost {
        let removing = versions.get(side.version())?;
        let adding = versions.get(side.other().version())?;
        // Still used by the side that removed it: that side was broken already.
        if removing.mentions(name) || merged.may_make(name) {
            continue;
        }
        let Some((user, line)) = added_use(name, base, adding, &merged) else {
            continue;
        };
        let (remover, adder) = (side.name(), side.other().name());
        let change = match new_name(rule, base, removing, &merged) {
            Some(new) => format!("{remover} renamed the target `{name}` to `{new}`"),
            None => format!("{remover} removed the target `{name}`"),
        };
        found.push(Finding {
            path: Some(f.path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side: Some(side),
            message: format!(
                "{change}, but {adder} added it as a prerequisite of `{user}` (line {line})"
            ),
        });
    }
    Some(found)
}

/// The first merged target that needs `name` because the adding side said so,
/// and the line of its rule.
fn added_use<'m>(
    name: &str,
    base: &Makefile,
    adding: &Makefile,
    merged: &'m Makefile,
) -> Option<(&'m str, usize)> {
    let needs = |m: &Makefile, target: &str, certain: bool| {
        m.rules
            .iter()
            .any(|r| (r.certain || !certain) && has(&r.targets, target) && has(&r.needs, name))
    };
    let uses = merged.rules.iter();
    uses.filter(|r| r.certain && has(&r.needs, name))
        .flat_map(|r| r.targets.iter().map(|t| (t.as_str(), r.line)))
        .find(|(t, _)| needs(adding, t, true) && !needs(base, t, false))
}

/// The one new target of the removing side with the recipe of the lost `rule`.
fn new_name<'r>(
    rule: &Rule,
    base: &Makefile,
    removing: &'r Makefile,
    merged: &Makefile,
) -> Option<&'r str> {
    if rule.recipe.is_empty() {
        return None;
    }
    let same = removing.rules.iter().filter(|r| r.recipe == rule.recipe);
    let mut new = same
        .flat_map(|r| &r.targets)
        .filter(|t| !base.has_target(t) && merged.has_target(t));
    let name = new.next()?;
    new.next().is_none().then_some(name)
}

/// Whether a lost target of this name can be reported at all.
fn is_plain(name: &str) -> bool {
    !name.is_empty() && !name.starts_with(['.', '/', '-']) && !name.contains("..")
}

fn has(words: &[String], name: &str) -> bool {
    words.iter().any(|w| w == name)
}

fn has_word(text: &str, word: &str) -> bool {
    pieces(text).any(|w| w == word)
}

/// The runs of name characters in `text`.
fn pieces(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c| !is_name_char(c))
        .map(normal)
        .filter(|w| !w.is_empty())
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '+' | '@')
}

/// `name` without a leading `./`, as make reads it.
fn normal(mut name: &str) -> &str {
    while let Some(rest) = name.strip_prefix("./").filter(|r| !r.is_empty()) {
        name = rest.trim_start_matches('/');
    }
    name
}

/// What the names of the files start with that a built-in rule may make `name`
/// from: `gen.c` for `gen`, `foo.c` for `foo.o`.
fn sources(name: &str) -> Vec<String> {
    let mut found = vec![format!("{name}."), format!("{name},")];
    let (dir, last) = split_path(name);
    if let Some((stem, _)) = last.rsplit_once('.').filter(|(s, _)| !s.is_empty()) {
        found.push(format!("{dir}{stem}."));
    }
    found
}

/// The file that the built-in rule `%.out: %` copies to `name`.
fn copied_from(name: &str) -> Option<&str> {
    let from = name.strip_suffix(".out")?;
    (!from.is_empty() && !from.ends_with('/')).then_some(from)
}

/// Whether the pattern rule `target` matches `name`, or its last part.
fn matches_pattern(target: &str, name: &str, last: &str) -> bool {
    let Some((start, end)) = target.split_once('%') else {
        return false;
    };
    [name, last]
        .iter()
        .any(|n| n.strip_prefix(start).is_some_and(|n| n.ends_with(end)))
}

/// Whether `target` may be a suffix rule (`.c.o`, `.sh`) that makes `name`.
fn matches_suffix(target: &str, name: &str) -> bool {
    let Some(rest) = target.strip_prefix('.') else {
        return false;
    };
    if SPECIAL.contains(&target) || target.contains(['/', '%']) {
        return false;
    }
    !rest.contains('.')
        || rest
            .match_indices('.')
            .any(|(i, _)| rest.get(i..).is_some_and(|end| name.ends_with(end)))
}

/// Whether make reads another file of the directory instead of this one.
fn is_shadowed(path: &str, files: &[FileVersions], repo: &dyn RepoFiles) -> bool {
    let (dir, name) = split_path(path);
    if name != "Makefile" {
        return false;
    }
    let other = |p: &str| {
        let (d, n) = split_path(p);
        d == dir && n != name && MAIN.contains(&n)
    };
    files.iter().any(|f| other(f.path))
        || repo
            .files_in(dir.trim_end_matches('/'))
            .map_or(true, |listed| listed.iter().any(|p| other(p)))
}

/// Whether `name`, seen from `dir`, may be a file or directory, or something
/// that a built-in rule makes from a file. Also `true` if that can't be told.
fn may_exist(dir: &str, name: &str, files: &[FileVersions], repo: &dyn RepoFiles) -> bool {
    let path = format!("{dir}{name}");
    let sources = sources(&path);
    let taken = |p: &str| {
        p.strip_prefix(path.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            || sources.iter().any(|s| p.starts_with(s.as_str()))
    };
    // Whatever its text: an empty one may be an empty file.
    if files.iter().any(|f| taken(f.path)) {
        return true;
    }
    let (parent, last) = split_path(&path);
    repo.files_in(parent.trim_end_matches('/'))
        .map_or(true, |listed| listed.iter().any(|p| taken(p)))
        || repo.files_in(&path).map_or(true, |below| !below.is_empty())
        // Unlike `files_in`, this has the files the merge left in conflict.
        || repo
            .files_named(&[last.to_string()])
            .map_or(true, |named| named.contains(&path))
        || copied_from(name).is_some_and(|n| may_exist(dir, n, files, repo))
}

/// The Makefiles that include the file `path`, each with its directory,
/// where make runs. `None` if they can't all be told or read.
fn includers(
    path: &str,
    files: &[FileVersions],
    repo: &dyn RepoFiles,
) -> Option<Vec<(String, Makefile)>> {
    let (dir, own) = split_path(path);
    let is_candidate = |p: &str| {
        let (d, n) = split_path(p);
        p != path && (MAIN.contains(&n) || (d == dir && n.ends_with(".mk")))
    };
    let mut unchanged = repo.files_named(&MAIN.map(String::from))?;
    unchanged.extend(repo.files_in(dir.trim_end_matches('/'))?);
    unchanged.retain(|p| is_candidate(p) && !files.iter().any(|f| f.path == p));
    unchanged.sort();
    unchanged.dedup();
    let texts = if unchanged.is_empty() {
        Vec::new()
    } else {
        repo.read(&unchanged)
    };
    if texts.len() != unchanged.len() {
        return None;
    }
    let mut all: Vec<(&str, Cow<str>)> = Vec::new();
    for f in files.iter().filter(|f| is_candidate(f.path)) {
        all.push((f.path, Cow::Borrowed(f.merged)));
    }
    for (p, text) in unchanged.iter().zip(texts) {
        all.push((p, Cow::Owned(text?)));
    }

    let mut found = Vec::new();
    // The other files that a Makefile includes, with the directory it runs in.
    let mut nested: Vec<(&str, String)> = Vec::new();
    for (p, text) in &all {
        if text.len() > MAX_FILE_BYTES {
            return None;
        }
        let words = included(text)?;
        let (at, name) = split_path(p);
        if !words.iter().any(|w| split_path(w).1 == own) {
            if MAIN.contains(&name) {
                for word in &words {
                    nested.push((at, resolve(at, word)?));
                }
            }
            continue;
        }
        // One that is included itself, or includes more, may get the name from
        // there.
        let [word] = words.as_slice() else {
            return None;
        };
        if !MAIN.contains(&name) || resolve(at, word)? != path {
            return None;
        }
        found.push((at.to_string(), scan(text)?));
    }

    // One of those may include `path` too. Then nothing is said, as what the
    // Makefile and the files between them define is not put together.
    let mut seen = HashSet::new();
    while let Some((at, p)) = nested.pop() {
        if !seen.insert((at, p.clone())) {
            continue;
        }
        let text = match files.iter().find(|f| f.path == p) {
            Some(f) => Cow::Borrowed(f.merged),
            None => Cow::Owned(repo.read(std::slice::from_ref(&p)).pop()??),
        };
        if text.len() > MAX_FILE_BYTES {
            return None;
        }
        for word in included(&text)? {
            if split_path(&word).1 == own {
                return None;
            }
            nested.push((at, resolve(at, &word)?));
        }
    }
    Some(found)
}

/// The files that `text` includes; `None` if a variable or a glob names one.
fn included(text: &str) -> Option<Vec<String>> {
    let mut found = Vec::new();
    if !text.contains("include") {
        return Some(found);
    }
    for (_, line) in logical_lines(text) {
        if line.contains("include") && has_word(&line, "eval") {
            return None;
        }
        let (word, rest) = first_word(line.trim());
        if is_include(word) {
            let rest = rest.split('#').next().unwrap_or(rest);
            if rest.contains(['$', '*', '?', '[', '\\', '~']) {
                return None;
            }
            found.extend(rest.split_whitespace().map(String::from));
        }
    }
    Some(found)
}

fn is_include(word: &str) -> bool {
    matches!(word, "include" | "-include" | "sinclude")
}

/// The repository path of `word` seen from `dir`; `None` if outside.
fn resolve(dir: &str, word: &str) -> Option<String> {
    if word.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in dir.split('/').chain(word.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// The lines of `text` with their numbers, each joined with the next ones
/// while it ends in a backslash.
fn logical_lines(text: &str) -> impl Iterator<Item = (usize, Cow<'_, str>)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines().zip(1..);
    std::iter::from_fn(move || {
        let (first, number) = lines.next()?;
        let Some(start) = continued(first) else {
            return Some((number, Cow::Borrowed(first)));
        };
        let mut joined = start.to_string();
        for (next, _) in lines.by_ref() {
            joined.push(' ');
            let Some(part) = continued(next) else {
                joined.push_str(next);
                break;
            };
            joined.push_str(part);
        }
        Some((number, Cow::Owned(joined)))
    })
}

/// `line` without the backslash that continues it; `None` if none does.
fn continued(line: &str) -> Option<&str> {
    let slashes = line.len() - line.trim_end_matches('\\').len();
    (slashes % 2 == 1).then(|| line.strip_suffix('\\'))?
}

fn first_word(text: &str) -> (&str, &str) {
    text.split_once(char::is_whitespace).unwrap_or((text, ""))
}

/// The first of the ASCII characters `stops` outside `$(…)` and `${…}`, and
/// not a `\#`. `None` if such a reference is not closed.
fn find(text: &str, stops: &[u8]) -> Option<Option<usize>> {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut slashes = 0;
    while let Some(&c) = bytes.get(i) {
        if c == b'$' {
            i = match bytes.get(i + 1) {
                Some(b'(') => closing(bytes, i + 1, b'(', b')')? + 1,
                Some(b'{') => closing(bytes, i + 1, b'{', b'}')? + 1,
                _ => i + 2,
            };
            slashes = 0;
            continue;
        }
        if stops.contains(&c) && (c != b'#' || slashes % 2 == 0) {
            return Some(Some(i));
        }
        slashes = if c == b'\\' { slashes + 1 } else { 0 };
        i += 1;
    }
    Some(None)
}

/// Where the bracket at `start` closes.
fn closing(bytes: &[u8], start: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    for (i, &c) in bytes.iter().enumerate().skip(start) {
        if c == open {
            depth += 1;
        } else if c == close {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// `text` before the first of `stops` (see [`find`]), and what follows it.
fn cut<'a>(text: &'a str, stops: &[u8]) -> Option<(&'a str, Option<&'a str>)> {
    Some(match find(text, stops)? {
        Some(at) => (text.get(..at)?, text.get(at + 1..)),
        None => (text, None),
    })
}

/// Read a Makefile. `None` if it has anything that may define targets in a way
/// this doesn't follow, or that it doesn't know.
fn scan(text: &str) -> Option<Makefile> {
    let mut found = Makefile::default();
    // How many conditionals (`ifdef`) are open.
    let mut depth = 0usize;
    // Whether a line with a tab belongs to the last rule.
    let mut in_rule = false;
    for (number, line) in logical_lines(text) {
        if in_rule && line.starts_with('\t') {
            if has_word(&line, "eval") {
                return None;
            }
            let recipe = line.trim();
            if !recipe.is_empty() {
                found.rules.last_mut()?.recipe.push(recipe.to_string());
            }
            continue;
        }
        let code = cut(&line, b"#")?.0.trim();
        if code.is_empty() {
            continue;
        }
        if line.starts_with('\t') || code.starts_with('!') || has_word(code, "eval") {
            return None;
        }
        let (word, rest) = first_word(code);
        match word {
            "ifeq" | "ifneq" | "ifdef" | "ifndef" => {
                depth += 1;
                continue;
            }
            "else" if depth > 0 => continue,
            "endif" => {
                depth = depth.checked_sub(1)?;
                continue;
            }
            "else" | "define" | "endef" | "load" | "-load" | "vpath" => return None,
            // BSD make.
            ".if" | ".ifdef" | ".ifndef" | ".ifmake" | ".ifnmake" | ".elif" | ".else"
            | ".endif" | ".for" | ".endfor" | ".include" | ".-include" | ".sinclude" => {
                return None
            }
            _ if is_include(word) => {
                if depth > 0 {
                    return None;
                }
                found.includes.push(rest.trim().to_string());
                in_rule = false;
                continue;
            }
            _ => {}
        }
        in_rule = match statement(code)? {
            Statement::Value(value) => {
                found.values.push(value.to_string());
                false
            }
            Statement::Export => false,
            Statement::Rule(targets, rest) => {
                found.rules.push(rule(number, targets, rest, depth == 0)?);
                true
            }
        };
    }
    (depth == 0).then_some(found)
}

enum Statement<'a> {
    /// An assignment, with its value.
    Value(&'a str),
    /// `export NAME` and the like.
    Export,
    /// The targets, and what follows the colon.
    Rule(&'a str, &'a str),
}

/// Read a line that is neither a directive nor part of a recipe.
fn statement(code: &str) -> Option<Statement<'_>> {
    let mut rest = code;
    let mut modified = false;
    loop {
        let (word, after) = first_word(rest);
        match word {
            "override" | "export" | "unexport" | "private" | "undefine" => {
                modified = true;
                rest = after.trim_start();
            }
            "define" => return None,
            _ => break,
        }
    }
    let Some(at) = find(rest, b":=")? else {
        return modified.then_some(Statement::Export);
    };
    let (left, right) = (rest.get(..at)?, rest.get(at..)?);
    let after = right.trim_start_matches(':');
    let Some(value) = after.strip_prefix('=') else {
        let plain = !modified && right.len() - after.len() <= 2;
        return plain.then_some(Statement::Rule(left, after));
    };
    let name = left.trim_end_matches(['?', '+', '!']).trim();
    let known = !name.is_empty()
        && !name.contains(char::is_whitespace)
        && !matches!(name, "VPATH" | ".RECIPEPREFIX" | "MAKEFILES");
    known.then_some(Statement::Value(value))
}

/// Read the rule `targets: rest`; `certain` unless it is in a conditional.
fn rule(line: usize, targets: &str, rest: &str, certain: bool) -> Option<Rule> {
    // `a b &: c` makes both at once.
    let targets = targets.strip_suffix('&').unwrap_or(targets);
    let targets: Vec<String> = targets
        .split_whitespace()
        .map(|t| normal(t).to_string())
        .collect();
    let readable = |t: &String| t != ".DEFAULT" && t.chars().all(|c| is_name_char(c) || c == '%');
    if targets.is_empty() || !targets.iter().all(readable) {
        return None;
    }
    let (needs, recipe) = cut(rest, b";")?;
    let special = targets.iter().any(|t| t.starts_with('.'));
    if special && needs.contains('$') {
        return None; // `.PHONY: $(NAMES)` may name anything
    }
    // `a: X = b` sets a variable, `a.o: %.o: %.c` is a static pattern rule.
    let simple = find(needs, b":=")?.is_none();
    let defines = certain && simple && !targets.iter().any(|t| t.contains('%'));
    let words = || needs.split_whitespace().filter(|w| *w != "|");
    let plain = words().all(|w| w.chars().all(is_name_char));
    Some(Rule {
        line,
        defines,
        certain: defines && plain && !special,
        needs: if plain {
            words().map(|w| normal(w).to_string()).collect()
        } else {
            pieces(needs).map(String::from).collect()
        },
        recipe: recipe
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(String::from)
            .into_iter()
            .collect(),
        targets,
    })
}
