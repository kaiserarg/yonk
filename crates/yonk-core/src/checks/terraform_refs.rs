//! A new `var.region` or `local.x` in Terraform after the other side renamed
//! or removed it (bead yonk-1lp83.228).
//!
//! All `.tf` files of one directory are one module. One side renames
//! `variable "region"` in `variables.tf`, the other adds `value = var.region`
//! to `main.tf`. The merge is clean, but Terraform refuses the module with
//! "Reference to undeclared input variable" ("undeclared local value" for a
//! `local.x`). Each lost name is one [`FindingKind::BrokenReference`], at the
//! first file, by path, to which the other side added a use.
//!
//! A name is lost if base and the adding side declare it, and the removing
//! side, the merge and the unchanged files of the directory don't. The removing
//! side must not use it any more: otherwise it was broken before the merge.
//!
//! A small scanner reads the files, and only when one side changed a file whose
//! base has the word `variable` or `locals`, and the other changed one with
//! `var.` or `local.`. The files of the adding side and the merge are read only
//! when a declaration went away, and the repository is asked only when there is
//! something to report.
//!
//! # What is missed
//!
//! Whatever can't be told with certainty gives no finding:
//!
//! - A directory whose files are not all known through
//!   [`RepoFiles::files_in`], or with a `.tf` file that can't be read: too
//!   large, a path with spaces, conflict markers, or syntax the scanner doesn't
//!   know.
//! - A directory with a `.tf.json` or override file, or with files of OpenTofu
//!   (`.tofu`) or Terragrunt (`terragrunt.hcl`), which may declare the name.
//! - A `${var.region}` in a heredoc, and any use in `provider`, `providers`,
//!   `required_providers`, `depends_on` or `ignore_changes`: `local.x` may be a
//!   configuration of the provider `local` there, or an attribute.
//! - A directory where `var` or `local` may be a name of its own, as in
//!   `[for var in xs : var.id]` or `dynamic "var"`, or is not followed by a
//!   plain name (`var["region"]`).
//! - A name that the removing side still uses somewhere.
//! - Uses in `.tftest.hcl` and `.tfvars` files, and arguments of a `module`
//!   block that calls the directory.
//!
//! Known limit: a `.tf` file that is generated or ignored by Git is not seen,
//! so a name declared only there looks undeclared.

use super::{FileVersions, Finding, FindingKind, MergeSide, RepoFiles, MAX_FILE_BYTES};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// Deepest nesting of blocks, and of `${` in strings, read; a deeper file is
/// not judged.
const MAX_DEPTH: usize = 64;

/// Arguments whose value names providers, resources or attributes.
const NOT_VALUES: [&str; 4] = ["provider", "providers", "depends_on", "ignore_changes"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Kind {
    Var,
    Local,
}

impl Kind {
    /// The kind that `word` starts a reference to.
    fn of(word: &str) -> Option<Self> {
        match word {
            "var" => Some(Kind::Var),
            "local" => Some(Kind::Local),
            _ => None,
        }
    }

    fn root(self) -> &'static str {
        match self {
            Kind::Var => "var",
            Kind::Local => "local",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Kind::Var => "variable",
            Kind::Local => "local value",
        }
    }
}

/// What a reference names: `var.region` is `(Kind::Var, "region")`.
type Name<'a> = (Kind, &'a str);

struct Decl<'a> {
    name: Name<'a>,
    /// The text of the block, or the value of the local.
    body: &'a str,
}

struct Use<'a> {
    name: Name<'a>,
    /// Its offset in [`Scan::text`].
    at: usize,
    /// Whether it certainly is a reference to the variable or local.
    certain: bool,
}

/// One version of a file.
struct Scan<'a> {
    text: &'a str,
    decls: Vec<Decl<'a>>,
    uses: Vec<Use<'a>>,
}

