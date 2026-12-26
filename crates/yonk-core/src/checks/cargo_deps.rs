//! A new use of a dependency the other side removed from `Cargo.toml`: in Rust
//! code (bead yonk-heuc5), or as `x.workspace = true` (bead yonk-1lp83.97).
//!
//! # In Rust code
//!
//! One side stops using `anyhow` and removes it from `Cargo.toml`; the other
//! adds a function that returns `anyhow::Result`. Each file merges on its
//! own, so the use is kept, nothing provides the crate, and `cargo build`
//! stops with "use of unresolved module or unlinked crate".
//!
//! The rule, per `Cargo.toml` of the merge: a crate was a plain dependency
//! (`[dependencies]`, not optional, not under `target`) in base and on the
//! side that added the use, and no dependency table of the other side or of
//! the merge lists it, by key or by `package = `. A Rust file of that package
//! has more paths through the crate (`anyhow::Result`, `use anyhow::..`) on
//! the adding side than in base, and still has one in the merge. Paths in a
//! `#[derive(thiserror::Error)]` are counted the same way, on their own, except
//! behind any `cfg` or in a `cfg_attr`. So are paths in the arguments of a
//! standard macro that takes plain values (`println!("{}", anyhow::f())`), also
//! nested in groups and other such macros. The finding is a
//! [`FindingKind::BrokenReference`] to the crate, blaming the side that removed
//! it. Names are compared with `-` as `_`.
//!
//! A crate whose only entry in base and on the adding side was a plain one in
//! `[dev-dependencies]` (bead yonk-1lp83.394) follows the same rule, but only for
//! uses in the targets of `tests/`, `benches/` and `examples/`: nothing in `src/`
//! can use it in a normal build.
//!
//! Nothing is reported when it is not certain that the path means that crate:
//! the package's files of the merge bind the name otherwise (a module, an
//! `extern crate`, a type, a `use`), the using file has a glob import that may
//! bring it in or a `cfg` other than `cfg(test)`, a new dependency has a
//! similar name (`md-5` for `md5`), or a manifest or a Rust file that names the
//! crate cannot be read. Nor when the removing side still uses the crate: that
//! was broken before the merge. In edition 2015, or an unknown one, only derives
//! are checked: a `use` path starts at the crate root there. A path in a macro's
//! arguments does not count when the file imports a macro of a standard name from
//! elsewhere (`use defmt::println`), or a file of the package defines one.
//!
//! Limits: in a macro's arguments, not found are uses in any other macro, also
//! one inside a standard one (`assert!(matches!(x, anyhow::K))`), in arguments
//! with the keyword of an item (`use`, `fn`, `struct`, ..), which may bind the
//! name, and after `as`. Not seen are a `println!` of the crate's own that an
//! unchanged file other than the crate root defines, or that a `#[macro_use]
//! extern crate` brings in, and a `cfg` on the `mod b;` line in another file.
//! Only files where Cargo looks by default are checked: `src/`, and the
//! targets in `tests/`, `examples/` and `benches/`.
//!
//! Still missed for a dev-dependency: uses in `src/` under `cfg(test)`, and in
//! modules below `tests/` such as `tests/common/mod.rs`; the old table
//! `dev_dependencies`; a crate that another table lists too; an example with any
//! `cfg`, as Cargo builds examples without `cfg(test)`; and every use in a package
//! that sets `autotests`, `autobenches` or `autoexamples` to `false`, or has a
//! target with `required-features`: the file may not be built.
//!
//! # In a member's `Cargo.toml`
//!
//! One side removes `log` from `[workspace.dependencies]`, the other adds
//! `log.workspace = true` to a member. Cargo then cannot load the workspace, and
//! every command fails.
//!
//! The rule, per `Cargo.toml` of the merge that has a package: a dependency table,
//! also under `target`, inherits a key on the adding side and in the merge, but
//! not in base. The workspace root is the nearest `Cargo.toml` with a
//! `[workspace]`, at or above the package. Its `[workspace.dependencies]` had
//! the key in base and on the adding side, and it is gone on the other side and
//! in the merge. The finding is a [`FindingKind::BrokenReference`] in the member,
//! blaming the side that removed the key, with the line of the use.
//!
//! Nothing is reported when it is not certain that the package is a member of that
//! root, on the adding side and in the merge: `members` does not match its
//! directory, `exclude` may, a manifest on the way up has a `package.workspace`,
//! or one of them cannot be read. Nor when the removing side inherits the key in
//! the same package: that was broken before the merge.
//!
//! Limits: not found are a member that only a path dependency makes one, or that
//! names its root with `package.workspace`; a `members` entry with `..`, `[`,
//! `{`, `\` or an absolute path; a key that only changed between `-` and `_`; the
//! old tables `dev_dependencies` and `build_dependencies`; and the other
//! things a package can inherit (`version.workspace`, `lints.workspace`).
//!
//! # Cost
//!
//! Only the `Cargo.toml` files of the merge are read up front, each version once.
//! Rust files are looked at only once one lost a dependency, their trees only when
//! they contain the crate's name as text, and the repository, in one read, only
//! for a finding.

use super::paths_rust::{children, name as name_in, segments, text};
use super::{FileAnalysis, FileVersions, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED};
use crate::policy::Glob;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tree_sitter::Node;

// ---------------------------------------------------------------- Manifest

/// One dependency as one table lists it.
#[derive(Debug, Default)]
struct Dep {
    /// The key as written.
    key: String,
    /// The value of `package = `.
    package: Option<String>,
    /// In `[dependencies]`, not in the dev or build table nor under `target`.
    plain: bool,
    /// In `[dev-dependencies]`, not under `target`.
    dev: bool,
    optional: bool,
    /// The line of its `workspace = true`.
    inherits: Option<usize>,
}

impl Dep {
    /// Whether the key or the `package` is `name`, a crate name.
    fn is(&self, name: &str) -> bool {
        self.names().any(|n| crate_name(n) == name)
    }

    fn names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.key.as_str()).chain(self.package.as_deref())
    }
}

