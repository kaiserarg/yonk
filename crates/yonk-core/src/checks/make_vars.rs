//! A new `$(BIN)` in a Makefile after the other side renamed or removed the
//! variable `BIN` (bead yonk-1lp83.224).
//!
//! One side renames `BIN := out` to `OUT := out` with every use of it, the
//! other adds a recipe with `cp x $(BIN)`. The two edits don't touch, so the
//! merge is clean, but make expands a variable that is not set to nothing and
//! runs `cp x`. Each such name is one [`FindingKind::BrokenReference`] per
//! file, at the first `$(BIN)` or `${BIN}` the other side added: in a recipe, a
//! rule, or the value of another variable. A substitution reference,
//! `$(BIN:.c=.o)` or `${BIN:.c=.o}`, is such a use too: it changes the words of
//! the value, and there are none. The files are `Makefile`, `makefile` and
//! `GNUmakefile`.
//!
//! A search for words finds the names first: one that base assigns, that the
//! removing side doesn't have anywhere, and that the other side has on a new
//! line. Only then a line scanner reads the four versions, and only when there
//! is something to report is the repository asked.
//!
//! # What is missed
//!
//! Whatever can't be told with certainty gives no finding:
//!
//! - A name the removing side still has, in a comment or a path too.
//! - Names that make or the environment often sets (`CC`, `PATH`, `*FLAGS`,
//!   `GITHUB_*`), and names of one character or with a `-` or `.`.
//! - A file that has, in any version, an `include`, `define`, `eval`, `load`,
//!   `.RECIPEPREFIX`, a variable in an assigned name, or any line the scanner
//!   doesn't know (conflict markers, BSD make, a lone `$(info ..)`).
//! - A variable that base or the adding side sets in a conditional, for one
//!   target, with `!=`, `export` or `override`, or from its own old value; and
//!   one whose value in base is empty, only punctuation (`Q := @`) or an option
//!   (`-v`), as that is often left out on purpose.
//! - A variable set with `?=` that was removed, not renamed: the caller may set
//!   it, so its default is often dropped on purpose.
//! - Every use, if the merged file has the name anywhere but in a plain
//!   `$(NAME)` or `$(NAME:a=b)` outside conditionals: in `$(or ..)`,
//!   `$$(NAME)`, `ifdef`, a comment, or on a line that tests something (`if`,
//!   `test`, `[`, `||`).
//! - The same for a reference with a colon that may be something else than a
//!   substitution of a plain name: a name with a variable in it
//!   (`$(NAME$(X):a=b)`), no `=` of its own (`$(NAME:x)`, `$(NAME:$(X))`), one
//!   that goes over several lines, has a `#` or has the name again, and one that
//!   looks like a shell default or a BSD make modifier (`${NAME:-a=b}`,
//!   `${NAME:Ua=b}`).
//! - A use near a comment that says where the value comes from ("set in the
//!   environment", "passed by the caller").
//! - A use in a `?=`, `export` or `override` line; one in another variable's
//!   value if the merged file has any condition; and one outside recipes that
//!   is above the assignment on the adding side.
//! - A line that was only moved.
//! - `*.mk` files, and a Makefile beside another one that make may read
//!   instead.
//! - A name that is also in another Makefile, a workflow or a changed file that
//!   mentions make (`make BIN=x`), and a file below a Makefile that has an
//!   `include` and runs `$(MAKE)`, which may export anything.
//! - Everything, without a [`RepoFiles`] that can list and read those files.
//!
//! Known limits: `make BIN=x` in unchanged scripts or docs, and a variable that
//! only the caller's environment sets, are not seen.

use super::{FileVersions, Finding, FindingKind, MergeSide, RepoFiles, MAX_FILE_BYTES};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// The names make looks for.
const MAIN: [&str; 3] = ["GNUmakefile", "makefile", "Makefile"];

