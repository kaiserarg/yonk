//! Part of check 1, [`FindingKind::BrokenReference`]: one side makes a Rust
//! module private (`pub mod convert;` to `mod convert;`), the other adds a use
//! of a path through it (`use crate::a::convert::f;`) from outside its parent
//! module. Git merges this cleanly, but the result does not compile (`E0603`,
//! module is private).
//!
//! # What counts
//!
//! A module is followed when every version of the merge declares it once, in
//! the same file, one side narrowed who can see it, the other side did not
//! touch that, and the merge kept the narrower form. A use is *out of reach*
//! when it sits in the module's crate, but outside the module that can still
//! see it. A file is reported when the other side added such a use to it and
//! the merged text has one. The narrowing side must have none at all:
//! otherwise it was broken before the merge, or misread here.
//!
//! Modules are placed by their files' paths, so the merge need not contain the
//! `mod` items that lead to them. A path that starts with an imported name
//! (`use crate::a; a::convert::f()`) is followed through that one import.
//!
//! A path in the arguments of a standard macro that takes plain values
//! (`println!("{}", crate::a::convert::f())`) counts like one in other code.
//! It is left out when a file of the merge defines a macro of that name, when
//! the user's file imports one, or when the arguments declare items.
//! A macro that replaces a standard one is not noticed when it comes from a
//! glob import (`use other::*`), from `#[macro_use] extern crate other`, or from
//! a `macro_rules!` in a file that is not part of the merge: its arguments are
//! taken for plain values.
//!
//! # Integration tests
//!
//! A module that is no longer `pub` is also out of reach of the package's
//! integration tests, `tests/*.rs`, even if the whole crate still sees it: a
//! path there starts with the library's name (`m::a::f()`), which is the
//! package's name in `Cargo.toml`. Such a use counts when only one side took
//! the `pub` away, every module above it is `pub` in the merge and on the
//! using side, and the test binds the library's name to nothing else. An
//! import of the module alone (`use m::a;`) must also be the start of a path
//! there (`a::f()`): the crate may export a macro called `a`.
//!
//! Left out is a package whose library name is not certain: a `Cargo.toml`
//! that the merge changed or that can't be read, one that names or places the
//! library itself or turns off `autotests`, or one with a key or table called
//! like the crate, which may be a dependency.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a `mod` under `#[cfg]` or declared twice, `pub(in ..)`, any `#[path]`
//! in the merge, a parent module that two files or an import may hold, an
//! import that may be of a function with the module's name, and an imported
//! name that the file binds more than once, in any module. `crate::` leads
//! nowhere in a file without a path or outside `src` (or under `src/bin`): the
//! file may be any module of its crate. A path into `lib.rs` or `main.rs`,
//! which are roots of two crates, only counts in that file itself.
//!
//! Known misses:
//!
//! - a path in the arguments of any other macro, also of one inside a standard
//!   macro's, or in `#[derive(..)]`;
//! - one from another crate that is not directly in the package's `tests/`: in
//!   a directory below it, in `examples/`, `benches/`, `src/main.rs` or
//!   `src/bin/`, or in another package;
//! - one from a file in `tests/` when the merge changed `Cargo.toml` at all, the
//!   library has a name of its own there (`[lib]`), or the file has an
//!   `extern crate m;` or, in the same module, a glob import or an item macro;
//! - `::m::a::f()` from a file in `tests/` inside a macro's arguments;
//! - one that starts with a name imported inside a function or by a glob, or
//!   whose import itself starts with an imported name;
//! - one that reaches an imported name through `self::` or `super::`.
//!
//! # Cost
//!
//! One walk of each version of a file that a side changed and whose four
//! versions all have the word `mod`. Only when a module was narrowed: one walk
//! of every merged file, and then, only if one has a use out of reach, of the
//! other versions that have the module's name. These walks also go through the
//! arguments of the macro calls that have the name. `Cargo.toml` is read once
//! per package, and only when a module lost its `pub` and a merged test, which
//! the other side changed, has a path with its name. The files that declare
//! the modules above it are read and walked only when a finding is ready.

use super::paths_rust::{children, may_define, name, scope, segments, text, RustFile};
use super::{
    walk, FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED, OURS, THEIRS,
};
use crate::parse::parse_with_tree;
use crate::Language;
use std::collections::{BTreeMap, HashSet};
use tree_sitter::Node;

/// The standard macros whose arguments are plain values: the same list as
/// `VALUE_MACROS` in `locals_rust.rs`.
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

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let Some(files) = files
        .iter()
        .filter(|f| f.lang.name() == "rust")
        .map(RustFile::new)
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    // `None`: a file can't be parsed again, so its uses are unknown.
    if let Some(found) = findings(&files, opaque, repo) {
        out.extend(found);
    }
}

fn findings(
    files: &[RustFile],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
) -> Option<Vec<Finding>> {
    let places: Vec<Place> = files
        .iter()
        .map(|f| place(f.path.unwrap_or_default()))
        .collect();
    let mut targets = narrowed(files, &places, opaque)?;
    targets.retain(|t| !t.outer || (repo.is_some() && t.may_be_tested(files)));
    if targets.is_empty() || files.iter().any(|f| f.src.iter().any(|s| moves_modules(s))) {
        return Some(Vec::new());
    }
    let names: HashSet<&str> = targets.iter().map(|t| t.name).collect();

    let merged = Version::new(files, &places, opaque, MERGED, &names)?;
    if let Some(repo) = repo {
        merged.name_libraries(&mut targets, repo);
    }
    targets.retain(|t| {
        (0..files.len()).any(|file| merged.out_of_reach(t, file, true) > 0) && !merged.unclear(t)
    });
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let base = Version::new(files, &places, opaque, BASE, &names)?;
    let ours = Version::new(files, &places, opaque, OURS, &names)?;
    let theirs = Version::new(files, &places, opaque, THEIRS, &names)?;

    let mut out = Vec::new();
    for t in &targets {
        let (side, other) = match t.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        let only_mod = [&base, &ours, &theirs, &merged]
            .iter()
            .all(|v| v.only_a_module(t));
        let count = |v: &Version, file| v.out_of_reach(t, file, only_mod);
        // With the paths that may have been such uses all along: moving an
        // import can make one clear.
        let possible = |v: &Version, file| count(v, file) + v.unsure(t, file, only_mod);
        // An import that may be of something else is a reason for doubt here.
        let used = |file| side.out_of_reach(t, file, only_mod || t.outer) > 0;
        if (0..files.len()).any(used) {
            continue; // Broken before the merge.
        }
        // Looked up for the first finding only.
        let mut public_parent = None;
        for (file, f) in files.iter().enumerate() {
            if count(&merged, file) > 0
                && count(other, file) > count(&base, file)
                && possible(other, file) > possible(&base, file)
                && (!t.outer
                    || (merged.surely_uses(t, file)
                        && *public_parent.get_or_insert_with(|| has_public_parent(files, t, repo))))
            {
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: t.name.to_string(),
                    side: Some(t.side),
                    message: t.message(),
                });
            }
        }
    }
    Some(out)
}