/// What one version of a `Cargo.toml` says.
#[derive(Debug, Default)]
struct Manifest {
    /// By table (without the key) and key.
    deps: BTreeMap<(Vec<String>, String), Dep>,
    /// The package's own name and its library's.
    own: Vec<String>,
    /// The edition, or `workspace` when it is inherited.
    edition: Option<String>,
    /// The line of the statement being read, from 1.
    line: usize,
    /// It has a `[workspace]`, so it is a workspace root.
    workspace: bool,
    /// The keys of `[workspace.dependencies]`, as written.
    shared: BTreeSet<String>,
    /// The values of the workspace's `members` and `exclude`, as written.
    members: String,
    exclude: String,
    /// It has a `package.workspace`: its root may be anywhere.
    elsewhere: bool,
    /// Some test, benchmark or example may not be built: the package turns off
    /// finding them, or one has `required-features`.
    manual_targets: bool,
}

impl Manifest {
    /// `None` for a text that cannot be read with certainty.
    fn parse(text: &str) -> Option<Self> {
        let mut out = Manifest::default();
        // The table the line is in; `None` in an array of tables.
        let mut table: Option<Vec<String>> = Some(Vec::new());
        // The line is in a `[[test]]`, `[[bench]]` or `[[example]]`.
        let mut in_built = false;
        for (line, statement) in statements(text)? {
            out.line = line;
            let statement = statement.trim();
            if let Some(header) = statement.strip_prefix("[[") {
                let path = key_path(header.strip_suffix("]]")?);
                // `[[workspace.metadata.x]]` makes a `[workspace]` too.
                let first = path.as_deref().and_then(|p| p.first());
                let first = first.map_or("", String::as_str);
                out.workspace |= first == "workspace";
                in_built = matches!(first, "test" | "bench" | "example");
                table = None;
            } else if let Some(header) = statement.strip_prefix('[') {
                let path = key_path(header.strip_suffix(']')?)?;
                out.item(&path, "")?;
                table = Some(path);
            } else {
                let (key, value) = split_top(statement, '=')?;
                let key = key_path(key)?;
                if let Some(table) = &table {
                    out.value([table.as_slice(), &key].concat(), value.trim(), 0)?;
                } else if in_built {
                    out.manual_targets |= key.first().is_some_and(|k| k == "required-features");
                }
            }
        }
        Some(out)
    }

    /// Reads `path = value`, inline tables entry by entry.
    fn value(&mut self, path: Vec<String>, value: &str, depth: usize) -> Option<()> {
        // Nothing read here is deeper; stops at pathological nesting.
        const MAX_DEPTH: usize = 8;
        if value.is_empty() || depth > MAX_DEPTH {
            return None;
        }
        self.item(&path, value)?;
        let Some(inner) = value.strip_prefix('{') else {
            return Some(());
        };
        let mut rest = inner.strip_suffix('}')?;
        while !rest.trim().is_empty() {
            let (entry, after) = split_top(rest, ',').unwrap_or((rest, ""));
            let (key, value) = split_top(entry, '=')?;
            let path = [path.as_slice(), &key_path(key)?].concat();
            self.value(path, value.trim(), depth + 1)?;
            rest = after;
        }
        Some(())
    }

    /// Keeps what the check needs of one key, or of one table header (an
    /// empty `value`).
    fn item(&mut self, path: &[String], value: &str) -> Option<()> {
        let keys: Vec<&str> = path.iter().map(String::as_str).collect();
        let (in_target, keys) = match keys.as_slice() {
            ["target", _, rest @ ..] => (true, rest),
            keys => (false, keys),
        };
        match keys {
            ["dependencies" | "dev-dependencies" | "dev_dependencies" | "build-dependencies"
            | "build_dependencies", key, field @ ..] => {
                let table = path[..path.len() - 1 - field.len()].to_vec();
                let dep = self.deps.entry((table, key.to_string())).or_default();
                dep.key = key.to_string();
                dep.plain = !in_target && keys[0] == "dependencies";
                dep.dev = !in_target && keys[0] == "dev-dependencies";
                match field {
                    ["package"] => dep.package = Some(string(value)?),
                    ["optional"] => dep.optional = value != "false",
                    ["workspace"] if value == "true" => dep.inherits = Some(self.line),
                    _ => {}
                }
            }
            ["package" | "lib", "name"] if !in_target => self.own.push(string(value)?),
            ["package", "edition"] if !in_target && value.starts_with(['"', '\'']) => {
                self.edition = Some(string(value)?);
            }
            ["package", "edition", "workspace"] if !in_target && value == "true" => {
                self.edition = Some("workspace".to_string());
            }
            ["package", "workspace", ..] if !in_target => self.elsewhere = true,
            ["package", "autotests" | "autobenches" | "autoexamples"] if !in_target => {
                self.manual_targets |= value == "false";
            }
            ["workspace", rest @ ..] if !in_target => {
                self.workspace = true;
                match rest {
                    ["dependencies", key, ..] => {
                        self.shared.insert(key.to_string());
                    }
                    ["members"] => self.members = value.to_string(),
                    ["exclude"] => self.exclude = value.to_string(),
                    _ => {}
                }
            }
            _ => {}
        }
        Some(())
    }

    /// The key as written of the plain dependency `name`.
    fn plain(&self, name: &str) -> Option<&str> {
        let mut deps = self.deps.values();
        deps.find(|d| d.plain && !d.optional && crate_name(&d.key) == name)
            .map(|d| d.key.as_str())
    }

    /// The key as written of the dependency `name` when its only entry is a
    /// plain one in `[dev-dependencies]`.
    fn dev_only(&self, name: &str) -> Option<&str> {
        let mut deps = self.deps.values().filter(|d| d.is(name));
        let dep = deps.next().filter(|_| deps.next().is_none())?;
        (dep.dev && !dep.optional && crate_name(&dep.key) == name).then_some(dep.key.as_str())
    }

    fn lists(&self, name: &str) -> bool {
        self.deps.values().any(|d| d.is(name))
    }

    /// Whether a dependency table inherits `name`, a crate name.
    fn inherits(&self, name: &str) -> bool {
        let mut deps = self.deps.values();
        deps.any(|d| d.inherits.is_some() && crate_name(&d.key) == name)
    }

    /// Whether `[workspace.dependencies]` has `name`, a crate name.
    fn shares(&self, name: &str) -> bool {
        self.shared.iter().any(|k| crate_name(k) == name)
    }