impl Scan<'_> {
    fn declares(&self, name: Name) -> bool {
        self.decls.iter().any(|d| d.name == name)
    }

    fn mentions(&self, name: Name) -> bool {
        self.uses.iter().any(|u| u.name == name)
    }

    /// The line, from 1, of the first certain use of `name`.
    fn use_line(&self, name: Name) -> Option<usize> {
        let first = self.uses.iter().find(|u| u.certain && u.name == name)?;
        Some(1 + self.text.get(..first.at)?.matches('\n').count())
    }
}

/// All versions of one file.
struct Versions<'a> {
    path: &'a str,
    base: Scan<'a>,
    removing: Scan<'a>,
    adding: Scan<'a>,
    merged: Scan<'a>,
}

impl<'a> Versions<'a> {
    fn read(f: &FileVersions<'a>, remover: MergeSide) -> Option<Self> {
        Some(Versions {
            path: f.path,
            base: scan(f.base)?,
            removing: scan(text_of(f, remover))?,
            adding: scan(text_of(f, remover.other()))?,
            merged: scan(f.merged)?,
        })
    }

    /// The line of the first use of `name` if the adding side added one here.
    fn added_use(&self, name: Name) -> Option<usize> {
        let certain = |u: &&Use| u.certain && u.name == name;
        let added = self.adding.uses.iter().filter(certain).count();
        let had = self.base.uses.iter().filter(|u| u.name == name).count();
        (added > had).then(|| self.merged.use_line(name)).flatten()
    }
}

/// Push a finding onto `out` for each variable and local value that one side
/// removed from a module while the other side added a use of it.
pub(super) fn run(files: &[FileVersions], repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    let Some(repo) = repo else { return };
    let mut modules: BTreeMap<&str, Vec<&FileVersions>> = BTreeMap::new();
    for f in files {
        let (dir, name) = split_path(f.path);
        if is_module_file(name) {
            modules.entry(dir).or_default().push(f);
        }
    }
    for (dir, mut module) in modules {
        let small = |t: &str| t.len() <= MAX_FILE_BYTES;
        if !module
            .iter()
            .all(|f| [f.base, f.ours, f.theirs, f.merged].into_iter().all(small))
        {
            continue;
        }
        module.sort_by_key(|f| f.path);
        for remover in [MergeSide::Ours, MergeSide::Theirs] {
            if !may_break(&module, remover) {
                continue;
            }
            // `None`: something in the module can't be read with certainty.
            let found = check_module(dir, &module, remover, files, repo);
            out.extend(found.unwrap_or_default());
        }
    }
}

/// The directory of `path`, without a slash at its end, and the file name.
fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// Whether Terraform reads the file `name` as a part of the module.
fn is_module_file(name: &str) -> bool {
    name.ends_with(".tf") && !name.starts_with('.')
}

/// Whether the file `name` may declare or replace what the scanner can't see.
fn hides_declarations(name: &str) -> bool {
    let endings = [".tf.json", "_override.tf", ".tofu", ".tofu.json"];
    matches!(name, "override.tf" | "terragrunt.hcl") || endings.iter().any(|e| name.ends_with(e))
}

fn text_of<'a>(f: &FileVersions<'a>, side: MergeSide) -> &'a str {
    match side {
        MergeSide::Ours => f.ours,
        MergeSide::Theirs => f.theirs,
    }
}

/// Whether the texts alone allow that `remover` removed a declaration and the
/// other side added a use. Nothing is scanned before this.
fn may_break(module: &[&FileVersions], remover: MergeSide) -> bool {
    let changed_with = |side: MergeSide, in_base: bool, words: [&str; 2]| {
        module.iter().any(|f| {
            let text = text_of(f, side);
            let searched = if in_base { f.base } else { text };
            text != f.base && words.iter().any(|w| searched.contains(w))
        })
    };
    changed_with(remover, true, ["variable", "locals"])
        && changed_with(remover.other(), false, ["var.", "local."])
}