/// Whether a module may not be where its file's path says.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path") || (src.contains("cfg_attr") && src.contains("path ="))
}

// ---------------------------------------------------------------- Modules

/// Where a file sits in its crate, as [`RustFile`] has it.
struct Place<'a> {
    /// The path up to `src`, or the file itself when it is a crate root of
    /// its own (`tests/x.rs`, `src/bin/x.rs`); empty without a path.
    krate: String,
    /// The module path in that crate (`src/a/b.rs` -> `[a, b]`).
    module: Vec<&'a str>,
}

/// The crate and module path of the file at `path`.
fn place(path: &str) -> Place<'_> {
    let own_crate = || Place {
        krate: path.to_string(),
        module: Vec::new(),
    };
    let comps: Vec<&str> = path
        .split(['/', '\\'])
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    let Some(i) = comps.iter().rposition(|c| *c == "src") else {
        return own_crate();
    };
    let (krate, module) = comps.split_at(i + 1);
    let mut module = module.to_vec();
    if module.is_empty() || (module.len() > 1 && module.first() == Some(&"bin")) {
        return own_crate();
    }
    if let Some(last) = module.last_mut() {
        *last = last.strip_suffix(".rs").unwrap_or(last);
    }
    match module.as_slice() {
        ["lib" | "main"] => module.clear(),
        [.., "mod"] => {
            module.pop();
        }
        _ => {}
    }
    Place {
        krate: krate.join("/"),
        module,
    }
}

/// A module that one side made harder to see.
struct Target<'a> {
    name: &'a str,
    /// The file that declares it, and the inline modules around it there.
    file: usize,
    scope: Vec<&'a str>,
    /// The full path of its parent module; empty only for an `outer` one.
    parent: Vec<&'a str>,
    /// The module that can still see it, with everything below.
    reach: Vec<&'a str>,
    side: MergeSide,
    /// It is no longer `pub`, so the package's integration tests can't see it.
    /// Only their uses count, not those in its own crate.
    outer: bool,
    /// The name of its crate, for an `outer` one that is not dropped.
    library: String,
}

impl Target<'_> {
    /// Whether the other side changed an integration test of the package that
    /// has the module's name.
    fn may_be_tested(&self, files: &[RustFile]) -> bool {
        let home = files.get(self.file).and_then(|f| f.path);
        let package = home.and_then(library_package);
        package.is_some()
            && files.iter().any(|f| {
                f.path.and_then(test_package) == package
                    && f.src[self.side.other().version()] != f.src[BASE]
                    && f.src[MERGED].contains(self.name)
            })
    }

    /// Whether the full path `path` leads through it. `only_mod`: nothing else
    /// has its name.
    fn is_on(&self, path: &[&str], end: End, only_mod: bool) -> bool {
        match path.strip_prefix(self.parent.as_slice()) {
            Some([name]) if *name == self.name => match end {
                End::Module => true,
                End::Import => only_mod,
                End::Code => false,
            },
            Some([name, ..]) => *name == self.name,
            _ => false,
        }
    }

    fn message(&self) -> String {
        let name = self.name;
        if self.outer {
            let path = [&[self.library.as_str()], self.parent.as_slice(), &[name]].concat();
            return format!(
                "{} made `mod {name}` private to its crate, but {} added a use of `{}` from \
                 outside it",
                self.side.name(),
                self.side.other().name(),
                path.join("::"),
            );
        }
        let parent = self.parent.last().copied().unwrap_or_default();
        let (narrowed, outside) = if self.reach == self.parent {
            (
                format!("made `mod {name}` private"),
                "outside its parent module",
            )
        } else {
            (
                format!("limited `mod {name}` to `pub(super)`"),
                "outside its reach",
            )
        };
        format!(
            "{} {narrowed}, but {} added a use of `{parent}::{name}` from {outside}",
            self.side.name(),
            self.side.other().name(),
        )
    }
}

/// Who can see a module, as one version declares it.
struct Seen<'a> {
    /// The module that can, with everything below ([`reach`]).
    reach: Vec<&'a str>,
    /// Plain `pub`: other crates may see it too.
    public: bool,
}