    /// Whether the package in `dir`, relative to this workspace root, is
    /// certainly a member.
    fn has_member(&self, dir: &str) -> bool {
        if dir.is_empty() {
            return true; // The root's own package.
        }
        let (Some(members), Some(exclude)) = (strings(&self.members), strings(&self.exclude))
        else {
            return false;
        };
        let glob = |entry: &String| {
            let odd =
                entry.starts_with('/') || entry.contains("..") || entry.contains(['[', '{', '\\']);
            let entry = entry.trim_end_matches('/');
            (!odd).then(|| Glob::path(entry).ok()).flatten()
        };
        // An entry that cannot be matched may exclude the package.
        let excluded = |entry: &String| {
            glob(entry).map_or(true, |g| {
                let mut up = std::iter::successors(Some(dir), |d| Some(d.rsplit_once('/')?.0));
                up.any(|d| g.matches(d))
            })
        };
        members.iter().filter_map(glob).any(|g| g.matches(dir)) && !exclude.iter().any(excluded)
    }
}

/// The statements of a TOML text without comments, each on one line, with the
/// number of the line it starts on. `None` for conflict markers, a multi-line
/// string, or a string or bracket that does not end.
fn statements(text: &str) -> Option<Vec<(usize, String)>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let marker = |line: &str| {
        ["<<<<<<<", "|||||||", "=======", ">>>>>>>"]
            .iter()
            .any(|m| line.starts_with(m))
    };
    if text.contains("\"\"\"") || text.contains("'''") || text.lines().any(marker) {
        return None;
    }
    let mut out = Vec::new();
    let mut now = String::new();
    let mut quote: Option<char> = None;
    let mut open = Vec::new();
    let (mut line, mut start) = (1, 1);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(_), '\n') => return None,
            (Some('"'), '\\') => {
                now.push(c);
                now.push(chars.next().filter(|c| *c != '\n')?);
                continue;
            }
            (Some(q), _) => {
                if c == q {
                    quote = None;
                }
            }
            (None, '#' | '\n') => {
                // The newline that ends a comment also ends the statement.
                if c == '#' && !chars.by_ref().any(|c| c == '\n') {
                    break;
                }
                end_line(&mut now, &open, start, &mut out);
                line += 1;
                if open.is_empty() {
                    start = line;
                }
                continue;
            }
            (None, '"' | '\'') => quote = Some(c),
            (None, '[') => open.push(']'),
            (None, '{') => open.push('}'),
            (None, ']' | '}') if open.pop() != Some(c) => return None,
            (None, _) => {}
        }
        now.push(c);
    }
    if quote.is_some() || !open.is_empty() {
        return None;
    }
    end_line(&mut now, &open, start, &mut out);
    Some(out)
}

/// Ends the statement `now`, from line `start`, at a newline, unless a bracket
/// is open.
fn end_line(now: &mut String, open: &[char], start: usize, out: &mut Vec<(usize, String)>) {
    if !open.is_empty() {
        now.push(' ');
    } else if now.trim().is_empty() {
        now.clear();
    } else {
        out.push((start, std::mem::take(now)));
    }
}

/// `text` around its first `sep` outside strings and brackets.
fn split_top(text: &str, sep: char) -> Option<(&str, &str)> {
    let mut quote: Option<char> = None;
    let mut depth = 0usize;
    let mut chars = text.char_indices();
    while let Some((i, c)) = chars.next() {
        match (quote, c) {
            (Some('"'), '\\') => {
                chars.next();
            }
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, _) if c == sep && depth == 0 => {
                return Some((text.get(..i)?, text.get(i + c.len_utf8()..)?));
            }
            (None, '"' | '\'') => quote = Some(c),
            (None, '[' | '{') => depth += 1,
            (None, ']' | '}') => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    None
}

/// The parts of a dotted key, unquoted.
fn key_path(text: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut rest = text.trim();
    loop {
        let (part, after) = match rest.chars().next()? {
            q @ ('"' | '\'') => {
                let (part, after) = rest.get(1..)?.split_once(q)?;
                (Some(part).filter(|p| !p.contains('\\'))?, after)
            }
            _ => {
                let bare = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
                let end = rest.find(|c| !bare(c)).unwrap_or(rest.len());
                rest.split_at_checked(end)
                    .filter(|(part, _)| !part.is_empty())?
            }
        };
        out.push(part.to_string());
        let after = after.trim_start();
        if after.is_empty() {
            return Some(out);
        }
        rest = after.strip_prefix('.')?.trim_start();
    }
}

/// The content of a string value without escapes.
fn string(value: &str) -> Option<String> {
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inner = value.strip_prefix(quote)?.strip_suffix(quote)?;
    (!inner.contains([quote, '\\'])).then(|| inner.to_string())
}

/// The entries of an array of strings, none for an empty `value`.
fn strings(value: &str) -> Option<Vec<String>> {
    if value.is_empty() {
        return Some(Vec::new());
    }
    let mut rest = value.strip_prefix('[')?.strip_suffix(']')?;
    let mut out = Vec::new();
    while !rest.trim().is_empty() {
        let (entry, after) = split_top(rest, ',').unwrap_or((rest, ""));
        out.push(string(entry.trim())?);
        rest = after;
    }
    Some(out)
}

/// The name Rust code uses for the dependency `key`.
fn crate_name(key: &str) -> String {
    key.replace('-', "_")
}

/// A name without its separators, to compare similar ones.
fn squashed(name: &str) -> String {
    name.replace(['-', '_'], "")
}

/// A crate that one side removed from a `Cargo.toml`.
struct Removed<'k> {
    /// Its name in Rust code.
    name: String,
    /// Its key as written.
    key: &'k str,
    /// It was only a dev-dependency.
    dev: bool,
}