/// Variables that make sets itself, or that the environment often does.
const KNOWN: [&str; 75] = [
    // make -p
    "AR",
    "AS",
    "CC",
    "CO",
    "CPP",
    "CTANGLE",
    "CURDIR",
    "CWEAVE",
    "CXX",
    "F77",
    "FC",
    "GET",
    "LD",
    "LDLIBS",
    "LEX",
    "LINT",
    "LOADLIBES",
    "M2C",
    "MAKE",
    "MAKECMDGOALS",
    "MAKEFILES",
    "MAKEFILE_LIST",
    "MAKEINFO",
    "MAKELEVEL",
    "MAKEOVERRIDES",
    "MAKESHELL",
    "MAKE_COMMAND",
    "MAKE_HOST",
    "MAKE_RESTARTS",
    "MAKE_TERMERR",
    "MAKE_TERMOUT",
    "MAKE_VERSION",
    "OBJC",
    "OUTPUT_OPTION",
    "PC",
    "RM",
    "SHELL",
    "SUFFIXES",
    "TANGLE",
    "TARGET_ARCH",
    "TARGET_MACH",
    "TEX",
    "TEXI2DVI",
    "VPATH",
    "WEAVE",
    "YACC",
    // The environment.
    "CARGO_HOME",
    "CI",
    "DESTDIR",
    "DISPLAY",
    "EDITOR",
    "GOARCH",
    "GOBIN",
    "GOOS",
    "GOPATH",
    "GOROOT",
    "HOME",
    "HOSTNAME",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "JAVA_HOME",
    "LANG",
    "LOGNAME",
    "NO_PROXY",
    "OLDPWD",
    "OS",
    "PATH",
    "PWD",
    "PYTHONPATH",
    "TEMP",
    "TERM",
    "TMP",
    "TMPDIR",
    "USER",
    "VIRTUAL_ENV",
];

/// What a comment has that says a variable is set elsewhere, in lower case.
const ENV_NOTES: [&str; 8] = [
    "env",
    "command line",
    "caller",
    "passed",
    "override",
    "exported",
    "set by",
    "set in",
];

/// Push a finding onto `out` for each variable that one side removed from a
/// Makefile while the other side added a use of it.
pub(super) fn run(files: &[FileVersions], repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    let Some(repo) = repo else { return };
    for f in files {
        if !MAIN.contains(&split_path(f.path).1) || !both_changed(f) {
            continue;
        }
        // `None`: something in the file can't be read with certainty.
        let mut found = check_file(f).unwrap_or_default();
        if found.is_empty() {
            continue;
        }
        let Some(others) = other_texts(f.path, files, repo) else {
            continue;
        };
        found.retain(|x| {
            let sets = |t: &Cow<str>| has_word(t, &x.symbol) && mentions_make(t);
            !others.iter().any(sets)
        });
        out.append(&mut found);
    }
}

/// The directory of `path`, with its slash, and the file name.
fn split_path(path: &str) -> (&str, &str) {
    path.split_at(path.rfind('/').map_or(0, |i| i + 1))
}

/// Whether both sides changed the file, and every version can be read.
fn both_changed(f: &FileVersions) -> bool {
    f.ours != f.base
        && f.theirs != f.base
        && f.ours != f.theirs
        && [f.base, f.ours, f.theirs, f.merged]
            .iter()
            .all(|t| !t.is_empty() && t.len() <= MAX_FILE_BYTES)
}

/// A variable that one side lost, and the lines with it that the other added.
struct Lost<'a> {
    name: &'a str,
    side: MergeSide,
    added: HashSet<&'a str>,
}

/// Find the variables to look at without reading the Makefiles.
fn lost_names<'a>(f: &FileVersions<'a>) -> Vec<Lost<'a>> {
    let mut seen = HashSet::new();
    let names = f.base.lines().filter_map(assigned_name);
    let names: Vec<&str> = names.filter(|n| seen.insert(*n)).collect();
    if names.is_empty() {
        return Vec::new();
    }
    let ours: HashSet<&str> = words(f.ours).collect();
    let theirs: HashSet<&str> = words(f.theirs).collect();
    let mut lost = Vec::new();
    for name in names {
        let (side, adding) = match (ours.contains(name), theirs.contains(name)) {
            (false, true) => (MergeSide::Ours, f.theirs),
            (true, false) => (MergeSide::Theirs, f.ours),
            _ => continue,
        };
        if is_known(name) || !has_word(f.merged, name) {
            continue;
        }
        let added = added_lines(name, f.base, adding);
        if !added.is_empty() {
            lost.push(Lost { name, side, added });
        }
    }
    lost
}