/// The modules only one side narrowed; `None` when a file can't be parsed
/// again.
fn narrowed<'a>(
    files: &[RustFile<'_, 'a>],
    places: &[Place<'a>],
    opaque: &[&str],
) -> Option<Vec<Target<'a>>> {
    let mut out = Vec::new();
    for (file, (f, place)) in files.iter().zip(places).enumerate() {
        let changed = f.src[OURS] != f.src[BASE] || f.src[THEIRS] != f.src[BASE];
        if !changed || !f.src.iter().all(|s| s.contains("mod")) {
            continue;
        }
        // Each declaration by version; `None` for one we can't use.
        type Declared<'a> = [Vec<Option<Seen<'a>>>; 4];
        let mut found: BTreeMap<(Vec<&'a str>, &'a str), Declared<'a>> = BTreeMap::new();
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            walk(&*f.trees[v].get()?, |node| {
                if node.kind() != "mod_item" {
                    return;
                }
                let (Some(name), Some((scope, false))) =
                    (name(node, "name", src), scope(node, src))
                else {
                    return;
                };
                let parent = [place.module.as_slice(), &scope].concat();
                let seen = (!under_cfg(node, src))
                    .then(|| reach(node, src, parent))
                    .flatten()
                    .map(|reach| Seen {
                        reach,
                        public: is_public(node, src),
                    });
                found.entry((scope, name)).or_default()[v].push(seen);
            });
        }
        for ((scope, name), declared) in found {
            let [Some(base), Some(ours), Some(theirs), Some(merged)] = declared.map(only) else {
                continue;
            };
            let parent = [place.module.as_slice(), &scope].concat();
            // All of the crate sees into its root.
            let inner = if parent.is_empty() {
                None
            } else if theirs.reach == base.reach {
                Some((MergeSide::Ours, &ours))
            } else if ours.reach == base.reach {
                Some((MergeSide::Theirs, &theirs))
            } else {
                None
            }
            .filter(|(_, new)| {
                new.reach.len() > base.reach.len()
                    && new.reach.starts_with(&base.reach)
                    && merged.reach == new.reach
            });
            let outer = if !base.public
                || merged.public
                || ours.public == theirs.public
                || f.path.and_then(library_package).is_none()
            {
                None
            } else if theirs.public {
                Some((MergeSide::Ours, &ours))
            } else {
                Some((MergeSide::Theirs, &theirs))
            }
            .filter(|(_, new)| merged.reach == new.reach);
            if (inner.is_none() && outer.is_none()) || may_define(opaque, "mod", name) {
                continue;
            }
            for (change, outer) in [(inner, false), (outer, true)] {
                let Some((side, new)) = change else { continue };
                out.push(Target {
                    name,
                    file,
                    scope: scope.clone(),
                    parent: parent.clone(),
                    reach: new.reach.clone(),
                    side,
                    outer,
                    library: String::new(),
                });
            }
        }
    }
    Some(out)
}

/// The one usable declaration of a version.
fn only<T>(mut found: Vec<Option<T>>) -> Option<T> {
    match found.len() {
        1 => found.pop()?,
        _ => None,
    }
}

/// The module of this crate that can see the `mod` item `node` of `parent`,
/// with everything below it: `[]` for the whole crate. `None` when unclear.
fn reach<'a>(node: Node, src: &str, mut parent: Vec<&'a str>) -> Option<Vec<&'a str>> {
    let Some(vis) = visibility(node) else {
        return Some(parent);
    };
    let vis: String = text(vis, src)?.split_whitespace().collect();
    match vis.as_str() {
        "pub(self)" => Some(parent),
        "pub(super)" => {
            parent.pop()?;
            Some(parent)
        }
        "pub" | "pub(crate)" | "crate" => Some(Vec::new()),
        _ => None,
    }
}

fn visibility(item: Node) -> Option<Node> {
    children(item)
        .into_iter()
        .find(|n| n.kind() == "visibility_modifier")
}

/// Whether `item` is plain `pub`.
fn is_public(item: Node, src: &str) -> bool {
    visibility(item).and_then(|vis| text(vis, src)) == Some("pub")
}

/// Whether `#[cfg]` decides if `item` or a module around it exists.
fn under_cfg(item: Node, src: &str) -> bool {
    let mut next = Some(item);
    while let Some(n) = next {
        if n.kind() == "mod_item" && has_cfg(n, src) {
            return true;
        }
        next = n.parent();
    }
    false
}

/// Whether a `#[cfg(..)]` or `#[cfg_attr(..)]` is above `item`.
fn has_cfg(item: Node, src: &str) -> bool {
    let mut above = item.prev_sibling();
    while let Some(n) = above.filter(|n| n.is_extra() || n.kind() == "attribute_item") {
        let is_cfg = n.kind() == "attribute_item"
            && text(n, src).is_some_and(|t| {
                t.trim_start_matches(|c: char| c == '#' || c == '[' || c.is_whitespace())
                    .starts_with("cfg")
            });
        if is_cfg {
            return true;
        }
        above = n.prev_sibling();
    }
    false
}

// ---------------------------------------------------------------- Packages

/// The directory of the package (`""` for the root) whose library the file at
/// `path` is part of. `None` for `src/main.rs`, a root of another crate.
fn library_package(path: &str) -> Option<&str> {
    let krate = place(path).krate;
    let file = path.strip_prefix(krate.as_str())?.strip_prefix('/')?;
    if file == "main.rs" {
        return None;
    }
    below(path.get(..krate.len())?, "src")
}

/// The directory of the package that the file at `path` is an integration
/// test of.
fn test_package(path: &str) -> Option<&str> {
    let (dir, file) = path.rsplit_once('/')?;
    file.strip_suffix(".rs")?;
    below(dir, "tests")
}

/// `dir` without its last part, which must be `last`.
fn below<'p>(dir: &'p str, last: &str) -> Option<&'p str> {
    match dir.strip_suffix(last)? {
        "" => Some(""),
        above => above.strip_suffix('/'),
    }
}

/// The path of `file` in the directory `dir` (`""` for the root).
fn join(dir: &str, file: &str) -> String {
    if dir.is_empty() {
        file.to_string()
    } else {
        format!("{dir}/{file}")
    }
}