/// The crates `y` may newly use that `x` removed.
fn removed(mods: &[Manifest; 4], y: usize, x: usize) -> Vec<Removed<'_>> {
    let merged = &mods[MERGED];
    let similar_is_new = |name: &str| {
        merged
            .deps
            .values()
            .filter(|d| !mods[BASE].lists(&crate_name(&d.key)))
            .any(|d| d.names().any(|n| squashed(n).contains(&squashed(name))))
    };
    let names: BTreeSet<String> = mods[BASE]
        .deps
        .values()
        .map(|d| crate_name(&d.key))
        .collect();
    names
        .into_iter()
        .filter_map(|name| {
            let (key, dev) = match mods[BASE].plain(&name) {
                Some(key) => (key, false),
                None => (mods[BASE].dev_only(&name)?, true),
            };
            let kept = match dev {
                true => mods[y].dev_only(&name).is_some() && !merged.manual_targets,
                false => mods[y].plain(&name).is_some(),
            };
            let gone = kept
                && !mods[x].lists(&name)
                && !merged.lists(&name)
                && !mods.iter().flat_map(|m| &m.own).any(|o| crate_name(o) == name)
                // Always there, whatever the manifest says.
                && !matches!(name.as_str(), "" | "std" | "core" | "alloc" | "proc_macro" | "test")
                && !similar_is_new(&name);
            gone.then_some(Removed { name, key, dev })
        })
        .collect()
}

// ---------------------------------------------------------------- Paths

/// The directory of a file named exactly `Cargo.toml`, `""` at the root.
fn manifest_dir(path: &str) -> Option<&str> {
    match path.rsplit_once('/') {
        Some((dir, "Cargo.toml")) => Some(dir),
        None if path == "Cargo.toml" => Some(""),
        _ => None,
    }
}

/// The directory `path` is in, and every one above it, ending with `""`.
fn dirs_above(path: &str) -> impl Iterator<Item = &str> {
    let up = |p: &str| p.rsplit_once('/').map_or(0, |(dir, _)| dir.len());
    let first = path.get(..up(path));
    std::iter::successors(first, move |d| {
        (!d.is_empty()).then(|| d.get(..up(d))).flatten()
    })
}

fn join(dir: &str, name: &str) -> String {
    match dir {
        "" => name.to_string(),
        _ => format!("{dir}/{name}"),
    }
}

/// `path` relative to `dir`.
fn relative<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    match dir {
        "" => Some(path),
        _ => path.strip_prefix(dir)?.strip_prefix('/'),
    }
}

/// Whether Cargo builds the file at `rel`, relative to its `Cargo.toml`, with
/// the package's dependencies.
fn is_source(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    match parts.as_slice() {
        [.., "build.rs"] => false,
        ["src", _, ..] => true,
        ["tests" | "examples" | "benches", _]
        | ["tests" | "examples" | "benches", _, "main.rs"] => true,
        _ => false,
    }
}

// ---------------------------------------------------------------- Uses

/// The standard macros whose arguments are plain values.
const VALUE_MACROS: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_ne",
    "dbg",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "eprint",
    "eprintln",
    "format",
    "format_args",
    "panic",
    "print",
    "println",
    "todo",
    "unimplemented",
    "unreachable",
    "vec",
    "write",
    "writeln",
];

/// Tokens in a macro's arguments that may start an item, which may bind the
/// crate's name there.
const ITEM_TOKENS: &[&str] = &[
    "use",
    "mod",
    "extern",
    "struct",
    "enum",
    "union",
    "type",
    "trait",
    "fn",
    "impl",
    "macro_rules",
    "macro",
];

/// What one version of a Rust file says about one crate name.
#[derive(Debug, Default)]
struct Scan {
    /// How many paths start at the crate.
    uses: usize,
    /// The first of them, as far as it is written in one piece.
    first: String,
    /// How many paths in a `#[derive(..)]` start at the crate, not in `uses`.
    derives: usize,
    /// The first of them.
    first_derive: String,
    /// How many paths in the arguments of one of [`VALUE_MACROS`] start at the
    /// crate, not in `uses`.
    args: usize,
    /// The first of them.
    first_arg: String,
    /// A `use` binds the name of one of [`VALUE_MACROS`] to another macro.
    macro_import: bool,
    /// A macro's arguments have a path that may start at the crate.
    in_macro: bool,
    /// Something else is bound to the name.
    bound: bool,
    /// A glob import may bind it.
    glob: bool,
}

/// Scans version `v` of `f` for `name`; `None` when it can't be read. A
/// version without the name as text needs no tree.
fn scan(f: &FileAnalysis, v: usize, name: &str) -> Option<Scan> {
    let mut out = Scan::default();
    let src = f.src[v];
    if !src.contains(name) {
        return Some(out);
    }
    if !f.tree_ok(v) {
        return None;
    }
    let tree = f.tree(v)?;
    // The last macro's arguments looked at, and whether they have an item: they
    // are searched once, however many paths they have.
    let mut items: Option<(usize, bool)> = None;
    super::walk(&tree, |node| match node.kind() {
        "identifier" if text(node, src).is_some_and(|t| plain(t) == name) => {
            if node.parent().is_some_and(|p| p.kind() == "token_tree") {
                let near = |n: Option<Node>| n.and_then(|n| text(n, src)).unwrap_or_default();
                out.in_macro |= near(beside(node, Node::next_sibling)) == "::";
                let before = near(beside(node, Node::prev_sibling));
                out.bound |= matches!(before, "mod" | "crate" | "as");
                if let Some(path) = derive_path(node, src) {
                    out.derives += 1;
                    if out.derives == 1 {
                        let whole = !path.contains(char::is_whitespace);
                        out.first_derive = if whole { path } else { name }.to_string();
                    }
                } else if let Some((path, args)) = arg_path(node, src) {
                    let has_item = match items {
                        Some((id, known)) if id == args.id() => known,
                        _ => has_item_token(args, src),
                    };
                    items = Some((args.id(), has_item));
                    if !has_item {
                        out.args += 1;
                        if out.args == 1 {
                            let whole = !path.contains(|c: char| c.is_whitespace() || c == '/');
                            out.first_arg = if whole { path } else { name }.to_string();
                        }
                    }
                }
            } else if let Some(root) = path_root(node) {
                out.uses += 1;
                if out.uses == 1 {
                    out.first = written_path(root, src).unwrap_or(name).to_string();
                }
            }
        }
        "mod_item" | "struct_item" | "enum_item" | "union_item" | "type_item" | "trait_item"
        | "type_parameter" => out.bound |= name_in(node, "name", src) == Some(name),
        "extern_crate_declaration" => {
            let named = |field| name_in(node, field, src) == Some(name);
            out.bound |= named("name") || named("alias");
        }
        "use_declaration" => scan_use(node, src, name, &mut out),
        _ => {}
    });
    if out.macro_import {
        out.args = 0;
    }
    Some(out)
}