/// The names that `remover` no longer declares anywhere in the module.
fn lost_names<'a>(module: &[&FileVersions<'a>], remover: MergeSide) -> Option<BTreeSet<Name<'a>>> {
    let mut had = BTreeSet::new();
    let mut has = HashSet::new();
    for f in module {
        let text = text_of(f, remover);
        if text != f.base {
            had.extend(scan(f.base)?.decls.iter().map(|d| d.name));
            has.extend(scan(text)?.decls.iter().map(|d| d.name));
        }
    }
    had.retain(|name| !has.contains(name));
    Some(had)
}

fn check_module(
    dir: &str,
    module: &[&FileVersions],
    remover: MergeSide,
    files: &[FileVersions],
    repo: &dyn RepoFiles,
) -> Option<Vec<Finding>> {
    let mut lost = lost_names(module, remover)?;
    if lost.is_empty() {
        return None;
    }
    let all: Option<Vec<Versions>> = module.iter().map(|f| Versions::read(f, remover)).collect();
    let all = all?;
    lost.retain(|&name| {
        all.iter().any(|f| f.adding.declares(name))
            && !all.iter().any(|f| f.merged.declares(name))
            && !all.iter().any(|f| f.removing.mentions(name))
            && all.iter().any(|f| f.added_use(name).is_some())
    });
    if lost.is_empty() {
        return None;
    }

    let texts = unchanged_texts(dir, files, repo)?;
    for text in &texts {
        let unchanged = scan(text)?;
        lost.retain(|&name| !unchanged.declares(name) && !unchanged.mentions(name));
    }
    let found = lost.iter().filter_map(|&name| {
        let (path, line) = all
            .iter()
            .find_map(|f| Some((f.path, f.added_use(name)?)))?;
        let (kind, plain) = name;
        let (noun, root) = (kind.noun(), kind.root());
        let (from, old) = all
            .iter()
            .find_map(|f| Some((f.path, f.base.decls.iter().find(|d| d.name == name)?)))?;
        let change = match new_name(old, &all) {
            Some(new) => format!("renamed the {noun} `{plain}` to `{new}` in {from}"),
            None => format!("removed the {noun} `{plain}` from {from}"),
        };
        Some(Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: plain.to_string(),
            side: Some(remover),
            message: format!(
                "{} {change}, but {} added `{root}.{plain}` (line {line})",
                remover.name(),
                remover.other().name()
            ),
        })
    });
    Some(found.collect())
}

/// The texts of the module's files that the merge didn't change; `None` unless
/// they are all known and nothing else may declare a name.
fn unchanged_texts(dir: &str, files: &[FileVersions], repo: &dyn RepoFiles) -> Option<Vec<String>> {
    let hides = |path: &str| {
        let (parent, name) = split_path(path);
        parent == dir && hides_declarations(name)
    };
    if files.iter().any(|f| hides(f.path)) {
        return None;
    }
    let mut paths = repo.files_in(dir)?;
    if paths.iter().any(|p| hides(p)) {
        return None;
    }
    paths.retain(|p| is_module_file(split_path(p).1) && !files.iter().any(|f| f.path == p));
    if paths.is_empty() {
        return Some(Vec::new());
    }
    let texts: Vec<String> = repo.read(&paths).into_iter().collect::<Option<_>>()?;
    let complete = texts.len() == paths.len() && texts.iter().all(|t| t.len() <= MAX_FILE_BYTES);
    complete.then_some(texts)
}