/// The name that `line` may assign.
fn assigned_name(line: &str) -> Option<&str> {
    if line.starts_with('\t') {
        return None;
    }
    let left = line.split_once('=')?.0;
    let left = left.trim_end_matches([':', '?', '+', '!']);
    let name = left.split_whitespace().next_back()?;
    let name = name.trim_start_matches('\u{feff}');
    let plain = name.len() > 1
        && name.chars().all(is_word_char)
        && !name.starts_with(|c: char| c.is_ascii_digit());
    plain.then_some(name)
}

fn is_known(name: &str) -> bool {
    KNOWN.contains(&name)
        || name.ends_with("FLAGS")
        || ["GITHUB_", "LC_", "XDG_"]
            .iter()
            .any(|p| name.starts_with(p))
}

/// The lines with `name`, trimmed, that `adding` has more often than `base`.
fn added_lines<'a>(name: &str, base: &str, adding: &'a str) -> HashSet<&'a str> {
    let mut count: HashMap<&str, usize> = HashMap::new();
    for line in base.lines().filter(|l| has_word(l, name)) {
        *count.entry(line.trim()).or_default() += 1;
    }
    let mut added = HashSet::new();
    for line in adding.lines().filter(|l| has_word(l, name)) {
        match count.get_mut(line.trim()) {
            Some(n) if *n > 0 => *n -= 1,
            _ => {
                added.insert(line.trim());
            }
        }
    }
    added
}

/// The findings of one file, before anything outside it is looked at.
fn check_file(f: &FileVersions) -> Option<Vec<Finding>> {
    let lost = lost_names(f);
    if lost.is_empty() {
        return None;
    }
    let (base, merged) = (scan(f.base)?, scan(f.merged)?);
    let (ours, theirs) = (scan(f.ours)?, scan(f.theirs)?);
    let mut found = Vec::new();
    for Lost { name, side, added } in lost {
        let (removing, adding) = match side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        let (Some((_, value)), Some((set_at, _))) =
            (definition(&base, name), definition(adding, name))
        else {
            continue;
        };
        if value.starts_with('-') || !value.contains(|c: char| c.is_ascii_alphanumeric()) {
            continue;
        }
        if !only_plain(&merged, name) {
            continue;
        }
        let Some((line, used)) = added_use(&merged, adding, name, &added, set_at) else {
            continue;
        };
        let new = new_name(value, &base, removing, &merged);
        // The caller may set a `?=` variable: the default can go on purpose.
        let has_default = |l: &Line| matches!(l.kind, Kind::Assign(n, Op::Default, _) if n == name);
        if new.is_none() && base.iter().any(has_default) {
            continue;
        }
        let (remover, adder) = (side.name(), side.other().name());
        let change = match new {
            Some(new) => format!("{remover} renamed the variable `{name}` to `{new}`"),
            None => format!("{remover} removed the variable `{name}`"),
        };
        found.push(Finding {
            path: Some(f.path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side: Some(side),
            message: format!("{change}, but {adder} added `{used}` (line {line})"),
        });
    }
    Some(found)
}

/// The line and value of the first assignment of `name`, if the file certainly
/// sets it, for every target, and nothing suggests that it may be unset.
fn definition<'a>(lines: &[Line<'a>], name: &str) -> Option<(usize, &'a str)> {
    let mut first = None;
    for line in lines {
        match line.kind {
            Kind::Assign(n, op, value) if n == name => {
                let own = has_word(value, name);
                if line.guarded || op == Op::Shell || own || (first.is_none() && op == Op::Append) {
                    return None;
                }
                first = first.or(Some((line.number, value)));
            }
            Kind::Rule | Kind::Conditional | Kind::Other
                if mentions(line.code(), name)
                    .iter()
                    .any(|m| m.form == Form::Outside) =>
            {
                return None;
            }
            _ => {}
        }
    }
    first
}