/// `name` without a raw identifier's `r#`.
fn plain(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

/// The node of the path's first segment, when the identifier `node` is that:
/// `node` itself, or `::node`.
fn path_root(node: Node) -> Option<Node> {
    let parent = node.parent()?;
    let starts = match parent.kind() {
        "scoped_identifier" if is_field(parent, "name", node) => {
            // `::anyhow`, not `foo::anyhow`.
            let rooted = parent.child_by_field_name("path").is_none();
            return (rooted && !in_scoped_list(parent)).then_some(parent);
        }
        "scoped_identifier" | "scoped_type_identifier" | "scoped_use_list" | "use_as_clause" => {
            is_field(parent, "path", node)
        }
        "use_wildcard" | "use_declaration" | "use_list" => true,
        _ => false,
    };
    (starts && !in_scoped_list(node)).then_some(node)
}

/// Whether `node` is in the braces of `use foo::{..}`.
fn in_scoped_list(node: Node) -> bool {
    let mut at = node.parent();
    while let Some(n) = at {
        let parent = n.parent();
        match n.kind() {
            "use_list" => {
                let prefixed = |p: Node| {
                    p.kind() == "scoped_use_list" && p.child_by_field_name("path").is_some()
                };
                if parent.is_some_and(prefixed) {
                    return true;
                }
            }
            "scoped_identifier" | "scoped_use_list" | "use_as_clause" | "use_wildcard" => {}
            _ => return false,
        }
        at = parent;
    }
    false
}

/// The whole path that starts at `root`; `None` if it is not one plain word.
fn written_path<'a>(root: Node, src: &'a str) -> Option<&'a str> {
    let mut path = root;
    while let Some(parent) = path.parent().filter(|p| {
        matches!(p.kind(), "scoped_identifier" | "scoped_type_identifier")
            && is_field(*p, "path", path)
    }) {
        path = parent;
    }
    text(path, src).filter(|t| !t.contains(|c: char| c.is_whitespace() || c == '<'))
}

/// The path in a `#[derive(..)]` that starts at the identifier `node`, a crate's
/// name; `None` if it is anything else, or behind a `cfg`.
fn derive_path<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let attribute = node.parent()?.parent()?;
    if attribute.kind() != "attribute" || attribute_path(attribute, src) != Some("derive") {
        return None;
    }
    let item = attribute
        .parent()
        .filter(|n| n.kind() == "attribute_item")?;
    let is = |n: Option<Node>, any: &[&str]| {
        n.and_then(|n| text(n, src))
            .is_some_and(|t| any.contains(&t))
    };
    // `anyhow` or `::anyhow`, not `foo::anyhow`.
    let mut start = node;
    if is(node.prev_sibling(), &["::"]) {
        start = node.prev_sibling()?;
    }
    if !is(start.prev_sibling(), &["(", ","]) || !is(node.next_sibling(), &["::"]) {
        return None;
    }
    let mut end = node;
    while is(end.next_sibling(), &["::"]) {
        let next = end.next_sibling()?.next_sibling()?;
        end = Some(next).filter(|n| n.kind() == "identifier")?;
    }
    if !is(end.next_sibling(), &[",", ")"]) || behind_cfg(item, src) {
        return None;
    }
    src.get(start.start_byte()..end.end_byte())
}

/// The next token on one side of `n`, comments skipped.
fn beside<'t>(n: Node<'t>, step: fn(&Node<'t>) -> Option<Node<'t>>) -> Option<Node<'t>> {
    let mut next = step(&n);
    while let Some(t) = next.filter(Node::is_extra) {
        next = step(&t);
    }
    next
}

/// The path that starts at the identifier `node`, a crate's name, in the
/// arguments of one of [`VALUE_MACROS`], and the whole of these arguments;
/// `None` if it is anything else.
fn arg_path<'a, 't>(node: Node<'t>, src: &'a str) -> Option<(&'a str, Node<'t>)> {
    let is = |n: Option<Node>, any: &[&str]| {
        n.and_then(|n| text(n, src))
            .is_some_and(|t| any.contains(&t))
    };
    // The name after `n` and a `::`.
    let segment = |n: Node<'t>| {
        let colons = beside(n, Node::next_sibling).filter(|c| is(Some(*c), &["::"]))?;
        beside(colons, Node::next_sibling).filter(|n| n.kind() == "identifier")
    };
    let mut end = segment(node)?;
    let mut start = node;
    let before = beside(node, Node::prev_sibling);
    if is(before, &["::"]) {
        // `::anyhow`, not `foo::anyhow` or `<T>::anyhow`.
        start = before?;
        if !is(beside(start, Node::prev_sibling), &["(", "[", ",", "&"]) {
            return None;
        }
    } else if is(before, &[".", "mod", "crate", "as"]) {
        return None;
    }
    let args = value_args(node, src)?;
    while let Some(next) = segment(end) {
        end = next;
    }
    Some((src.get(start.start_byte()..end.end_byte())?, args))
}

/// The arguments of the macro around the token `node`, when it is one of
/// [`VALUE_MACROS`] and no group in between is an attribute or the arguments
/// of another macro.
fn value_args<'t>(node: Node<'t>, src: &str) -> Option<Node<'t>> {
    let mut group = node.parent()?;
    loop {
        let parent = group.parent()?;
        if parent.kind() == "macro_invocation" {
            let mut path = segments(text(parent.child_by_field_name("macro")?, src)?);
            path.retain(|s| !s.is_empty());
            let known = match path.as_slice() {
                [m] | ["std" | "core" | "alloc", m] => VALUE_MACROS.contains(m),
                _ => false,
            };
            return known.then_some(group);
        }
        if parent.kind() != "token_tree" || !is_value_group(group, src) {
            return None;
        }
        group = parent;
    }
}