/// The name of the library crate of the package with this `Cargo.toml`, read
/// line by line. `None` unless it can only be the package's name.
fn library_name(manifest: &str) -> Option<String> {
    if manifest.contains("\"\"\"") || manifest.contains("'''") {
        return None;
    }
    let mut table: Option<Vec<String>> = None;
    let mut package = None;
    // Every other key and part of a table's name.
    let mut others: Vec<String> = Vec::new();
    // How many brackets a value of several lines has left open.
    let mut open = 0usize;
    for line in manifest.lines() {
        let (line, marks) = unquoted(line)?;
        let mut value = 0;
        if open == 0 {
            if line.trim().is_empty() {
                continue;
            }
            if let Some(header) = line.trim().strip_prefix('[') {
                let header = header.strip_suffix(']')?;
                let array = header.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
                let parts = keys(array.unwrap_or(header));
                others.extend(parts.iter().cloned());
                table = Some(parts);
                continue;
            }
            let (equals, _) = *marks.iter().find(|(_, c)| *c == '=')?;
            value = equals + 1;
            let key = keys(line.get(..equals)?);
            let table: Vec<&str> = table.as_ref()?.iter().map(String::as_str).collect();
            match (table.as_slice(), key.first()?.as_str()) {
                (["package"], "name") => {
                    if package.replace(plain_string(line.get(value..)?)?).is_some() {
                        return None;
                    }
                    continue;
                }
                (["package"], "autolib" | "autotests")
                | (["lib"], "name" | "path" | "proc-macro" | "proc_macro") => return None,
                _ => others.extend(key),
            }
        }
        for (_, c) in marks.iter().filter(|(at, _)| *at >= value) {
            match c {
                '[' | '{' => open += 1,
                ']' | '}' => open = open.checked_sub(1)?,
                _ => {}
            }
        }
    }
    let library = package?.replace('-', "_");
    let taken = others.iter().any(|name| name.replace('-', "_") == library);
    (open == 0 && !taken).then_some(library)
}

/// `line` of a TOML file without its comment, and its characters outside of
/// strings. `None` when a string does not end.
fn unquoted(line: &str) -> Option<(&str, Vec<(usize, char)>)> {
    let mut marks = Vec::new();
    let mut quote = None;
    let mut chars = line.char_indices();
    while let Some((at, c)) = chars.next() {
        match quote {
            Some('"') if c == '\\' => {
                chars.next();
            }
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '#' => return Some((line.get(..at)?, marks)),
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None => marks.push((at, c)),
        }
    }
    quote.is_none().then_some((line, marks))
}

/// The parts of a dotted TOML key. A quoted one with a dot gives more parts.
fn keys(key: &str) -> Vec<String> {
    key.split('.')
        .map(|part| part.trim().trim_matches(['"', '\'']).trim().to_string())
        .collect()
}

/// The text of a TOML string that can be a package's name.
fn plain_string(value: &str) -> Option<&str> {
    let value = value.trim();
    let text = ['"', '\'']
        .iter()
        .find_map(|q| value.strip_prefix(*q)?.strip_suffix(*q))?;
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    (!text.is_empty() && text.chars().all(plain)).then_some(text)
}

/// Whether every module above `t` is declared once, as `pub`, in the merge and
/// on the side that uses `t`: only then could that side reach it from outside.
fn has_public_parent(files: &[RustFile], t: &Target, repo: Option<&dyn RepoFiles>) -> bool {
    if t.parent.is_empty() {
        return true;
    }
    let (Some(repo), Some(package)) = (
        repo,
        files
            .get(t.file)
            .and_then(|f| f.path)
            .and_then(library_package),
    ) else {
        return false;
    };
    let src = join(package, "src");
    // The files that may declare one, and how many modules lead to each.
    let mut homes = vec![(format!("{src}/lib.rs"), 0)];
    for depth in 1..t.parent.len() {
        let dir = format!("{src}/{}", t.parent[..depth].join("/"));
        homes.extend([
            (format!("{dir}.rs"), depth),
            (format!("{dir}/mod.rs"), depth),
        ]);
    }
    let in_merge = |path: &str| files.iter().find(|f| f.path == Some(path));
    let (changed, unchanged): (Vec<_>, Vec<_>) = homes
        .into_iter()
        .partition(|(path, _)| in_merge(path).is_some());

    // By version, then by the number of modules above it: whether each
    // declaration of a module above `t` is `pub`.
    let mut found = [(); 2].map(|()| vec![Vec::new(); t.parent.len()]);
    for (path, depth) in &changed {
        let Some(f) = in_merge(path) else {
            return false;
        };
        for (found, v) in found.iter_mut().zip([MERGED, t.side.other().version()]) {
            let Some(tree) = f.trees[v].get() else {
                return false;
            };
            walk(&tree, |node| add_parent(node, f.src[v], t, *depth, found));
        }
    }
    if !unchanged.is_empty() {
        let paths: Vec<String> = unchanged.iter().map(|(path, _)| path.clone()).collect();
        for (text, (_, depth)) in repo.read(&paths).iter().zip(&unchanged) {
            // Of `a.rs` and `a/mod.rs` one is missing. If the other can't be
            // read, no declaration is found.
            let Some(text) = text else { continue };
            let rust = Language::from_name("rust").filter(|_| !moves_modules(text));
            let Some(parsed) = rust.and_then(|rust| parse_with_tree(rust, text).ok()) else {
                return false;
            };
            for found in &mut found {
                walk(&parsed.tree, |node| {
                    add_parent(node, text, t, *depth, found);
                });
            }
        }
    }
    found.iter().flatten().all(|public| public == &[true])
}

/// Note in `found` whether `node` is `pub`, if it declares a module above `t`
/// in a file that `depth` of those modules lead to.
fn add_parent(node: Node, src: &str, t: &Target, depth: usize, found: &mut [Vec<bool>]) {
    if node.kind() != "mod_item" {
        return;
    }
    let (Some(name), Some((scope, false))) = (name(node, "name", src), scope(node, src)) else {
        return;
    };
    let inline = t.parent.get(depth..).unwrap_or_default();
    if inline.starts_with(&scope) && inline.get(scope.len()) == Some(&name) {
        if let Some(found) = found.get_mut(depth + scope.len()) {
            found.push(is_public(node, src) && !under_cfg(node, src));
        }
    }
}

// ---------------------------------------------------------------- Uses