/// Whether the file has `name` only in plain references that are always read
/// and that nothing tests.
fn only_plain(lines: &[Line], name: &str) -> bool {
    lines.iter().filter(|l| has_word(l.text, name)).all(|l| {
        !l.guarded
            && !matches!(l.kind, Kind::Comment | Kind::Conditional)
            && !has_word(l.comment(), name)
            && !l.text.contains('[')
            && !l.text.contains("||")
            && !words(l.text).any(|w| w == "test" || w == "if")
            && mentions(l.code(), name)
                .iter()
                .all(|m| matches!(m.form, Form::Plain { .. }))
    })
}

/// The line of the first reference to `name` in the merge that the adding side
/// added, and the reference as written. `set_at` is the line on which the
/// adding side first sets the variable.
fn added_use<'a>(
    merged: &[Line<'a>],
    adding: &[Line],
    name: &str,
    added: &HashSet<&str>,
    set_at: usize,
) -> Option<(usize, &'a str)> {
    let is_added = |text: &str| added.contains(text.trim());
    for (i, line) in merged.iter().enumerate() {
        let recipe = match line.kind {
            Kind::Recipe => true,
            Kind::Rule => false,
            Kind::Assign(_, Op::Set | Op::Append, _) if !has_condition(merged) => false,
            _ => continue,
        };
        for m in mentions(line.code(), name) {
            let Form::Plain { text: used } = m.form else {
                continue;
            };
            let (number, text) = line.physical(m.at);
            if !is_added(text) {
                continue;
            }
            // Make reads this before the assignment: it was empty already.
            let too_early =
                |l: &Line| l.number < set_at && l.text.lines().any(|t| t.trim() == text);
            if (!recipe && adding.iter().any(too_early)) || has_env_note(merged, i) {
                continue;
            }
            return Some((number, used));
        }
    }
    None
}

/// Whether anything in the file depends on a condition.
fn has_condition(lines: &[Line]) -> bool {
    let functions = ["$(if", "$(or", "$(and", "${if", "${or", "${and"];
    lines
        .iter()
        .any(|l| l.kind == Kind::Conditional || functions.iter().any(|f| l.text.contains(f)))
}

/// Whether a comment on line `at`, directly around it, or above its rule says
/// that a variable comes from somewhere else.
fn has_env_note(lines: &[Line], at: usize) -> bool {
    let is_comment = |l: &&Line| l.code().trim().is_empty() && l.kind != Kind::Blank;
    // From the comments above the rule (and its `.PHONY`) to those below `at`.
    let (upto, rest) = lines.split_at(at.min(lines.len()));
    let recipe = rest.first().is_some_and(|l| l.kind == Kind::Recipe);
    let rule = upto.iter().rposition(|l| l.kind == Kind::Rule);
    let start = rule.filter(|_| recipe).unwrap_or(at);
    let above = upto.iter().take(start).rev();
    let above = above.take_while(|l| is_comment(l) || l.text.starts_with(".PHONY"));
    let below = rest.iter().skip(1).take_while(is_comment);
    let own = upto.iter().skip(start).chain(rest.first());
    above.chain(own).chain(below).any(|l| {
        let note = l.comment().to_ascii_lowercase();
        ENV_NOTES.iter().any(|n| note.contains(n))
    })
}

/// The one new variable of the removing side with the lost one's value.
fn new_name<'a>(
    value: &str,
    base: &[Line],
    removing: &[Line<'a>],
    merged: &[Line],
) -> Option<&'a str> {
    let sets = |lines: &[Line], name: &str| {
        let mut kinds = lines.iter().map(|l| l.kind);
        kinds.any(|k| matches!(k, Kind::Assign(n, ..) if n == name))
    };
    let new = removing.iter().filter_map(|l| match l.kind {
        Kind::Assign(n, _, v) if v == value && !sets(base, n) => Some(n),
        _ => None,
    });
    let new: HashSet<&str> = new.collect();
    let name = new.iter().next().copied()?;
    (new.len() == 1 && sets(merged, name)).then_some(name)
}