/// Whether the token group, inside a macro's arguments, is neither an attribute
/// nor the arguments of a macro other than [`VALUE_MACROS`].
fn is_value_group(group: Node, src: &str) -> bool {
    let before = |n: Node<'_>| beside(n, Node::prev_sibling).and_then(|t| text(t, src));
    let Some(token) = beside(group, Node::prev_sibling) else {
        return true;
    };
    match text(token, src) {
        Some("#") => false,
        Some("!") => match beside(token, Node::prev_sibling) {
            Some(m) if m.kind() == "identifier" => {
                text(m, src).is_some_and(|m| VALUE_MACROS.contains(&m)) && before(m) != Some("::")
            }
            // `!(a && b)`, or an inner attribute's `#!`.
            m => m.and_then(|m| text(m, src)) != Some("#"),
        },
        _ => true,
    }
}

/// Whether one of [`ITEM_TOKENS`] is anywhere in the token group `args`.
fn has_item_token(args: Node, src: &str) -> bool {
    let mut todo = vec![args];
    while let Some(group) = todo.pop() {
        for n in children(group) {
            if n.kind() == "token_tree" {
                todo.push(n);
            } else if text(n, src).is_some_and(|t| ITEM_TOKENS.contains(&t)) {
                return true;
            }
        }
    }
    false
}

/// Whether the text has a `macro_rules!` with the name of one of
/// [`VALUE_MACROS`].
fn defines_value_macro(src: &str) -> bool {
    src.split("macro_rules").skip(1).any(|rest| {
        let Some(rest) = rest.trim_start().strip_prefix('!') else {
            return false;
        };
        let word = plain(rest.trim_start())
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .next();
        word.is_some_and(|w| VALUE_MACROS.contains(&w))
    })
}

/// The path of an `attribute`: `derive` in `#[derive(..)]`.
fn attribute_path<'a>(attribute: Node, src: &'a str) -> Option<&'a str> {
    text(attribute.named_child(0)?, src)
}

/// Whether a `cfg`, `cfg(test)` too, guards what the attribute `item` is on or
/// something around it.
fn behind_cfg(item: Node, src: &str) -> bool {
    src.contains("#![cfg(")
        || cfg_near(item, Node::next_sibling, src)
        || std::iter::successors(Some(item), Node::parent)
            .any(|n| cfg_near(n, Node::prev_sibling, src))
}

/// Whether one of the attributes next to `node`, over comments, is a `cfg`.
fn cfg_near<'t>(node: Node<'t>, step: fn(&Node<'t>) -> Option<Node<'t>>, src: &str) -> bool {
    std::iter::successors(step(&node), step)
        .take_while(|n| n.is_extra() || n.kind() == "attribute_item")
        .filter(|n| n.kind() == "attribute_item")
        .any(|n| n.named_child(0).and_then(|a| attribute_path(a, src)) == Some("cfg"))
}

/// Notes in `out` whether the `use` binds `name` to something other than the
/// crate or its macro (`use anyhow::anyhow`), or may do so with a glob; and
/// whether it binds the name of one of [`VALUE_MACROS`].
fn scan_use(decl: Node, src: &str, name: &str, out: &mut Scan) {
    let mut todo: Vec<(Node, Vec<&str>)> = decl
        .child_by_field_name("argument")
        .map(|arg| (arg, Vec::new()))
        .into_iter()
        .collect();
    while let Some((node, prefix)) = todo.pop() {
        let joined = |n: Option<Node>| {
            let mut path = prefix.clone();
            let written = n.and_then(|n| text(n, src)).unwrap_or_default();
            path.extend(segments(written).into_iter().filter(|s| !s.is_empty()));
            path
        };
        match node.kind() {
            "use_list" => {
                let items = children(node).into_iter().filter(|n| n.is_named());
                todo.extend(items.map(|n| (n, prefix.clone())));
            }
            "scoped_use_list" => {
                let path = joined(node.child_by_field_name("path"));
                todo.extend(node.child_by_field_name("list").map(|l| (l, path)));
            }
            "use_wildcard" => {
                let path = joined(node.named_child(0));
                let known = match path.as_slice() {
                    // The module around it is in this file too.
                    ["super"] => in_inline_mod(decl),
                    [root, ..] => matches!(*root, "std" | "core" | "alloc") || *root == name,
                    [] => false,
                };
                out.glob |= !known;
            }
            "use_as_clause" => {
                let alias = name_in(node, "alias", src);
                out.bound |= alias == Some(name);
                let path = joined(node.child_by_field_name("path"));
                out.macro_import |= other_macro(alias, path.first());
            }
            _ => {
                let mut path = joined(Some(node));
                if path.last() == Some(&"self") {
                    path.pop(); // `use a::{self}` binds `a`.
                }
                out.bound |= path.last() == Some(&name) && path.first() != Some(&name);
                out.macro_import |= other_macro(path.last().copied(), path.first());
            }
        }
    }
}

/// Whether a `use` that binds `bound`, by a path from `root`, gives the name of
/// one of [`VALUE_MACROS`] to something not from the standard library.
fn other_macro(bound: Option<&str>, root: Option<&&str>) -> bool {
    bound.is_some_and(|b| VALUE_MACROS.contains(&b))
        && !matches!(root, Some(&("std" | "core" | "alloc")))
}

fn in_inline_mod(node: Node) -> bool {
    std::iter::successors(node.parent(), Node::parent).any(|n| n.kind() == "mod_item")
}

/// Whether the text has a `cfg(..)` other than `cfg(test)`: what it guards
/// may not be built.
fn has_cfg(src: &str) -> bool {
    src.split("cfg(")
        .skip(1)
        .any(|rest| !rest.starts_with("test)"))
}

// ---------------------------------------------------------------- Check

/// A Rust file of a package: its path, that path from the `Cargo.toml`, its
/// versions, and its analysis unless it could not be read.
struct Member<'m, 'a> {
    path: &'a str,
    rel: &'a str,
    src: [&'a str; 4],
    file: Option<&'m FileAnalysis<'a>>,
}

impl Member<'_, '_> {
    fn scan(&self, v: usize, name: &str) -> Option<Scan> {
        match self.file {
            Some(f) => scan(f, v, name),
            None => (!self.src[v].contains(name)).then(Scan::default),
        }
    }
}

/// A `Cargo.toml` of the merge.
struct Parsed<'v, 'a> {
    file: &'v FileVersions<'a>,
    dir: &'a str,
    /// Its versions; `None` unless each can be read, or is no file.
    mods: Option<[Manifest; 4]>,
}

/// A finding that the unchanged files of the repository may still rule out.
struct Candidate<'a> {
    /// The directory of the `Cargo.toml` that lost the dependency.
    dir: &'a str,
    /// The crate's name in Rust code.
    name: String,
    /// The file with the use.
    path: &'a str,
    /// The use is a `workspace = true` in a `Cargo.toml`, not Rust code.
    inherited: bool,
    /// The use is in the arguments of one of [`VALUE_MACROS`].
    in_args: bool,
    finding: Finding,
}