/// The name `old` was renamed to: the one new declaration of the removing side
/// with its body, unless another lost one had that body too.
fn new_name<'a>(old: &Decl, all: &[Versions<'a>]) -> Option<&'a str> {
    let alike = |d: &&Decl| d.name.0 == old.name.0 && d.body == old.body;
    let base = || all.iter().flat_map(|f| &f.base.decls);
    let removing = || all.iter().flat_map(|f| &f.removing.decls);
    let mut lost = base()
        .filter(alike)
        .filter(|d| !removing().any(|r| r.name == d.name));
    let mut new = removing()
        .filter(alike)
        .filter(|d| !base().any(|b| b.name == d.name));
    let (_, renamed) = (lost.next()?, new.next()?);
    let certain = !old.body.is_empty()
        && lost.next().is_none()
        && new.next().is_none()
        && all.iter().any(|f| f.merged.declares(renamed.name));
    certain.then_some(renamed.name.1)
}

/// An open block.
struct Block<'a> {
    kind: &'a str,
    /// The name, if this declares a variable.
    variable: Option<&'a str>,
    /// Where its body starts.
    start: usize,
}

/// The declarations and uses in `text`; `None` when they are not certain. Not
/// recursive: blocks may nest deeper than the stack.
///
/// The [`Cursor`] is the one of `structured::added_twice_terraform`, which also
/// records the uses.
fn scan(text: &str) -> Option<Scan<'_>> {
    let mut cursor = Cursor::new(text);
    let text = cursor.text;
    let mut decls = Vec::new();
    let mut open: Vec<Block<'_>> = Vec::new();
    loop {
        let closes = match cursor.next()? {
            Tok::Newline => false,
            Tok::End => break,
            Tok::Close(b'}') => true,
            Tok::Ident(name) => match cursor.next()? {
                Tok::Eq => {
                    let block = open.last()?;
                    let start = cursor.at;
                    cursor.certain =
                        block.kind != "required_providers" && !NOT_VALUES.contains(&name);
                    let closes = cursor.value()?;
                    if open.len() == 1 && block.kind == "locals" {
                        let end = cursor.at - usize::from(closes);
                        decls.push(Decl {
                            name: (Kind::Local, name),
                            body: text.get(start..end)?.trim(),
                        });
                    }
                    closes
                }
                first => {
                    let labels = cursor.labels(first)?;
                    open.push(open_block(name, &labels, &open, cursor.at)?);
                    false
                }
            },
            _ => return None,
        };
        if !closes {
            continue;
        }
        let block = open.pop()?;
        if let Some(name) = block.variable {
            decls.push(Decl {
                name: (Kind::Var, name),
                body: text.get(block.start..cursor.at - 1)?.trim(),
            });
        }
        match cursor.next()? {
            Tok::Newline => {}
            Tok::End => break,
            _ => return None,
        }
    }
    open.is_empty().then_some(Scan {
        text,
        decls,
        uses: cursor.uses,
    })
}