/// The text of every other file that may set a variable for the Makefile
/// `path`. `None` if they can't all be read, if one of them may set any
/// variable, or if make reads another file of the directory instead.
fn other_texts<'a>(
    path: &str,
    files: &[FileVersions<'a>],
    repo: &dyn RepoFiles,
) -> Option<Vec<Cow<'a, str>>> {
    let dir = split_path(path).0;
    let mut unchanged = repo.files_named(&MAIN.map(String::from))?;
    let shadows = |p: &str| {
        let (d, n) = split_path(p);
        d == dir && p != path && MAIN.contains(&n)
    };
    if unchanged.iter().any(|p| shadows(p)) || files.iter().any(|f| shadows(f.path)) {
        return None;
    }
    unchanged.extend(repo.files_in(".github/workflows")?);
    let changed: HashSet<&str> = files.iter().map(|f| f.path).collect();
    unchanged.retain(|p| p != path && !changed.contains(p.as_str()));
    let read = if unchanged.is_empty() {
        Vec::new()
    } else {
        repo.read(&unchanged)
    };
    if read.len() != unchanged.len() {
        return None;
    }

    let mut texts = Vec::new();
    let others = files.iter().filter(|f| f.path != path);
    let changed = others.map(|f| (f.path, Some(Cow::Borrowed(f.merged))));
    let read = read.into_iter().map(|t| t.map(Cow::Owned));
    for (p, text) in changed.chain(unchanged.iter().map(String::as_str).zip(read)) {
        let text = text.filter(|t| t.len() <= MAX_FILE_BYTES)?;
        let (at, name) = split_path(p);
        let is_parent = at != dir && dir.starts_with(at) && MAIN.contains(&name);
        if is_parent
            && (text.contains("$(MAKE)") || text.contains("${MAKE}"))
            && text.lines().any(|l| is_include(first_word(l.trim()).0))
        {
            return None;
        }
        texts.push(text);
    }
    Some(texts)
}

fn mentions_make(text: &str) -> bool {
    let mut parts = text.as_bytes().windows(4);
    parts.any(|w| w.eq_ignore_ascii_case(b"make"))
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c| !is_word_char(c)).filter(|w| !w.is_empty())
}

fn has_word(text: &str, word: &str) -> bool {
    text.contains(word) && words(text).any(|w| w == word)
}

/// The first word, without a backslash that ends its line, and the rest.
fn first_word(text: &str) -> (&str, &str) {
    let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    (word.trim_end_matches('\\'), rest)
}

fn is_include(word: &str) -> bool {
    matches!(word, "include" | "-include" | "sinclude")
}

#[derive(Clone, Copy, PartialEq)]
enum Op {
    /// `=`, `:=`, `::=` or `:::=`.
    Set,
    /// `?=`.
    Default,
    /// `+=`.
    Append,
    /// `!=`.
    Shell,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind<'a> {
    Blank,
    Comment,
    Recipe,
    Rule,
    /// `ifdef`, `else`, `endif` and the like.
    Conditional,
    /// The name, and the value without a comment.
    Assign(&'a str, Op, &'a str),
    /// `export`, `override`, `vpath` and the like, with whatever follows.
    Other,
}

/// A line of a Makefile, with the ones that a backslash joins to it.
struct Line<'a> {
    /// The first line, from 1.
    number: usize,
    text: &'a str,
    /// Where a comment starts, or the end.
    comment: usize,
    /// Whether it is inside a conditional.
    guarded: bool,
    kind: Kind<'a>,
}