impl Candidate<'_> {
    /// The unchanged files, if they exist, that could rule the finding out:
    /// a `Cargo.toml` between the file and this one, and for Rust code the
    /// crate roots.
    fn wanted(&self, in_merge: &BTreeSet<&str>) -> Vec<String> {
        let roots = ["src/lib.rs", "src/main.rs"]
            .into_iter()
            .filter(|_| !self.inherited)
            .map(|r| join(self.dir, r));
        let nested = dirs_above(self.path)
            .take_while(|d| *d != self.dir)
            .map(|d| join(d, "Cargo.toml"));
        nested
            .chain(roots)
            .filter(|p| !in_merge.contains(p.as_str()))
            .collect()
    }

    /// Whether the unchanged file `path`, one of the wanted, rules it out.
    fn ruled_out_by(&self, path: &str, text: &str) -> bool {
        if self.inherited {
            // A plain package on the way up to the root is normal.
            Manifest::parse(text).map_or(true, |m| m.workspace || m.elsewhere)
        } else {
            manifest_dir(path).is_some()
                || text.contains(&self.name)
                || (self.in_args && defines_value_macro(text))
        }
    }
}

pub(super) fn run<'a>(
    versions: &[FileVersions<'a>],
    files: &[FileAnalysis<'a>],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let mut found = Vec::new();
    let manifests: Vec<Parsed> = versions
        .iter()
        .filter_map(|file| {
            let dir = manifest_dir(file.path)?;
            let texts = [file.base, file.ours, file.theirs, file.merged];
            let mods = match texts.map(Manifest::parse) {
                [Some(base), Some(ours), Some(theirs), Some(merged)] => {
                    Some([base, ours, theirs, merged])
                }
                _ => None,
            };
            Some(Parsed { file, dir, mods })
        })
        .collect();
    for Parsed { file: f, dir, mods } in &manifests {
        let texts = [f.base, f.ours, f.theirs, f.merged];
        if texts.iter().any(|t| t.is_empty()) || (f.ours == f.base && f.theirs == f.base) {
            continue;
        }
        let Some(mods) = mods else {
            continue;
        };
        let edition = mods[MERGED].edition.as_deref();
        let old = edition.map_or(true, |e| e == "2015");
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let removed = removed(mods, side.version(), side.other().version());
            if !removed.is_empty() {
                let members = members(dir, versions, files);
                for gone in &removed {
                    new_uses(dir, &members, gone, side, old, &mut found);
                }
            }
        }
    }
    inherited(&manifests, &mut found);
    if let Some(repo) = repo.filter(|_| !found.is_empty()) {
        rule_out(&mut found, versions, repo);
    }
    out.extend(found.into_iter().map(|c| c.finding));
}

/// The dependencies a package newly inherits from its workspace root while the
/// other side removed them there.
fn inherited<'a>(manifests: &[Parsed<'_, 'a>], out: &mut Vec<Candidate<'a>>) {
    let lost = |m: &[Manifest; 4]| !m[BASE].shared.is_subset(&m[MERGED].shared);
    if !manifests.iter().filter_map(|m| m.mods.as_ref()).any(lost) {
        return;
    }
    // The manifests that exist in the merge.
    let by_dir: HashMap<&str, &Parsed> = manifests
        .iter()
        .filter(|m| !m.file.merged.is_empty())
        .map(|m| (m.dir, m))
        .collect();
    for member in manifests.iter().filter(|m| !m.file.merged.is_empty()) {
        let Some(mods) = &member.mods else {
            continue;
        };
        if mods[MERGED].own.is_empty() {
            continue;
        }
        let Some((root, shared)) = workspace_root(member.file.path, &by_dir) else {
            continue;
        };
        let dir = match member.dir == root.dir {
            true => Some(""),
            false => relative(member.dir, root.dir),
        };
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let (y, x) = (side.version(), side.other().version());
            // By key, the first line in the merge.
            let mut new: BTreeMap<&str, usize> = BTreeMap::new();
            for (at, dep) in &mods[MERGED].deps {
                let inherits = |v: usize| mods[v].deps.get(at).and_then(|d| d.inherits);
                let old_table = at.0.last().is_some_and(|t| t.contains('_'));
                let Some(line) = dep.inherits.filter(|_| !old_table) else {
                    continue;
                };
                let name = crate_name(&dep.key);
                // Cargo wants the exact key; a similar one is only a doubt.
                let broken = inherits(y).is_some()
                    && inherits(BASE).is_none()
                    && [BASE, y]
                        .iter()
                        .all(|&v| shared[v].shared.contains(&dep.key))
                    && ![x, MERGED].iter().any(|&v| shared[v].shares(&name))
                    && !mods[x].inherits(&name);
                if broken {
                    let first = new.entry(&dep.key).or_insert(line);
                    *first = line.min(*first);
                }
            }
            let is_member = |dir: &str| [y, MERGED].iter().all(|&v| shared[v].has_member(dir));
            if new.is_empty() || !dir.is_some_and(is_member) {
                continue;
            }
            let (remover, adder) = (side.other().name(), side.name());
            let (path, root_path) = (member.file.path, root.file.path);
            out.extend(new.into_iter().map(|(key, line)| Candidate {
                dir: root.dir,
                name: crate_name(key),
                path,
                inherited: true,
                in_args: false,
                finding: Finding {
                    path: Some(path.to_string()),
                    kind: FindingKind::BrokenReference,
                    symbol: key.to_string(),
                    side: Some(side.other()),
                    message: format!(
                        "{remover} removed `{key}` from [workspace.dependencies] in {root_path}, \
                         but {adder} added `{key}.workspace = true` ({path} line {line})."
                    ),
                },
            }));
        }
    }
}

