//! What one file says about the refactor target: the identifier tokens that
//! denote it, its parameter list (in the defining file) and the argument
//! lists of calls to it. One scanner per language family implements
//! [`scan`]; everything above this module is language-agnostic.

use std::ops::Range;

use super::project::Project;
use crate::Language;

/// The symbol being refactored.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Target<'a> {
    /// Repository-relative path of the file that defines the symbol,
    /// `/`-separated (`src/lib.ts`).
    pub def_path: &'a str,
    /// Other modules that re-export the symbol under its own name (a TS
    /// barrel's `export {foo} from './lib'`, a Python `from .lib import foo`
    /// in `__init__.py`, a Rust `pub use a::foo`), found by [`super::plan`]:
    /// importing the symbol from one of them is importing the target.
    pub via: &'a [String],
    /// The symbol's current name: a top-level function (a free `fn` in Rust,
    /// a package-level `func` in Go).
    pub name: &'a str,
    /// For a rename, the new name: a file in scope that already binds it at
    /// top level, or imports it, is a [`ScanError::Collision`].
    pub new_name: Option<&'a str>,
    /// The refactor changes the signature: a use of the symbol other than a
    /// call, an import or the definition (passing `foo` as a value, taking
    /// its address) is a [`ScanError::Unsupported`], since its callers can't
    /// be rewritten.
    pub signature: bool,
    /// The repository's manifests (tsconfig path aliases, crate names, Go
    /// module paths); empty in a merge replay, which sees one file.
    pub project: &'a Project,
}

/// A parenthesised, comma-separated list: a definition's parameters or a
/// call's arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct List {
    /// The bytes between `(` and `)`, exclusive of both.
    pub inner: Range<usize>,
    /// Each element, in order, without the separating commas.
    pub items: Vec<ListItem>,
}

/// One element of a [`List`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListItem {
    pub range: Range<usize>,
    /// The parameter's name for a parameter; for an argument, the keyword
    /// of a keyword argument (Python `f(x=1)`), else `None`.
    pub name: Option<String>,
    /// A spread or variadic element (`...args`, `*args`, `**kw`, `xs...`):
    /// positions after it are unknown, so a signature change that needs
    /// them refuses the call.
    pub spread: bool,
}

/// The target as one file sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Scan {
    /// Identifier tokens spelled `target.name` that denote the target, in
    /// source order: the definition's name, import specifiers naming it,
    /// plain and qualified references (`lib.foo`, `pkg.Foo`, `lib::foo`),
    /// and calls. A local alias (`import {foo as f}`) contributes only the
    /// imported `foo`, never the uses of `f`.
    pub names: Vec<Range<usize>>,
    /// The definition's parameter list, when this file defines the target.
    pub params: Option<List>,
    /// The argument list of every call to the target, through any binding
    /// (alias included), in source order.
    pub calls: Vec<List>,
    /// This file re-exports the target under its own name, so files that
    /// import it from here are in scope too (see [`Target::via`]).
    pub reexports: bool,
}

/// Why a file in scope cannot be refactored safely. The whole refactor is
/// refused: a partial rename is a broken build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ScanError {
    /// The file does not parse.
    Parse,
    /// `name` is also bound to something else here (a parameter, a local, a
    /// nested function, another import), at this byte offset.
    Shadowed(usize),
    /// The new name is already bound here, at this byte offset.
    Collision(usize),
    /// The defining file has no top-level function by that name, or more
    /// than one.
    NoDefinition,
    /// A use the scanner cannot rewrite safely (for example `foo` passed as
    /// a value when the signature changes), at this byte offset.
    Unsupported(usize, &'static str),
}

/// Scan `src` (the file at repo-relative `path`) for `target`. `Ok(None)`
/// when the file cannot refer to the target at all (another module that does
/// not import it), so it is out of scope.
pub(crate) fn scan(
    lang: Language,
    path: &str,
    src: &str,
    target: &Target,
) -> Result<Option<Scan>, ScanError> {
    match lang.name() {
        "typescript" | "tsx" | "javascript" => super::ecma::scan(lang, path, src, target),
        "python" => super::python::scan(path, src, target),
        "go" => super::go::scan(path, src, target),
        "rust" => super::rust::scan(path, src, target),
        _ => Ok(None),
    }
}

/// The directory part of a `/`-separated path (`""` for a top-level file).
pub(crate) fn dir_of(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

/// Join and normalise a `/`-separated relative path against `dir`
/// (resolving `.` and `..`). `None` if it climbs above the root.
pub(crate) fn join(dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_resolves_dots() {
        assert_eq!(join("src/a", "../b/c").as_deref(), Some("src/b/c"));
        assert_eq!(join("src", "./lib").as_deref(), Some("src/lib"));
        assert_eq!(join("", "../x"), None);
        assert_eq!(dir_of("src/a.ts"), "src");
        assert_eq!(dir_of("a.ts"), "");
    }
}