/// What a path that ends at a module's name means.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    /// `use a::m::{self}` or `use a::m::*`: the module.
    Module,
    /// `use a::m`: everything called `m`, which may be a function too.
    Import,
    /// `a::m` in code: never a module.
    Code,
}

/// A path as it is written.
struct Written<'a> {
    path: Vec<&'a str>,
    end: End,
    /// The inline modules around it.
    scope: Vec<&'a str>,
    /// Inside another item of that module (a function, an `impl`).
    nested: bool,
    /// The macros whose arguments it is in, outermost first.
    macros: Vec<&'a str>,
    /// In a macro's arguments, where it may be something else than a path.
    doubt: bool,
}

/// A name that an import outside of functions binds.
struct Alias<'a> {
    /// The inline modules around the import.
    scope: Vec<&'a str>,
    name: &'a str,
    /// Where it leads, as written; `[""]` for another crate.
    path: Vec<&'a str>,
}

/// What one version of a file declares, and its paths with a target's name.
#[derive(Default)]
struct Facts<'a> {
    paths: Vec<Written<'a>>,
    /// Each `mod`: the inline modules around it, its name, and whether it has
    /// a body.
    mods: Vec<(Vec<&'a str>, &'a str, bool)>,
    aliases: Vec<Alias<'a>>,
    /// The inline modules with a glob import or a macro call among their
    /// items: they may hold any name.
    open: Vec<Vec<&'a str>>,
    /// Functions, constants, statics and macros, wherever they are.
    values: HashSet<&'a str>,
    /// The macros it defines, wherever they are.
    macros: HashSet<&'a str>,
    /// What imports and items inside functions bind.
    locals: HashSet<&'a str>,
    local_glob: bool,
}

impl<'a> Facts<'a> {
    fn new(f: &RustFile<'_, 'a>, v: usize, names: &HashSet<&str>) -> Option<Self> {
        let mut facts = Facts::default();
        let src = f.src[v];
        // The end of the last `use` or visibility: their paths are no code.
        let mut skip = 0;
        walk(&*f.trees[v].get()?, |node| match node.kind() {
            "use_declaration" => {
                skip = node.end_byte();
                facts.add_use(node, src, names);
            }
            "visibility_modifier" => skip = skip.max(node.end_byte()),
            "scoped_identifier" | "scoped_type_identifier" => {
                if node.start_byte() >= skip && !is_prefix(node) {
                    let path = text(node, src).map(segments).unwrap_or_default();
                    facts.add_path(path, End::Code, node, src, names);
                }
            }
            kind => {
                facts.add_item(node, src);
                if kind == "macro_invocation" {
                    facts.add_macro(node, src, names);
                }
            }
        });
        Some(facts)
    }

    fn add_path(
        &mut self,
        path: Vec<&'a str>,
        end: End,
        node: Node,
        src: &'a str,
        names: &HashSet<&str>,
    ) {
        if !path.iter().any(|s| names.contains(s)) {
            return;
        }
        if let Some((scope, nested)) = scope(node, src) {
            self.paths.push(Written {
                path,
                end,
                scope,
                nested,
                macros: Vec::new(),
                doubt: false,
            });
        }
    }