/// The nearest workspace root at or above the `Cargo.toml` at `path`, and its
/// versions. `None` if one on the way cannot be read or names another root.
fn workspace_root<'m, 'v, 'a>(
    path: &str,
    by_dir: &HashMap<&str, &'m Parsed<'v, 'a>>,
) -> Option<(&'m Parsed<'v, 'a>, &'m [Manifest; 4])> {
    for manifest in dirs_above(path).filter_map(|d| by_dir.get(d).copied()) {
        let mods = manifest.mods.as_ref()?;
        if mods[MERGED].elsewhere {
            return None;
        }
        if mods[MERGED].workspace {
            return Some((manifest, mods));
        }
    }
    None
}

/// The Rust files of the merge whose nearest `Cargo.toml` is the one in `dir`.
fn members<'m, 'a>(
    dir: &str,
    versions: &[FileVersions<'a>],
    files: &'m [FileAnalysis<'a>],
) -> Vec<Member<'m, 'a>> {
    let dirs: BTreeSet<&str> = versions
        .iter()
        .filter_map(|f| manifest_dir(f.path))
        .collect();
    let analyses: HashMap<&str, &FileAnalysis> =
        files.iter().filter_map(|f| Some((f.path?, f))).collect();
    versions
        .iter()
        .filter(|f| f.path.ends_with(".rs"))
        .filter(|f| dirs_above(f.path).find(|d| dirs.contains(d)) == Some(dir))
        .filter_map(|f| {
            let rel = relative(f.path, dir)?;
            let data = |part: &str| matches!(part, "fixtures" | "testdata");
            (!rel.split('/').any(data)).then(|| Member {
                path: f.path,
                rel,
                src: [f.base, f.ours, f.theirs, f.merged],
                file: analyses.get(f.path).copied(),
            })
        })
        .collect()
}

/// The files where `side` added uses of the crate `gone`, which the other
/// side removed. In an `old` edition, or an unknown one, only a derive
/// is sure to mean the crate.
fn new_uses<'a>(
    dir: &'a str,
    members: &[Member<'_, 'a>],
    gone: &Removed,
    side: MergeSide,
    old: bool,
    out: &mut Vec<Candidate<'a>>,
) {
    let Removed { name, key, dev } = gone;
    let (name, dev) = (name.as_str(), *dev);
    let (y, x) = (side.version(), side.other().version());
    // The file, the use, and whether that is in a macro's arguments.
    let mut new: Vec<(&str, String, bool)> = members
        .iter()
        // A dev-dependency is not there for a normal build of `src/`.
        .filter(|m| !dev || !m.rel.starts_with("src/"))
        .filter(|m| is_source(m.rel) && [y, MERGED].iter().all(|&v| m.src[v].contains(name)))
        .filter(|m| !old || m.src[y].contains("derive"))
        .filter_map(|m| {
            let in_y = m.scan(y, name)?;
            if in_y.derives == 0 && (old || in_y.uses + in_y.args == 0) {
                return None;
            }
            let base = m.scan(BASE, name)?;
            let path_new = !old && in_y.uses > base.uses;
            let arg_new = !old && in_y.args > base.args;
            // `::anyhow` starts at the crate root in edition 2015.
            let rooted = old && in_y.first_derive.starts_with("::");
            let derive_new = in_y.derives > base.derives && !rooted;
            if !path_new && !arg_new && !derive_new {
                return None;
            }
            let merged = m.scan(MERGED, name)?;
            if merged.glob || has_cfg(m.src[MERGED]) {
                return None;
            }
            // Cargo builds examples without `cfg(test)`.
            if dev && m.rel.starts_with("examples/") && m.src[MERGED].contains("cfg(") {
                return None;
            }
            if path_new && merged.uses > 0 {
                Some((m.path, in_y.first, false))
            } else if arg_new && merged.args > 0 {
                Some((m.path, in_y.first_arg, true))
            } else {
                (derive_new && merged.derives > 0).then_some((m.path, in_y.first_derive, false))
            }
        })
        .collect();
    let own_macro = |m: &Member| defines_value_macro(m.src[MERGED]);
    if new.iter().any(|(.., in_args)| *in_args) && members.iter().any(own_macro) {
        new.retain(|(.., in_args)| !in_args);
    }
    let own_module = |m: &Member| {
        let module = m.rel.strip_suffix(".rs").unwrap_or(m.rel);
        let module = module.strip_suffix("/mod").unwrap_or(module);
        module.rsplit('/').next() == Some(name)
    };
    let unclear = |m: &Member| {
        own_module(m)
            || m.scan(x, name).map_or(true, |s| s.uses > 0 || s.in_macro)
            || m.scan(MERGED, name).map_or(true, |s| s.bound)
    };
    if new.is_empty() || members.iter().any(unclear) {
        return;
    }
    let (remover, adder) = (side.other().name(), side.name());
    let table = if dev { "[dev-dependencies] in " } else { "" };
    out.extend(new.into_iter().map(|(path, used, in_args)| Candidate {
        dir,
        name: name.to_string(),
        path,
        inherited: false,
        in_args,
        finding: Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: key.to_string(),
            side: Some(side.other()),
            message: format!(
                "{remover} removed `{key}` from {table}Cargo.toml, but {adder} added `{used}`."
            ),
        },
    }));
}

/// Drops the candidates that an unchanged file of the repository makes
/// uncertain. Asks the repository once.
fn rule_out(found: &mut Vec<Candidate>, versions: &[FileVersions], repo: &dyn RepoFiles) {
    let in_merge: BTreeSet<&str> = versions.iter().map(|f| f.path).collect();
    let wanted: BTreeSet<String> = found.iter().flat_map(|c| c.wanted(&in_merge)).collect();
    if wanted.is_empty() {
        return;
    }
    let wanted: Vec<String> = wanted.into_iter().collect();
    let texts: HashMap<&str, String> = wanted
        .iter()
        .map(String::as_str)
        .zip(repo.read(&wanted))
        .filter_map(|(path, text)| Some((path, text?)))
        .collect();
    found.retain(|c| {
        !c.wanted(&in_merge).iter().any(|path| {
            let text = texts.get(path.as_str());
            text.is_some_and(|t| c.ruled_out_by(path, t))
        })
    });
}