impl<'a> Line<'a> {
    fn code(&self) -> &'a str {
        self.text.get(..self.comment).unwrap_or(self.text)
    }

    fn comment(&self) -> &'a str {
        self.text.get(self.comment..).unwrap_or("")
    }

    /// The number and the trimmed text of the one line that has byte `at`.
    fn physical(&self, at: usize) -> (usize, &'a str) {
        let before = self.text.get(..at).unwrap_or("");
        let start = before.rfind('\n').map_or(0, |i| i + 1);
        let line = self.text.get(start..).and_then(|t| t.lines().next());
        (
            self.number + before.matches('\n').count(),
            line.unwrap_or("").trim(),
        )
    }
}

/// How a line has a name.
#[derive(Clone, Copy, PartialEq)]
enum Form<'a> {
    /// `$(NAME)`, `${NAME}`, or a substitution reference `$(NAME:a=b)`, as
    /// written.
    Plain {
        text: &'a str,
    },
    /// Somewhere in another `$(..)`.
    Wrapped,
    Outside,
}

struct Mention<'a> {
    at: usize,
    form: Form<'a>,
}

/// Every place where `code` has the word `name`.
fn mentions<'a>(code: &'a str, name: &str) -> Vec<Mention<'a>> {
    let mut found = Vec::new();
    if !has_word(code, name) {
        return found;
    }
    let bytes = code.as_bytes();
    let is_word = |b: &u8| is_word_char(char::from(*b));
    let mut i = 0;
    while let Some(b) = bytes.get(i) {
        let at = i;
        if *b == b'$' {
            let Some(end) = reference_end(bytes, i) else {
                i += 2; // `$$`, `$@`
                continue;
            };
            i = end + 1;
            let content = code.get(at + 2..end).unwrap_or("");
            let after = content.strip_prefix(name);
            let form = if after.is_some_and(|rest| is_plain_use(rest, name)) {
                let text = code.get(at..=end).unwrap_or("");
                Form::Plain { text }
            } else if has_word(content, name) {
                Form::Wrapped
            } else {
                continue;
            };
            found.push(Mention { at, form });
        } else if is_word(b) {
            i += bytes.iter().skip(i).take_while(|b| is_word(b)).count();
            if code.get(at..i) == Some(name) {
                let form = Form::Outside;
                found.push(Mention { at, form });
            }
        } else {
            i += 1;
        }
    }
    found
}

/// Whether `$(NAME…)` with `rest` after the name certainly reads the variable
/// `name`: nothing follows it, or a substitution `:a=b` does.
fn is_plain_use(rest: &str, name: &str) -> bool {
    if rest.is_empty() {
        return true;
    }
    let Some(change) = rest.strip_prefix(':') else {
        return false;
    };
    // `${NAME:-a=b}` is shell; `${NAME::=x}` and `${NAME:Ux=y}` are BSD make.
    !change.starts_with(['-', '+', '?', '!', ':', 'U'])
        && !change.contains(['\n', '#'])
        && !has_word(change, name)
        // An `=` in an inner `$(..)` belongs to that one.
        && find(change, b"=").is_some_and(|i| i < change.len())
}

/// Where the `$(` or `${` at `at` closes; `None` if it is neither, or open.
fn reference_end(bytes: &[u8], at: usize) -> Option<usize> {
    let open = *bytes.get(at + 1)?;
    let close = match open {
        b'(' => b')',
        b'{' => b'}',
        _ => return None,
    };
    let mut depth = 0usize;
    for (i, &c) in bytes.iter().enumerate().skip(at + 1) {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// The first of the ASCII characters `stops` outside `$(…)` and `${…}`, and
/// not a `\#`; or the end. `None` if such a reference is not closed.
fn find(text: &str, stops: &[u8]) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut slashes = 0;
    while let Some(&c) = bytes.get(i) {
        if c == b'$' {
            i = match bytes.get(i + 1) {
                Some(b'(' | b'{') => reference_end(bytes, i)? + 1,
                _ => i + 2,
            };
            slashes = 0;
            continue;
        }
        if stops.contains(&c) && (c != b'#' || slashes % 2 == 0) {
            return Some(i);
        }
        slashes = if c == b'\\' { slashes + 1 } else { 0 };
        i += 1;
    }
    Some(text.len())
}

/// The lines of `text` with their numbers, each with the next ones while it
/// ends in a backslash.
fn logical_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut next = 1;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let number = next;
        let mut len = 0;
        for line in rest.split_inclusive('\n') {
            len += line.len();
            next += 1;
            let line = line.trim_end_matches(['\r', '\n']);
            if (line.len() - line.trim_end_matches('\\').len()) % 2 == 0 {
                break;
            }
        }
        let (line, after) = rest.split_at(len);
        rest = after;
        Some((number, line))
    })
}