    /// Add the paths in the arguments of the macro call `node`, which the
    /// parser leaves as tokens.
    fn add_macro(&mut self, node: Node, src: &'a str, names: &HashSet<&str>) {
        if !text(node, src).is_some_and(|t| names.iter().any(|n| t.contains(n))) {
            return;
        }
        let (Some((scope, nested)), Some(called)) = (
            scope(node, src),
            node.child_by_field_name("macro").and_then(|m| text(m, src)),
        ) else {
            return;
        };
        let called = segments(called);
        let (known, called) = match called.as_slice() {
            [name] | ["std" | "core" | "alloc", name] | ["", "std" | "core" | "alloc", name] => {
                (VALUE_MACROS.contains(name), *name)
            }
            _ => (false, ""),
        };
        let first = self.paths.len();
        let mut items = false;
        let mut todo: Vec<(Node, Vec<&'a str>, bool)> = children(node)
            .into_iter()
            .filter(|n| n.kind() == "token_tree")
            .map(|n| (n, vec![called], !known))
            .collect();
        while let Some((group, macros, doubt)) = todo.pop() {
            let tokens = children(group);
            let kind = |i: Option<usize>| i.and_then(|i| tokens.get(i)).map_or("", Node::kind);
            let mut i = 0;
            while let Some(&token) = tokens.get(i) {
                let at = i;
                i += 1;
                items |= declares_item(token, src);
                if token.kind() == "token_tree" {
                    let mut inner = macros.clone();
                    let unknown = match (kind(at.checked_sub(2)), kind(at.checked_sub(1))) {
                        // An attribute, `#[..]` or `#![..]`.
                        (_, "#") | ("#", "!") => true,
                        ("identifier", "!") => {
                            let name = text(tokens[at - 2], src).unwrap_or_default();
                            inner.push(name);
                            !VALUE_MACROS.contains(&name) || kind(at.checked_sub(3)) == "::"
                        }
                        _ => false,
                    };
                    todo.push((token, inner, doubt || unknown));
                    continue;
                }
                if !matches!(token.kind(), "crate" | "self" | "super" | "identifier")
                    || matches!(kind(at.checked_sub(1)), "::" | "." | "$")
                {
                    continue;
                }
                while kind(Some(i)) == "::" && is_segment(kind(Some(i + 1))) {
                    i += 2;
                }
                let path: Vec<&'a str> = tokens[at..i]
                    .iter()
                    .step_by(2)
                    .filter_map(|n| text(*n, src))
                    .flat_map(segments)
                    .collect();
                if path.iter().any(|s| names.contains(s)) {
                    self.paths.push(Written {
                        path,
                        end: End::Code,
                        scope: scope.clone(),
                        nested,
                        macros: macros.clone(),
                        // `a::m!(..)` calls a macro.
                        doubt: doubt || kind(Some(i)) == "!",
                    });
                }
            }
        }
        // They may bind the first name of any of these paths.
        if items {
            self.paths[first..].iter_mut().for_each(|w| w.doubt = true);
        }
    }

    fn add_item(&mut self, node: Node, src: &'a str) {
        if node.kind() == "macro_definition" {
            self.macros.extend(name(node, "name", src));
        }
        match node.kind() {
            "mod_item" => {
                let Some(name) = name(node, "name", src) else {
                    return;
                };
                match scope(node, src) {
                    Some((scope, false)) => {
                        let inline = node.child_by_field_name("body").is_some();
                        self.mods.push((scope, name, inline));
                    }
                    _ => {
                        self.locals.insert(name);
                    }
                }
            }
            "struct_item" | "union_item" | "enum_item" | "type_item" | "trait_item"
            | "type_parameter" => self.locals.extend(name(node, "name", src)),
            "extern_crate_declaration" => {
                let bound = name(node, "alias", src).or_else(|| name(node, "name", src));
                self.bind(bound, vec![""], scope(node, src));
            }
            "function_item"
            | "function_signature_item"
            | "const_item"
            | "static_item"
            | "macro_definition" => self.values.extend(name(node, "name", src)),
            "macro_invocation" => {
                // `m!();` at the top of a file is an expression.
                let item = node
                    .parent()
                    .filter(|p| p.kind() == "expression_statement")
                    .unwrap_or(node);
                if let Some((scope, false)) = scope(item, src) {
                    self.open.push(scope);
                }
            }
            _ => {}
        }
    }

    /// An import of `path` binds `name` in `scope`, as [`scope`] gives it.
    fn bind(
        &mut self,
        name: Option<&'a str>,
        path: Vec<&'a str>,
        scope: Option<(Vec<&'a str>, bool)>,
    ) {
        let Some(name) = name else { return };
        match scope {
            Some((scope, false)) => self.aliases.push(Alias { scope, name, path }),
            _ => {
                self.locals.insert(name);
            }
        }
    }

    fn add_use(&mut self, item: Node, src: &'a str, names: &HashSet<&str>) {
        let Some(arg) = item.child_by_field_name("argument") else {
            return;
        };
        let scope = scope(item, src);
        let mut todo = vec![(arg, Vec::new())];
        while let Some((node, prefix)) = todo.pop() {
            let joined = |n: Option<Node>| {
                let mut path: Vec<&'a str> = prefix.clone();
                path.extend(n.and_then(|n| text(n, src)).into_iter().flat_map(segments));
                path
            };
            match node.kind() {
                "use_list" => {
                    todo.extend(children(node).into_iter().map(|n| (n, prefix.clone())));
                }
                "scoped_use_list" => {
                    let path = match node.child_by_field_name("path") {
                        Some(path) => joined(Some(path)),
                        None => vec![""], // `use ::{a::b}`: other crates.
                    };
                    todo.extend(node.child_by_field_name("list").map(|l| (l, path)));
                }
                "use_wildcard" => {
                    match &scope {
                        Some((s, false)) => self.open.push(s.clone()),
                        _ => self.local_glob = true,
                    }
                    let path = joined(node.named_child(0));
                    self.add_path(path, End::Module, item, src, names);
                }
                "identifier" | "scoped_identifier" | "self" | "use_as_clause" => {
                    let mut path = joined(match node.kind() {
                        "use_as_clause" => node.child_by_field_name("path"),
                        _ => Some(node),
                    });
                    let mut end = End::Import;
                    if path.last() == Some(&"self") {
                        path.pop(); // `use a::{self}` binds the module `a`.
                        end = End::Module;
                    }
                    let bound = name(node, "alias", src).or(path.last().copied());
                    self.bind(bound, path.clone(), scope.clone());
                    self.add_path(path, end, item, src, names);
                }
                _ => {}
            }
        }
    }

    fn declares(&self, scope: &[&str], name: &str) -> bool {
        self.mods.iter().any(|(s, n, _)| s == scope && *n == name)
    }

    /// Whether something in a function may hide the module's `name` from `w`.
    fn shadowed(&self, w: &Written<'a>, name: &str) -> bool {
        w.nested && (self.local_glob || self.locals.contains(name))
    }

    /// The path of the import that binds the first name of `w`. `None` when the
    /// file binds that name in any other place too, or a glob may.
    fn import(&self, w: &Written<'a>) -> Option<&[&'a str]> {
        let first = *w.path.first()?;
        if (w.nested && self.local_glob)
            || self.locals.contains(first)
            || self.mods.iter().any(|(_, name, _)| *name == first)
        {
            return None;
        }
        let mut bound = self.aliases.iter().filter(|a| a.name == first);
        match (bound.next(), bound.next()) {
            (Some(only), None) if only.scope == w.scope => Some(&only.path),
            _ => None,
        }
    }

    /// Whether `library`, at the start of the path `w` in an integration test,
    /// can only be that crate. `global`: it is written `::library`.
    fn is_library(&self, w: &Written<'a>, library: &str, global: bool) -> bool {
        !self.locals.contains(library)
            && !self.mods.iter().any(|(_, name, _)| *name == library)
            && !self
                .aliases
                .iter()
                .any(|a| a.name == library && a.path != [library])
            && (global || !(self.open.contains(&w.scope) || (w.nested && self.local_glob)))
    }

    /// The path that `w`, written in an integration test, leads to in the crate
    /// `library`. `None` when that is unclear or it leads elsewhere.
    fn resolve_in(&self, w: &Written<'a>, library: &str) -> Option<Vec<&'a str>> {
        let (first, rest) = w.path.split_first()?;
        let path = if first.is_empty() || *first == library {
            w.path.clone()
        } else {
            let import = self.import(w)?;
            if import == [""] {
                return None; // `extern crate`
            }
            [import, rest].concat()
        };
        let global = path.first()?.is_empty();
        let (krate, path) = path.get(usize::from(global)..)?.split_first()?;
        let odd = |s: &&str| matches!(*s, "" | "self" | "super" | "crate");
        (*krate == library && !path.iter().any(odd) && self.is_library(w, library, global))
            .then(|| path.to_vec())
    }

    /// The full path that `w`, written in module `at` of the file at `place`,
    /// leads to through modules. `None` when that is unclear.
    fn resolve(
        &self,
        w: &Written<'a>,
        at: &[&'a str],
        place: &Place<'a>,
        file: &RustFile<'_, 'a>,
    ) -> Option<Vec<&'a str>> {
        let (first, rest) = w.path.split_first()?;
        let start = match *first {
            "crate" | "self" | "super" => self.start(first, &w.scope, at, place, file)?,
            child if self.declares(&w.scope, child) => {
                if self.shadowed(w, child) {
                    return None;
                }
                self.start(child, &w.scope, at, place, file)?
            }
            _ => {
                // One import only: `use a::a;` would lead back to itself.
                let (first, rest) = self.import(w)?.split_first()?;
                append(self.start(first, &w.scope, at, place, file)?, rest)?
            }
        };
        append(start, rest)
    }

    /// The module that `first` means at the start of a path in `scope`, which
    /// is the module `at`. `None` for another crate or an import.
    fn start(
        &self,
        first: &'a str,
        scope: &[&'a str],
        at: &[&'a str],
        place: &Place<'a>,
        file: &RustFile<'_, 'a>,
    ) -> Option<Vec<&'a str>> {
        match first {
            // The file may be any module of its crate, not the root.
            "crate" if place.krate == file.path.unwrap_or_default() => None,
            "crate" => Some(Vec::new()),
            "self" => Some(at.to_vec()),
            "super" => append(at.to_vec(), &[first]),
            child if self.declares(scope, child) => append(at.to_vec(), &[child]),
            _ => None,
        }
    }

    /// Whether `w`, which [`resolve`](Self::resolve) leads nowhere of interest,
    /// starts with a name (or an import of one) that this file may bind to
    /// something else than [`resolve`](Self::resolve) knows.
    fn unsure(&self, w: &Written<'a>) -> bool {
        let written = self.import(w).unwrap_or(&w.path);
        let relative = |s: &&str| matches!(*s, "self" | "super");
        let Some(name) = written.iter().copied().find(|s| !relative(s)) else {
            return false;
        };
        let imported = self.aliases.iter().any(|a| a.name == name);
        if written.first().is_some_and(relative) {
            return imported;
        }
        if name == "crate" || name.is_empty() {
            return false;
        }
        self.shadowed(w, name)
            || (!self.declares(&w.scope, name)
                && (imported || self.locals.contains(name) || self.open.contains(&w.scope)))
    }
}

/// `path` with the segments of `rest` after it; `None` above the crate's root.
fn append<'a>(mut path: Vec<&'a str>, rest: &[&'a str]) -> Option<Vec<&'a str>> {
    for seg in rest {
        match *seg {
            "super" => {
                path.pop()?;
            }
            seg => path.push(seg),
        }
    }
    Some(path)
}

/// Whether a scoped name is only the start of a longer path, also of one with
/// type arguments (`a::T::<u8>::new`).
fn is_prefix(node: Node) -> bool {
    let generic = |n: &Node| {
        matches!(
            n.kind(),
            "generic_type" | "generic_type_with_turbofish" | "generic_function"
        )
    };
    let parent = node.parent();
    let above = match parent.filter(generic) {
        Some(n) => n.parent(),
        None => parent,
    };
    above.is_some_and(|n| matches!(n.kind(), "scoped_identifier" | "scoped_type_identifier"))
}

/// Whether a path in `src` starts with `name`.
fn starts_path(src: &str, name: &str) -> bool {
    src.match_indices(&format!("{name}::")).any(|(at, _)| {
        let before = src.get(..at).and_then(|s| s.chars().next_back());
        !before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | ':'))
    })
}

/// Whether a token of this kind can follow `::` in a path. The words that are
/// keywords only in some places are tokens of their own.
fn is_segment(kind: &str) -> bool {
    matches!(
        kind,
        "crate" | "self" | "super" | "identifier" | "primitive_type" | "default" | "union" | "gen"
    )
}

/// Whether `token`, in a macro's arguments, may start an item or an import.
fn declares_item(token: Node, src: &str) -> bool {
    match token.kind() {
        "use" | "mod" | "fn" | "struct" | "enum" | "trait" | "type" | "const" | "static" => true,
        "identifier" => matches!(text(token, src), Some("extern" | "macro_rules")),
        _ => false,
    }
}

/// The files of the merge in one version.
struct Version<'m, 't, 'a> {
    v: usize,
    files: &'m [RustFile<'t, 'a>],
    places: &'m [Place<'a>],
    /// The merged files that can't be parsed.
    opaque: &'m [&'m str],
    /// What each file holds, empty for one that matters to no target.
    facts: Vec<Facts<'a>>,
}