/// The block `kind` with `labels` inside the `open` ones; `None` if it is
/// nested too deep, or hides or declares names in a way that is not clear.
fn open_block<'a>(
    kind: &'a str,
    labels: &[&'a str],
    open: &[Block],
    start: usize,
) -> Option<Block<'a>> {
    let is_unclear = |label: &&str| {
        label.contains(['$', '%', '\\']) || (kind == "dynamic" && Kind::of(label).is_some())
    };
    let in_locals = open.len() == 1 && open.iter().any(|b| b.kind == "locals");
    if open.len() >= MAX_DEPTH || in_locals || labels.iter().any(is_unclear) {
        return None;
    }
    let variable = match (kind, labels) {
        ("variable", [name]) if open.is_empty() => Some(*name),
        ("locals", []) => None,
        ("variable" | "locals", _) if open.is_empty() => return None,
        _ => None,
    };
    Some(Block {
        kind,
        variable,
        start,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok<'a> {
    Ident(&'a str),
    /// The raw text between the quotes.
    Str(&'a str),
    Newline,
    /// A single `=`.
    Eq,
    /// `{`, `[` or `(`.
    Open(u8),
    /// `}`, `]` or `)`.
    Close(u8),
    Comma,
    Dot,
    /// A number, a heredoc or another operator.
    Other,
    /// The end of the file.
    End,
}

/// Reads tokens one by one. Every method that returns an `Option` returns
/// `None` when the text can't be read with certainty.
struct Cursor<'a> {
    text: &'a str,
    /// The next byte.
    at: usize,
    /// How many `${` and `%{` are open around it.
    depth: usize,
    /// Whether a use here certainly is one.
    certain: bool,
    uses: Vec<Use<'a>>,
}

impl<'a> Cursor<'a> {
    fn new(text: &'a str) -> Self {
        Cursor {
            text: text.strip_prefix('\u{feff}').unwrap_or(text),
            at: 0,
            depth: 0,
            certain: true,
            uses: Vec::new(),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    /// Skip `s` if it is next; whether it was.
    fn eat(&mut self, s: &str) -> bool {
        let rest = self.text.as_bytes().get(self.at..).unwrap_or_default();
        let found = rest.starts_with(s.as_bytes());
        if found {
            self.at += s.len();
        }
        found
    }

    /// The next token, without the comments before it.
    fn next(&mut self) -> Option<Tok<'a>> {
        loop {
            let Some(b) = self.peek() else {
                return Some(Tok::End);
            };
            if self.eat("#") || self.eat("//") {
                let rest = self.text.get(self.at..)?;
                self.at += rest.find('\n').unwrap_or(rest.len());
                continue;
            }
            if self.eat("/*") {
                self.at += self.text.get(self.at..)?.find("*/")? + 2;
                continue;
            }
            if self.eat("\n") || self.eat("\r\n") {
                return Some(Tok::Newline);
            }
            if self.eat("<<") {
                self.heredoc()?;
                return Some(Tok::Other);
            }
            if ["==", "!=", "<=", ">=", "=>"].iter().any(|op| self.eat(op)) {
                return Some(Tok::Other);
            }
            if let Some(word) = self.word() {
                let is_number = word.starts_with(|c: char| c.is_numeric());
                return Some(if is_number {
                    Tok::Other
                } else {
                    Tok::Ident(word)
                });
            }
            self.at += 1;
            return Some(match b {
                b' ' | b'\t' => continue,
                b'"' => Tok::Str(self.string()?),
                b'=' => Tok::Eq,
                b',' => Tok::Comma,
                b'.' => Tok::Dot,
                b'{' | b'[' | b'(' => Tok::Open(b),
                b'}' | b']' | b')' => Tok::Close(b),
                b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'!' | b'<' | b'>' | b'?'
                | b':' | b'~' => Tok::Other,
                _ => return None,
            });
        }
    }

    /// Skip an identifier or a number (`n-a` is one name).
    fn word(&mut self) -> Option<&'a str> {
        let rest = self.text.get(self.at..)?;
        if rest.starts_with('-') {
            return None;
        }
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(rest.len());
        self.at += end;
        rest.get(..end).filter(|word| !word.is_empty())
    }

    /// Skip the rest of a string whose first quote was just read; its text.
    fn string(&mut self) -> Option<&'a str> {
        let start = self.at;
        loop {
            let b = self.peek()?;
            match b {
                b'"' => {
                    let text = self.text.get(start..self.at)?;
                    self.at += 1;
                    return Some(text);
                }
                b'\n' => return None,
                b'\\' => {
                    self.at += 1;
                    if self.peek()? == b'\n' {
                        return None;
                    }
                    self.at += 1;
                }
                _ => self.template_byte(b)?,
            }
        }
    }

    /// Skip a heredoc whose `<<` was just read, up to the line break after its
    /// end marker. A use in it is not certain.
    fn heredoc(&mut self) -> Option<()> {
        self.eat("-");
        let marker = self
            .word()
            .filter(|word| !word.starts_with(|c: char| c.is_numeric()))?;
        if !(self.eat("\n") || self.eat("\r\n")) {
            return None;
        }
        let certain = std::mem::replace(&mut self.certain, false);
        loop {
            // At the start of a line.
            let rest = self.text.get(self.at..)?;
            let line = rest.get(..rest.find('\n')?)?;
            if line.trim() == marker {
                self.at += line.strip_suffix('\r').unwrap_or(line).len();
                self.certain = certain;
                return Some(());
            }
            loop {
                let b = self.peek()?;
                if b == b'\n' {
                    self.at += 1;
                    break;
                }
                self.template_byte(b)?;
            }
        }
    }

    /// Skip `b`, the next byte of a string or heredoc, with the whole `${...}`
    /// or `%{...}` that it may start.
    fn template_byte(&mut self, b: u8) -> Option<()> {
        self.at += 1;
        if !matches!(b, b'$' | b'%') {
            return Some(());
        }
        let mut run = 1;
        while self.peek() == Some(b) {
            self.at += 1;
            run += 1;
        }
        if self.peek() != Some(b'{') {
            return Some(());
        }
        self.at += 1;
        match run {
            1 => self.interpolation(),
            // `$${` is a literal `${`.
            2 => Some(()),
            _ => None,
        }
    }

    /// Read the rest of a `${` or `%{`, to its `}`.
    fn interpolation(&mut self) -> Option<()> {
        if self.depth >= MAX_DEPTH {
            return None;
        }
        self.depth += 1;
        let mut open = Vec::new();
        let mut last = Last::Other;
        loop {
            let tok = self.next()?;
            if tok == Tok::Newline {
                continue;
            }
            last = self.follow(last, tok)?;
            match tok {
                Tok::Open(b) => open.push(b),
                Tok::Close(b'}') if open.is_empty() => break,
                Tok::Close(b) => close(&mut open, b)?,
                Tok::End => return None,
                _ => {}
            }
        }
        self.depth -= 1;
        Some(())
    }

    /// Read the value of an argument and what ends it: a line break, or the
    /// `}` of the block. Whether it was the `}`.
    fn value(&mut self) -> Option<bool> {
        let mut open = Vec::new();
        let mut is_empty = true;
        let mut last = Last::Other;
        loop {
            let tok = self.next()?;
            if tok == Tok::Newline && !open.is_empty() {
                continue;
            }
            last = self.follow(last, tok)?;
            match tok {
                Tok::Open(b) => open.push(b),
                Tok::End => return None,
                Tok::Newline | Tok::Close(b'}') if open.is_empty() => {
                    return (!is_empty).then_some(tok != Tok::Newline);
                }
                Tok::Close(b) => close(&mut open, b)?,
                Tok::Eq | Tok::Comma if open.is_empty() => return None,
                _ => {}
            }
            is_empty = false;
        }
    }

    /// Record the use that `tok`, just read, completes after `last`. `None` for
    /// a `var` or `local` that is not the start of `var.name`.
    fn follow(&mut self, last: Last, tok: Tok<'a>) -> Option<Last> {
        Some(match (last, tok) {
            (Last::Root(kind, at), Tok::Dot) => Last::RootDot(kind, at),
            (Last::RootDot(kind, at), Tok::Ident(name)) => {
                self.uses.push(Use {
                    name: (kind, name),
                    at,
                    certain: self.certain,
                });
                Last::Other
            }
            (Last::Root(..) | Last::RootDot(..), _) => return None,
            (_, Tok::Dot) => Last::Dot,
            (Last::Other, Tok::Ident(word)) => match Kind::of(word) {
                Some(kind) => Last::Root(kind, self.at - word.len()),
                None => Last::Other,
            },
            _ => Last::Other,
        })
    }

    /// The labels of a block, of which `tok` is the first or its `{`, which is
    /// skipped.
    fn labels(&mut self, mut tok: Tok<'a>) -> Option<Vec<&'a str>> {
        let mut labels = Vec::new();
        loop {
            match tok {
                Tok::Str(label) | Tok::Ident(label) => labels.push(label),
                Tok::Open(b'{') => return Some(labels),
                _ => return None,
            }
            tok = self.next()?;
        }
    }
}

/// What the last token of an expression was, for [`Cursor::follow`].
#[derive(Clone, Copy)]
enum Last {
    Other,
    /// A `.` that is not right after a root.
    Dot,
    /// `var` or `local`, and its offset.
    Root(Kind, usize),
    /// The `.` after it.
    RootDot(Kind, usize),
}

/// Close the innermost of the `open` brackets with `b`; `None` when it is of
/// another kind.
fn close(open: &mut Vec<u8>, b: u8) -> Option<()> {
    matches!((open.pop()?, b), (b'{', b'}') | (b'[', b']') | (b'(', b')')).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Declarations as `var.x=body`, and uses as `var.x@line`, with a `?` when
    /// not certain.
    fn read(text: &str) -> Option<(Vec<String>, Vec<String>)> {
        let scan = scan(text)?;
        let show = |(kind, name): Name| format!("{}.{name}", kind.root());
        let decls = scan.decls.iter();
        let decls = decls.map(|d| format!("{}={}", show(d.name), d.body));
        let uses = scan.uses.iter().map(|u| {
            let line = 1 + scan.text[..u.at].matches('\n').count();
            let doubt = if u.certain { "" } else { "?" };
            format!("{}@{line}{doubt}", show(u.name))
        });
        Some((decls.collect(), uses.collect()))
    }

    #[test]
    fn declarations_and_uses() {
        let cases: &[(&str, &[&str], &[&str])] = &[
            ("", &[], &[]),
            ("\u{feff}variable \"a\" {}", &["var.a="], &[]),
            (
                "variable \"a\" {\r\n type = string\r\n}\r\n",
                &["var.a=type = string"],
                &[],
            ),
            ("variable a { type = string }", &["var.a=type = string"], &[]),
            (
                "locals {\n a = 1\n b-c = [\n 2\n ]\n}\n",
                &["local.a=1", "local.b-c=[\n 2\n ]"],
                &[],
            ),
            ("locals { a = 1 }", &["local.a=1"], &[]),
            // Only top-level blocks declare.
            ("t {\n variable \"a\" {}\n locals {\n b = 1\n }\n}\n", &[], &[]),
            // Uses.
            ("t {\n n = var.a-b\n}\n", &[], &["var.a-b@2"]),
            ("t { n = [var.a, local.a.b[0].c] }", &[], &["var.a@1", "local.a@1"]),
            ("t { n = f(\nvar\n.a...) }", &[], &["var.a@2"]),
            ("t { n = \"x${var.a}y%{ if local.b }z%{ endif }\" }", &[], &["var.a@1", "local.b@1"]),
            ("t { n = m[\"${f(\"${var.a}\")}\"] }", &[], &["var.a@1"]),
            ("t { n = <<-E\n var.a ${var.b} $${var.c}\n E\n m = var.d\n}", &[], &["var.b@2?", "var.d@4"]),
            ("t { n = \"${var\n.a}\" }", &[], &["var.a@1"]),
            // Not uses.
            ("t { n = [a.\nvar.b, \"${a.\nvar.b}\"] }", &[], &[]),
            ("t { n = module.var.a + x[0].local.b }", &[], &[]),
            ("t { n = \"var.a $${var.b} %%{var.c}\" }", &[], &[]),
            ("t {\n # var.a\n // var.a\n n = 1 /* var.a */\n}\n", &[], &[]),
            // Not certain.
            ("t { provider = local.a }", &[], &["local.a@1?"]),
            ("t { depends_on = [var.a] }", &[], &["var.a@1?"]),
            (
                "terraform {\n required_providers {\n local = { configuration_aliases = [local.a] }\n }\n}\n",
                &[],
                &["local.a@3?"],
            ),
        ];
        for (text, decls, uses) in cases {
            let (got_decls, got_uses) = read(text).unwrap_or_else(|| panic!("unread: {text:?}"));
            assert_eq!(got_decls, *decls, "{text:?}");
            assert_eq!(got_uses, *uses, "{text:?}");
        }
    }

    #[test]
    fn unclear_texts_are_not_read() {
        for text in [
            // `var` and `local` as names of their own.
            "t { n = [for var in xs : var.id] }",
            "t { n = \"%{ for local in xs }%{ endfor }\" }",
            "t { iterator = local }",
            "t { n = var }",
            "t { n = \"${var}\" }",
            "t { n = var[\"a\"] }",
            "t { n = var.0 }",
            "t { n = var.*.a }",
            "t {\n dynamic \"var\" {}\n}\n",
            // Declarations of another shape.
            "variable {}",
            "variable \"a\" \"b\" {}",
            "variable \"a$\" {}",
            "variable \"a\\n\" {}",
            "locals \"a\" {}",
            "locals {\n t {}\n}\n",
            // Not closed, or not HCL.
            "n = 1\n",
            "t {",
            "}",
            "t { n = (1] }",
            "t { n = \"a",
            "t { n = \"\\",
            "t { n = \"${a\" }",
            "t { n = \"$$${var.a}\" }",
            "/* x",
            "t {\n n = <<E\n}\n",
            "t {\n n = <<E\n${\nE\n}\n",
            "<<<<<<< ours\nt {}\n=======\n>>>>>>> theirs\n",
            "t {\n<<<<<<< ours\n n = 1\n=======\n n = 2\n>>>>>>> theirs\n}\n",
            "t { n = @ }",
            "t { n = é.\u{a0} }",
        ] {
            assert!(read(text).is_none(), "{text:?}");
        }
    }

    #[test]
    fn nesting_is_limited() {
        let blocks = |n: usize| format!("{}{}", "t {\n".repeat(n), "}\n".repeat(n));
        assert!(scan(&blocks(MAX_DEPTH)).is_some());
        assert!(scan(&blocks(MAX_DEPTH + 1)).is_none());
        let strings = |n: usize| {
            let (start, end) = ("\"${".repeat(n), "}\"".repeat(n));
            format!("t {{\n n = {start}var.a{end}\n}}\n")
        };
        assert!(scan(&strings(MAX_DEPTH)).is_some());
        assert!(scan(&strings(MAX_DEPTH + 1)).is_none());
        assert!(scan(&strings(100_000)).is_none());
    }

    #[test]
    fn nothing_is_scanned_without_both_changes() {
        let decl = "variable \"a\" {}\n";
        let uses = "output \"o\" {\n value = var.a\n}\n";
        let file = |base, ours, theirs| FileVersions {
            path: "a.tf",
            base,
            ours,
            theirs,
            merged: "",
        };
        // One file each: base, removing side, adding side.
        let gate = |texts: &[[&'static str; 3]]| {
            let ours: Vec<_> = texts.iter().map(|[b, r, a]| file(b, r, a)).collect();
            let theirs: Vec<_> = texts.iter().map(|[b, r, a]| file(b, a, r)).collect();
            let ours = may_break(&ours.iter().collect::<Vec<_>>(), MergeSide::Ours);
            let theirs = may_break(&theirs.iter().collect::<Vec<_>>(), MergeSide::Theirs);
            assert_eq!(ours, theirs, "{texts:?}");
            ours
        };
        assert!(gate(&[[decl, "", decl], ["", "", uses]]));
        // No declaration in a file the remover changed.
        assert!(!gate(&[[decl, decl, decl], ["", "", uses]]));
        assert!(!gate(&[["", decl, ""], ["", "", uses]]));
        // No use in a file the other side changed.
        assert!(!gate(&[[decl, "", decl], [uses, uses, uses]]));
        assert!(!gate(&[[decl, "", decl], [uses, uses, ""]]));
    }
}