/// Read a Makefile. `None` if it has anything that may set variables in a way
/// this doesn't follow, or that it doesn't know.
fn scan(text: &str) -> Option<Vec<Line<'_>>> {
    if words(text).any(|w| matches!(w, "eval" | "guile" | "RECIPEPREFIX" | "MAKEFILES")) {
        return None;
    }
    let mut lines = Vec::new();
    // How many conditionals (`ifdef`) are open.
    let mut depth = 0usize;
    // Whether a line with a tab belongs to the last rule.
    let mut in_rule = false;
    for (number, text) in logical_lines(text) {
        let comment = find(text, b"#")?;
        let code = text.get(..comment)?.trim();
        let recipe = in_rule && text.starts_with('\t');
        let kind = if text.trim().is_empty() {
            Kind::Blank
        } else if recipe {
            Kind::Recipe
        } else if code.is_empty() {
            Kind::Comment
        } else if text.starts_with('\t') {
            return None;
        } else {
            let kind = statement(code)?;
            if kind != Kind::Conditional {
                in_rule = kind == Kind::Rule;
            }
            kind
        };
        if kind == Kind::Conditional {
            match first_word(code).0 {
                "else" if depth > 0 => {}
                "else" => return None,
                "endif" => depth = depth.checked_sub(1)?,
                _ => depth += 1,
            }
        }
        lines.push(Line {
            number,
            text,
            comment,
            guarded: depth > 0,
            kind,
        });
    }
    (depth == 0).then_some(lines)
}

/// Read a line, without its comment, that is not part of a recipe.
fn statement(code: &str) -> Option<Kind<'_>> {
    let mut rest = code;
    let mut modified = false;
    loop {
        let (word, after) = first_word(rest);
        match word {
            "override" | "export" | "unexport" | "private" | "undefine" => {
                modified = true;
                rest = after.trim_start();
            }
            "ifeq" | "ifneq" | "ifdef" | "ifndef" | "else" | "endif" => {
                return Some(Kind::Conditional)
            }
            "vpath" => return Some(Kind::Other),
            "define" | "endef" | "load" | "-load" => return None,
            // BSD make.
            ".if" | ".ifdef" | ".ifndef" | ".ifmake" | ".ifnmake" | ".elif" | ".else"
            | ".endif" | ".for" | ".endfor" | ".include" | ".-include" | ".sinclude" => {
                return None
            }
            _ if is_include(word) || word.starts_with("<<<<<<<") || word.starts_with(">>>>>>>") => {
                return None
            }
            _ => break,
        }
    }
    let (left, right) = rest.split_at(find(rest, b":=")?);
    if modified {
        // `export $(NAMES)` may be about any variable.
        return (!left.contains('$')).then_some(Kind::Other);
    }
    if right.is_empty() {
        return None;
    }
    let after = right.trim_start_matches(':');
    let Some(value) = after.strip_prefix('=') else {
        return Some(Kind::Rule);
    };
    let (name, op) = match left.chars().next_back() {
        _ if right.starts_with(':') => (left, Op::Set),
        Some('?') => (left.trim_end_matches('?'), Op::Default),
        Some('+') => (left.trim_end_matches('+'), Op::Append),
        Some('!') => (left.trim_end_matches('!'), Op::Shell),
        _ => (left, Op::Set),
    };
    let name = name.trim();
    let known = !name.is_empty() && !name.contains(char::is_whitespace) && !name.contains('$');
    known.then_some(Kind::Assign(name, op, value.trim()))
}