impl<'m, 't, 'a> Version<'m, 't, 'a> {
    /// Read version `v`: all files of the merged text, and of the others only
    /// those with one of the targets' `names`.
    fn new(
        files: &'m [RustFile<'t, 'a>],
        places: &'m [Place<'a>],
        opaque: &'m [&'m str],
        v: usize,
        names: &HashSet<&str>,
    ) -> Option<Self> {
        let facts = files
            .iter()
            .map(|f| {
                let src = f.src[v];
                if src.is_empty() || (v != MERGED && !names.iter().any(|n| src.contains(n))) {
                    return Some(Facts::default());
                }
                Facts::new(f, v, names)
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Version {
            v,
            files,
            places,
            opaque,
            facts,
        })
    }

    /// Fill in the library's name of each `outer` target with a test that has a
    /// path which may lead through it. Drop the others, and those whose library
    /// has no certain name.
    fn name_libraries(&self, targets: &mut Vec<Target<'a>>, repo: &dyn RepoFiles) {
        let mut known: BTreeMap<&'a str, Option<String>> = BTreeMap::new();
        targets.retain_mut(|t| {
            if !t.outer {
                return true;
            }
            let home = self.files.get(t.file).and_then(|f| f.path);
            let Some(package) = home.and_then(library_package) else {
                return false;
            };
            let has_path = self.files.iter().zip(&self.facts).any(|(f, facts)| {
                f.path.and_then(test_package) == Some(package)
                    && facts
                        .paths
                        .iter()
                        .any(|w| w.path.iter().skip(1).any(|s| *s == t.name))
            });
            if !has_path {
                return false;
            }
            let library = known.entry(package).or_insert_with(|| {
                let manifest = repo.read(&[join(package, "Cargo.toml")]).pop()??;
                library_name(&manifest)
            });
            match library {
                Some(library) => {
                    t.library.clone_from(library);
                    true
                }
                None => false,
            }
        });
    }

    /// Whether `file` has a path through the `outer` target `t` that can only
    /// mean the module: other than `use m::a;` alone, which may be there for a
    /// macro `a` that an unchanged file exports.
    fn surely_uses(&self, t: &Target<'a>, file: usize) -> bool {
        let (Some(f), Some(facts)) = (self.files.get(file), self.facts.get(file)) else {
            return false;
        };
        let as_module = |w: &Written<'a>| {
            facts
                .aliases
                .iter()
                .any(|a| a.path == w.path && starts_path(f.src[self.v], a.name))
        };
        facts.paths.iter().any(|w| {
            self.leads_through(t, file, w, false)
                || (self.leads_through(t, file, w, true) && as_module(w))
        })
    }

    /// How many paths in `file` lead through `t` from where it can't be seen.
    /// `only_mod`: nothing else has its name ([`only_a_module`](Self::only_a_module)).
    fn out_of_reach(&self, t: &Target<'a>, file: usize, only_mod: bool) -> usize {
        self.facts.get(file).map_or(0, |facts| {
            let through = |w: &&Written<'a>| self.leads_through(t, file, w, only_mod);
            facts.paths.iter().filter(through).count()
        })
    }

    /// How many more paths in `file` may do so, for all this check can tell.
    fn unsure(&self, t: &Target<'a>, file: usize, only_mod: bool) -> usize {
        self.facts.get(file).map_or(0, |facts| {
            let may = |w: &&Written<'a>| {
                w.path.iter().skip(1).any(|s| *s == t.name)
                    && (self.in_doubt(facts, w) || facts.unsure(w))
                    && !self.leads_through(t, file, w, only_mod)
            };
            facts.paths.iter().filter(may).count()
        })
    }

    /// Whether `w`, in the file with `facts`, is in the arguments of a macro
    /// that may not take plain values: another one, or one with a standard
    /// macro's name.
    fn in_doubt(&self, facts: &Facts<'a>, w: &Written<'a>) -> bool {
        w.doubt
            || w.macros.iter().any(|m| {
                facts.locals.contains(m)
                    || facts.aliases.iter().any(|a| a.name == *m)
                    || self.facts.iter().any(|f| f.macros.contains(m))
                    || may_define(self.opaque, "macro_rules!", m)
            })
    }

    /// Whether `w` in `file` leads through `t` from where it can't be seen.
    fn leads_through(&self, t: &Target<'a>, file: usize, w: &Written<'a>, only_mod: bool) -> bool {
        let (Some(f), Some(place), Some(home), Some(facts)) = (
            self.files.get(file),
            self.places.get(file),
            self.places.get(t.file),
            self.facts.get(file),
        ) else {
            return false;
        };
        if self.in_doubt(facts, w) {
            return false;
        }
        if t.outer {
            let package = self
                .files
                .get(t.file)
                .and_then(|f| f.path)
                .and_then(library_package);
            return package.is_some()
                && f.path.and_then(test_package) == package
                && facts
                    .resolve_in(w, &t.library)
                    .is_some_and(|path| t.is_on(&path, w.end, only_mod));
        }
        // `lib.rs` and `main.rs` are roots of two crates.
        if file != t.file && (place.krate != home.krate || home.module.is_empty()) {
            return false;
        }
        let at = [place.module.as_slice(), &w.scope].concat();
        if at.starts_with(&t.reach) {
            return false;
        }
        let Some(path) = facts.resolve(w, &at, place, f) else {
            return false;
        };
        t.is_on(&path, w.end, only_mod)
    }

    /// Whether an import of `t`'s name from its parent can only mean `t`.
    fn only_a_module(&self, t: &Target<'a>) -> bool {
        self.facts.get(t.file).is_some_and(|f| {
            !f.values.contains(t.name)
                && !f.open.contains(&t.scope)
                && !f
                    .aliases
                    .iter()
                    .any(|a| a.scope == t.scope && a.name == t.name)
        })
    }

    /// Whether the path of `t`'s parent may lead somewhere else: another file
    /// may be that module, or bind it or a module above it.
    fn unclear(&self, t: &Target<'a>) -> bool {
        let Some(home) = self.places.get(t.file) else {
            return true;
        };
        let leads_to_parent = |place: &Place<'a>, scope: &[&'a str], name: &'a str| {
            t.parent
                .starts_with(&[place.module.as_slice(), scope, &[name]].concat())
        };
        self.files
            .iter()
            .zip(self.places)
            .zip(&self.facts)
            .enumerate()
            .filter(|(_, ((f, place), _))| place.krate == home.krate && !f.src[MERGED].is_empty())
            // `main.rs` is the root of another crate than the library.
            .filter(|(_, ((f, _), _))| !t.outer || f.path.and_then(library_package).is_some())
            .any(|(file, ((_, place), facts))| {
                let other = file != t.file;
                (other && place.module == home.module)
                    || facts.mods.iter().any(|(scope, name, inline)| {
                        other && *inline && leads_to_parent(place, scope, name)
                    })
                    || facts.aliases.iter().any(|a| {
                        leads_to_parent(place, &a.scope, a.name)
                            && !facts.declares(&a.scope, a.name)
                    })
            })
    }
}
